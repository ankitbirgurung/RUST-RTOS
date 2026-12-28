//! Preemptive task registration and PendSV scheduling for Cortex-M.
//!
//! This module is the main task API on Cortex-M: firmware spawns tasks with
//! [`spawn`], starts them with [`start`], and uses [`sleep`], [`yield_now`],
//! [`Mutex`], [`Queue`], and [`on_tick`] from tasks and interrupts. The
//! kernel's [`PreemptScheduler`] makes all scheduling decisions using
//! [`Schedule`]; this module stores the global runtime state, builds initial
//! frames through `kernel::context`, bridges PendSV to the scheduler, and
//! provides an idle context that executes `WFI` when no task is ready.
//!
//! Every shared-runtime access runs inside the kernel-aware `BASEPRI` critical
//! section ([`crate::interrupt::critical_section`]), which masks kernel-aware
//! interrupts (`0x80`) and `PendSV` while leaving urgent interrupts (`0x40`)
//! enabled. Urgent handlers must not touch the runtime; fallible kernel calls
//! from urgent context return an `UrgentContext` error before taking the
//! runtime lock, and infallible read-only accessors return neutral values
//! without borrowing the runtime.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::asm;
use cortex_m::peripheral::SCB;
use kernel::context::write_initial_frame;
use kernel::diag::{ErrorCode, KernelError, DIAGNOSTICS};
use kernel::event::{EventState, EventWaitOutcome};
use kernel::mutex::{ExecutionContext, LockOutcome, MutexState, MutexWaitOutcome, UnlockOutcome};
use kernel::preempt::{elapsed_ticks, PreemptScheduler};
use kernel::queue::{MessageQueue, ReceiveOutcome, SendOutcome};
use kernel::scheduler::RegisterError;
use kernel::stack::{
    StackBounds, StackGuard, IDLE_TASK_ID, MIN_STACK_WORDS, MPU_GUARD_WORDS, STACK_CANARY,
    STACK_FILL_PATTERN,
};
use kernel::task::{TaskAction, TaskId};
use kernel::time::{deadline_after, Tick};
use kernel::timer::SoftwareTimer;
use kernel::watchdog::{Watchdog, MAX_WATCHDOG_TASKS};

use crate::fault;
use crate::interrupt::{self, KernelCriticalSection};

pub use kernel::event::{EventError, EventWaitMode};
pub use kernel::mutex::MutexError;
pub use kernel::preempt::{Priority, TaskInfo, DEFAULT_PRIORITY, LOWEST_PRIORITY};
pub use kernel::queue::QueueError;
pub use kernel::timer::{TimerCallback, TimerError, TimerId, TimerInfo, TimerMode};
pub use kernel::watchdog::{WatchdogError, WatchdogInfo, WatchdogTimeout};

/// Action applied by the next `PendSV` switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingAction {
    /// Apply a normal task action (yield, sleep, notification wait, complete).
    Task(TaskAction),
    /// The task already marked itself `Waiting` on a mutex or queue wait list.
    Block,
    /// The current task is exiting; release its slot after saving its context.
    Exit,
}

/// Maximum number of preemptive tasks supported by this architecture runtime.
pub const MAX_TASKS: usize = 8;

/// Usable stack size reserved for the built-in idle context, in 32-bit words.
const IDLE_STACK_WORDS: usize = 256;

/// Total idle stack storage including the low-end MPU guard region.
const IDLE_STACK_TOTAL_WORDS: usize = MPU_GUARD_WORDS + IDLE_STACK_WORDS;

/// Error returned when a task cannot be spawned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnError {
    /// All task slots are occupied.
    Full,
    /// The stack slice is too small, its base is not 128-byte aligned, or its
    /// initial frame would leave no room for the canary and a PendSV save.
    InvalidStack,
    /// Spawning is not allowed from an urgent interrupt handler.
    UrgentContext,
}

/// Error returned when the preemptive runtime cannot start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartError {
    /// No task is ready to run, for example because none has been spawned.
    NoReadyTask,
    /// The built-in idle stack or a task stack guard could not be initialized.
    InvalidIdleStack,
    /// Starting the scheduler is not allowed from an urgent interrupt handler.
    UrgentContext,
}

/// Error returned when an operation requires a running task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskContextError {
    /// No task is running: the scheduler has not been started yet, or the
    /// built-in idle context is running.
    NoRunningTask,
    /// The operation is not allowed from an urgent interrupt handler.
    UrgentContext,
}

/// Error returned when the current task cannot exit and release its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitError {
    /// No task is running, or the scheduler has not started.
    NoRunningTask,
    /// Task exit is not allowed from a kernel-aware interrupt handler.
    InterruptContext,
    /// Task exit is not allowed from an urgent interrupt handler.
    UrgentContext,
    /// The task still owns a mutex; unlock it before exiting.
    HoldsMutex,
}

#[repr(align(128))]
struct IdleStack([u32; IDLE_STACK_TOTAL_WORDS]);

const _: () = assert!(IDLE_STACK_TOTAL_WORDS >= MIN_STACK_WORDS);

struct Runtime {
    scheduler: PreemptScheduler<MAX_TASKS>,
    watchdog: Watchdog<MAX_WATCHDOG_TASKS>,
    pending_action: PendingAction,
    idle_stack: IdleStack,
    idle_bounds: Option<StackBounds>,
    idle_sp: u32,
    in_idle: bool,
    idle_switches: u32,
    last_cpu_tick: Tick,
    idle_cpu_ticks: u32,
}

struct RuntimeCell(UnsafeCell<Runtime>);

// SAFETY: the Cortex-M target is single-core. Every access to the runtime cell
// goes through `with_runtime`, which enters a kernel-aware BASEPRI critical
// section while the cell is borrowed. That masks kernel-aware interrupts
// (priority 0x80, including SysTick, UART0RX, and Timer0) and PendSV (0xFF),
// while urgent interrupts (0x40) remain enabled. Urgent handlers cannot access
// the runtime: every entry point checks for urgent context before calling
// `with_runtime`, and a debug assertion in `with_runtime` catches violations.
// Configurable faults and SVCall run at higher urgency but either terminate
// the system or only perform the start transition while the cell is not
// borrowed. PendSV is non-reentrant. Therefore no two live borrows of the
// runtime cell can overlap.
unsafe impl Sync for RuntimeCell {}

static RUNTIME: RuntimeCell = RuntimeCell(UnsafeCell::new(Runtime {
    scheduler: PreemptScheduler::new(),
    watchdog: Watchdog::new(),
    pending_action: PendingAction::Task(TaskAction::Yield),
    idle_stack: IdleStack([0; IDLE_STACK_TOTAL_WORDS]),
    idle_bounds: None,
    idle_sp: 0,
    in_idle: false,
    idle_switches: 0,
    last_cpu_tick: 0,
    idle_cpu_ticks: 0,
}));

/// Latest kernel tick supplied by the platform timer interrupt.
static TICK: AtomicU32 = AtomicU32::new(0);

/// Set once the first task has been selected and the runtime is about to start.
/// `on_tick` only pends `PendSV` after this point so ticks that arrive before
/// the first task context exists cannot queue a switch.
static STARTED: AtomicBool = AtomicBool::new(false);

fn with_runtime<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    debug_assert!(
        !interrupt::in_urgent_interrupt(),
        "urgent interrupt handler must not access the kernel runtime"
    );
    // The kernel-aware BASEPRI critical section serializes every runtime
    // access, including PendSV and kernel-aware interrupt handlers that wake
    // tasks through a queue. Urgent interrupts can still preempt, but all
    // entry points reject urgent context before reaching this function.
    interrupt::critical_section(|| {
        // SAFETY: kernel-aware interrupts and PendSV are masked by BASEPRI,
        // the target is single-core, urgent handlers never borrow the runtime
        // (see the module comment and the checks at each entry point), and
        // PendSV is non-reentrant. No two borrows of the runtime cell overlap.
        let runtime = unsafe { &mut *RUNTIME.0.get() };
        f(runtime)
    })
}

/// Attributes the ticks elapsed since the previous switch to the context that
/// was running during them: the current task, or the built-in idle context.
///
/// Must be called with interrupts masked from the PendSV switch path. Tick
/// accounting is deliberately done only at context switches, so all updates
/// are serialized by the runtime critical section and no timer interrupt can
/// observe a half-updated total. Multiple ticks that elapse before one switch
/// (for example while interrupts are masked) are attributed to the outgoing
/// context.
fn account_elapsed_locked(runtime: &mut Runtime, now: Tick) {
    let Some(elapsed) = elapsed_ticks(runtime.last_cpu_tick, now) else {
        // The tick clock moved backwards (for example a timer restart left a
        // stale baseline). Re-baseline without adding a wrapped negative delta
        // to the outgoing context.
        runtime.last_cpu_tick = now;
        return;
    };
    runtime.last_cpu_tick = now;
    if elapsed == 0 {
        return;
    }
    if runtime.in_idle {
        runtime.idle_cpu_ticks = runtime.idle_cpu_ticks.wrapping_add(elapsed);
    } else if let Some(current) = runtime.scheduler.current() {
        runtime.scheduler.account_cpu(current, elapsed);
    }
}

/// Pends PendSV without changing the recorded pending action.
///
/// Must be called inside a kernel-aware `BASEPRI` critical section (for example
/// inside `with_runtime`). Kernel-aware interrupt code that only wakes a task
/// uses this instead of [`pend_action_locked`]: the interrupted task may
/// already have recorded `Sleep` or `Yield` for the next PendSV, and
/// overwriting `pending_action` would lose that action.
fn pend_pendsv_locked() {
    SCB::set_pendsv();
    asm::dsb();
    asm::isb();
}

/// Records `action` as the next PendSV action and pends PendSV.
///
/// Must be called inside a kernel-aware `BASEPRI` critical section (for
/// example inside `with_runtime`), so the action and the pending exception
/// become visible atomically with respect to kernel-aware interrupt handlers
/// and PendSV.
fn pend_action_locked(runtime: &mut Runtime, action: PendingAction) {
    runtime.pending_action = action;
    pend_pendsv_locked();
}

/// Records the current kernel tick and requests a reschedule.
///
/// This is the single SysTick hook: the platform timer handler calls it with
/// the value returned by its tick counter. It stores the tick for sleep
/// deadlines and [`now`], then pends `PendSV` so expired sleepers and
/// time-sliced tasks are rescheduled. Ticks that arrive after the timer is
/// initialized but before the first task starts only record the tick and do
/// not pend `PendSV`.
///
/// The tick hook also polls the critical-task watchdog table after the
/// scheduler has started. If a registered task has missed its check-in
/// deadline, [`fault::report_watchdog_timeout`] records diagnostics and resets
/// the system (or invokes an installed timeout reporter first).
///
/// Returns [`TaskContextError::UrgentContext`] without recording the tick,
/// polling the watchdog, or pending `PendSV` when called from an urgent
/// interrupt handler. SysTick is configured as a kernel-aware interrupt, so
/// its handler is allowed.
pub fn on_tick(now: Tick) -> Result<(), TaskContextError> {
    if interrupt::in_urgent_interrupt() {
        return Err(TaskContextError::UrgentContext);
    }
    TICK.store(now, Ordering::Relaxed);
    if STARTED.load(Ordering::SeqCst) {
        let timeout = with_runtime(|runtime| runtime.watchdog.poll(now));
        if let Some(timeout) = timeout {
            fault::report_watchdog_timeout(&fault::WatchdogTimeoutInfo {
                fault_code: kernel::diag::FaultCode::WatchdogTimeout,
                code: ErrorCode::WatchdogTimeout,
                task_id: timeout.task_id.index() as u32,
                timeout_ticks: timeout.timeout_ticks,
                last_check_in: timeout.last_check_in,
                deadline: timeout.deadline,
                now: timeout.now,
            });
        }
        SCB::set_pendsv();
        asm::dsb();
        asm::isb();
    }
    Ok(())
}

/// Returns the latest kernel tick recorded by [`on_tick`].
pub fn now() -> Tick {
    TICK.load(Ordering::Relaxed)
}

/// Resets the recorded kernel tick and CPU-accounting baseline to zero.
///
/// Platform timer initialization calls this whenever it restarts its tick
/// counter before the first task starts, so ticks from boot self-tests cannot
/// become a stale CPU-accounting baseline for the first switch. It must not be
/// called after [`start`]/[`try_start`] has begun.
///
/// Returns [`TaskContextError::UrgentContext`] without touching kernel state
/// when called from an urgent interrupt handler.
pub fn reset_tick() -> Result<(), TaskContextError> {
    if interrupt::in_urgent_interrupt() {
        return Err(TaskContextError::UrgentContext);
    }
    with_runtime(|runtime| {
        TICK.store(0, Ordering::Relaxed);
        runtime.last_cpu_tick = 0;
        runtime.watchdog.clear();
    });
    Ok(())
}

/// Built-in idle task: runs `WFI` until an interrupt and a PendSV switch give
/// the CPU back to a ready task.
extern "C" fn idle_entry(_arg: u32) -> ! {
    loop {
        asm::wfi();
    }
}

/// Builds an initial task frame at the top of `stack` and registers the task.
///
/// The stack is borrowed for `'static`, so the caller cannot drop, reuse, or
/// alias it while the task may run. It must start at a 128-byte-aligned address
/// and be at least [`MIN_STACK_WORDS`] words. The first [`MPU_GUARD_WORDS`]
/// words are reserved as a no-access MPU stack guard, followed by the canary,
/// the initial extended frame, one PendSV save, and the alignment slack for an
/// odd-word stack. The initial frame is placed at the highest 8-byte-aligned
/// address at or below the end of the stack, so an odd-word stack leaves its
/// top word unused. The usable stack is filled with [`STACK_FILL_PATTERN`] so
/// [`task_info`] can report peak stack use; then a canary word is written at
/// the low end of the usable stack, the initial frame is built at the
/// rounded-down top, and the usable stack bounds and a read-only view of the
/// usable stack are recorded. `arg` is passed to `entry` in `r0`.
///
/// `priority` is a fixed priority: a larger value runs first, equal priorities
/// rotate round-robin, and the built-in idle context runs only when no task is
/// ready, so idle is below every task including [`LOWEST_PRIORITY`].
pub fn spawn(
    stack: &'static mut [u32],
    entry: extern "C" fn(u32) -> !,
    arg: u32,
    priority: Priority,
) -> Result<TaskId, SpawnError> {
    if interrupt::in_urgent_interrupt() {
        return Err(SpawnError::UrgentContext);
    }
    if stack.len() < MIN_STACK_WORDS {
        return Err(SpawnError::InvalidStack);
    }
    let bounds = StackBounds::from_guarded_slice(stack).ok_or(SpawnError::InvalidStack)?;
    let (_, usable): (&'static mut [u32], &'static mut [u32]) =
        <[u32]>::split_at_mut(stack, MPU_GUARD_WORDS);
    usable.fill(STACK_FILL_PATTERN);
    usable[0] = STACK_CANARY;

    let entry_addr = entry as usize as u32;
    let sp = write_initial_frame(usable, entry_addr, arg).ok_or(SpawnError::InvalidStack)?;
    let sp = sp as u32;
    let stack_snapshot: &'static [u32] = usable;

    let result = with_runtime(|runtime| {
        let result = runtime
            .scheduler
            .register_with_stack(sp, bounds, priority, stack_snapshot);
        if let Ok(id) = result {
            // A reused slot must not inherit a stale watchdog registration from
            // a previous task that exited.
            let _ = runtime.watchdog.unregister(id);
            Ok(id)
        } else {
            result
        }
    });
    result.map_err(|error| match error {
        RegisterError::Full => SpawnError::Full,
    })
}

/// Starts the first ready task and never returns to the caller.
///
/// # Panics
///
/// Panics if no task is ready to run or the built-in idle stack cannot be
/// initialized. Call [`try_start`] to receive an error instead.
pub fn start() -> ! {
    match try_start() {
        Err(StartError::NoReadyTask) => panic!("preempt: no ready task to start"),
        Err(StartError::InvalidIdleStack) => panic!("preempt: idle stack invalid"),
        Err(StartError::UrgentContext) => panic!("preempt: cannot start from urgent interrupt"),
        Ok(()) => loop {
            asm::wfi();
        },
    }
}

/// Fallible form of [`start`] that returns an error instead of panicking when
/// no task is ready to run.
///
/// On success this never returns: it exception-returns into the first task.
/// On failure it returns [`StartError`] without entering any task. The built-in
/// idle stack is initialized before the ready check, so a later successful call
/// can reuse it.
///
/// The whole transition runs in a kernel-aware `BASEPRI` critical section, so
/// urgent interrupts remain enabled and can still preempt. `STARTED` becomes
/// true and the first task context is entered before `BASEPRI` is released,
/// while the start assembly keeps `BASEPRI` at least `0x80` so `PendSV` and
/// kernel-aware interrupts stay masked until `SVCall` returns into the task.
/// No kernel-aware interrupt or pre-start scheduling call can therefore pend
/// `PendSV` while no task stack pointer exists. Returns
/// [`StartError::UrgentContext`] without touching kernel state when called
/// from an urgent interrupt handler.
pub fn try_start() -> Result<(), StartError> {
    if interrupt::in_urgent_interrupt() {
        return Err(StartError::UrgentContext);
    }
    let guard = KernelCriticalSection::enter();
    let result = with_runtime(|runtime| {
        if runtime.idle_sp == 0 {
            let (_, idle_usable) = runtime.idle_stack.0.split_at_mut(MPU_GUARD_WORDS);
            let Some(idle_bounds) = StackBounds::from_slice(idle_usable) else {
                return Err(StartError::InvalidIdleStack);
            };
            if StackGuard::below(idle_bounds).is_none() {
                return Err(StartError::InvalidIdleStack);
            }
            idle_usable.fill(STACK_FILL_PATTERN);
            idle_usable[0] = STACK_CANARY;
            let idle_entry_addr = idle_entry as *const () as usize as u32;
            let Some(sp) = write_initial_frame(idle_usable, idle_entry_addr, 0) else {
                return Err(StartError::InvalidIdleStack);
            };
            runtime.idle_sp = sp as u32;
            runtime.idle_bounds = Some(idle_bounds);
        }
        let Some((first_id, sp)) = runtime.scheduler.start() else {
            return Err(StartError::NoReadyTask);
        };
        let Some(first_bounds) = runtime.scheduler.bounds(first_id) else {
            return Err(StartError::InvalidIdleStack);
        };
        let Some(first_guard) = StackGuard::below(first_bounds) else {
            return Err(StartError::InvalidIdleStack);
        };
        runtime.last_cpu_tick = TICK.load(Ordering::Relaxed);
        runtime.idle_cpu_ticks = 0;
        STARTED.store(true, Ordering::SeqCst);
        // Enable the MPU with the first task's stack guard before entering it.
        // The start assembly keeps kernel-aware interrupts and PendSV masked
        // until SVCall returns into the task.
        crate::mpu::enable_stack_guard(first_guard);
        Ok(sp)
    });

    match result {
        Ok(sp) => {
            // Keep the kernel-aware BASEPRI mask held across the assembly
            // start transition; the assembly clears PRIMASK and leaves
            // BASEPRI at 0x80 (or a stronger pre-existing mask), and SVCall
            // clears BASEPRI before returning to the first task.
            guard.keep_masked();
            // SAFETY: `sp` was built by `kernel::context::write_initial_frame`
            // for this architecture, points to a persistent static task stack,
            // and `scheduler.start()` has verified that a ready task exists.
            // The runtime borrow has ended, BASEPRI masks kernel-aware
            // interrupts and PendSV, and the assembly sets PSP, clears PRIMASK,
            // and exception-returns into the task through SVCall using its
            // saved EXC_RETURN.
            unsafe { cortex_m_arch_start_first_task(sp) }
        }
        Err(error) => Err(error),
    }
}

extern "C" {
    #[link_name = "nano_rx_start_first_task"]
    fn cortex_m_arch_start_first_task(initial_sp: u32) -> !;
}

/// Stores `action` and pends PendSV from thread context.
///
/// Returns [`TaskContextError::UrgentContext`] from an urgent interrupt handler
/// without touching kernel state. Returns [`TaskContextError::NoRunningTask`]
/// without recording the action or pending PendSV when the scheduler has not
/// selected a running task (before [`start`]/[`try_start`], or while the
/// built-in idle context runs).
fn pend_switch(action: TaskAction) -> Result<(), TaskContextError> {
    if interrupt::in_urgent_interrupt() {
        return Err(TaskContextError::UrgentContext);
    }
    with_runtime(|runtime| {
        if !STARTED.load(Ordering::SeqCst) || runtime.scheduler.current().is_none() {
            return Err(TaskContextError::NoRunningTask);
        }
        pend_action_locked(runtime, PendingAction::Task(action));
        Ok(())
    })
}

/// Pends PendSV to yield the calling task.
///
/// Must be called from a running task. Before [`start`]/[`try_start`] has
/// selected a task (or while the built-in idle context runs) this returns
/// [`TaskContextError::NoRunningTask`] without modifying the pending action or
/// pending PendSV, so calling it from boot code is safe and cannot cause a
/// `PendSV` save without a task stack. Returns
/// [`TaskContextError::UrgentContext`] from an urgent interrupt handler without
/// touching kernel state.
pub fn yield_now() -> Result<(), TaskContextError> {
    pend_switch(TaskAction::Yield)
}

/// Puts the calling task to sleep for `ticks` kernel ticks.
///
/// Must be called from a running task. Before [`start`]/[`try_start`] has
/// selected a task (or while the built-in idle context runs) this returns
/// [`TaskContextError::NoRunningTask`] without modifying the pending action or
/// pending PendSV, so calling it from boot code is safe and cannot cause a
/// `PendSV` save without a task stack. `ticks` is clamped by the kernel to
/// `MAX_SLEEP_TICKS`; zero ticks behaves as [`yield_now`]. The deadline is
/// armed when PendSV applies the action using the latest tick recorded by
/// [`on_tick`]. Returns [`TaskContextError::UrgentContext`] from an urgent
/// interrupt handler without touching kernel state.
pub fn sleep(ticks: u32) -> Result<(), TaskContextError> {
    pend_switch(TaskAction::Sleep { ticks })
}

/// Exits the calling task and releases its scheduler slot for reuse.
///
/// The slot is released by PendSV after the task context has been saved, so
/// the exiting stack is never touched by a newly spawned task. Exiting while
/// holding a mutex is rejected so waiters and priority inheritance are never
/// orphaned. Returns [`ExitError`] on failure; on success this function never
/// returns because PendSV switches to another ready task or the idle context.
pub fn try_exit() -> Result<(), ExitError> {
    if interrupt::in_urgent_interrupt() {
        return Err(ExitError::UrgentContext);
    }
    if interrupt::in_interrupt() {
        return Err(ExitError::InterruptContext);
    }
    let result = with_runtime(|runtime| {
        if !STARTED.load(Ordering::SeqCst) {
            return Err(ExitError::NoRunningTask);
        }
        match runtime.scheduler.can_exit_current() {
            Ok(()) => {
                if let Some(id) = runtime.scheduler.current() {
                    let _ = runtime.watchdog.unregister(id);
                }
                pend_action_locked(runtime, PendingAction::Exit);
                Ok(())
            }
            Err(kernel::preempt::TaskExitError::InvalidTask) => Err(ExitError::NoRunningTask),
            Err(kernel::preempt::TaskExitError::HoldsMutex) => Err(ExitError::HoldsMutex),
        }
    });
    match result {
        Ok(()) => loop {
            asm::wfi();
        },
        Err(error) => Err(error),
    }
}

/// Exits the calling task, panicking if exit is not allowed.
pub fn exit() -> ! {
    match try_exit() {
        Ok(()) => loop {
            asm::wfi();
        },
        Err(_) => panic!("preempt: task exit failed"),
    }
}

/// Returns how many times the runtime has switched from a task to idle.
///
/// In urgent interrupt context this returns `0` without borrowing the runtime,
/// because urgent handlers must not call kernel functions.
pub fn idle_switches() -> u32 {
    if interrupt::in_urgent_interrupt() {
        return 0;
    }
    with_runtime(|runtime| runtime.idle_switches)
}

/// Returns the number of kernel ticks attributed to the built-in idle context
/// since the scheduler started.
///
/// Per-task CPU ticks are available from [`TaskInfo::cpu_ticks`] via
/// [`task_info`]. Together with this value they account for the ticks elapsed
/// since [`start`]/[`try_start`] at context-switch resolution. In urgent
/// interrupt context this returns `0` without borrowing the runtime.
pub fn idle_cpu_ticks() -> u32 {
    if interrupt::in_urgent_interrupt() {
        return 0;
    }
    with_runtime(|runtime| runtime.idle_cpu_ticks)
}

/// Returns the number of registered preemptive tasks, including completed
/// tasks.
///
/// This is a read-only snapshot accessor; it does not change scheduler state.
/// In urgent interrupt context this returns `0` without borrowing the runtime.
pub fn task_count() -> usize {
    if interrupt::in_urgent_interrupt() {
        return 0;
    }
    with_runtime(|runtime| runtime.scheduler.task_count())
}

/// Returns a read-only snapshot of a registered task.
///
/// The snapshot includes the task's ID, state, base and effective priority,
/// and fill-pattern stack high-water mark. It never mutates the scheduler or
/// the task's stack. The runtime critical section keeps the snapshot
/// consistent with concurrent `PendSV` switches. In urgent interrupt context
/// this returns `None` without borrowing the runtime.
pub fn task_info(id: TaskId) -> Option<TaskInfo> {
    if interrupt::in_urgent_interrupt() {
        return None;
    }
    with_runtime(|runtime| runtime.scheduler.task_info(id))
}

/// Returns the currently running preemptive task, if any.
///
/// Returns `None` before the scheduler starts, while the built-in idle context
/// runs, and in urgent interrupt context (without borrowing the runtime).
pub fn current_task() -> Option<TaskId> {
    if interrupt::in_urgent_interrupt() {
        return None;
    }
    with_runtime(|runtime| runtime.scheduler.current())
}

/// Registers a preemptive task as a critical task watched by the watchdog.
///
/// The task must check in with [`watchdog_kick`] (or
/// [`watchdog_kick_current`]) before `timeout_ticks` elapse. A zero timeout or
/// one above `MAX_SLEEP_TICKS` returns [`WatchdogError::InvalidTimeout`]. Only
/// thread context may register a task; interrupt context returns
/// [`WatchdogError::InterruptContext`] and urgent context returns
/// [`WatchdogError::UrgentContext`].
pub fn watchdog_register(task_id: TaskId, timeout_ticks: u32) -> Result<(), WatchdogError> {
    if interrupt::in_urgent_interrupt() {
        return Err(WatchdogError::UrgentContext);
    }
    if interrupt::in_interrupt() {
        return Err(WatchdogError::InterruptContext);
    }
    with_runtime(|runtime| {
        if runtime.scheduler.state(task_id).is_none() {
            return Err(WatchdogError::InvalidTask);
        }
        runtime
            .watchdog
            .register(task_id, timeout_ticks, TICK.load(Ordering::Relaxed))
    })
}

/// Registers the calling preemptive task as a critical task watched by the
/// watchdog.
///
/// Equivalent to [`watchdog_register`] for the currently running task, but
/// performs the current-task lookup and registration in one kernel critical
/// section. Returns [`WatchdogError::InvalidTask`] when no task is running
/// (before start or in idle).
pub fn watchdog_register_current(timeout_ticks: u32) -> Result<(), WatchdogError> {
    if interrupt::in_urgent_interrupt() {
        return Err(WatchdogError::UrgentContext);
    }
    if interrupt::in_interrupt() {
        return Err(WatchdogError::InterruptContext);
    }
    with_runtime(|runtime| {
        let id = runtime
            .scheduler
            .current()
            .ok_or(WatchdogError::InvalidTask)?;
        runtime
            .watchdog
            .register(id, timeout_ticks, TICK.load(Ordering::Relaxed))
    })
}

/// Records a watchdog check-in for `task_id`, restarting its deadline from the
/// current kernel tick.
///
/// Allowed from thread context and kernel-aware interrupt handlers; urgent
/// interrupt context returns [`WatchdogError::UrgentContext`] without touching
/// the runtime. Returns [`WatchdogError::NotFound`] if the task has no
/// registered watchdog entry.
pub fn watchdog_kick(task_id: TaskId) -> Result<(), WatchdogError> {
    if interrupt::in_urgent_interrupt() {
        return Err(WatchdogError::UrgentContext);
    }
    with_runtime(|runtime| {
        runtime
            .watchdog
            .check_in(task_id, TICK.load(Ordering::Relaxed))
    })
}

/// Records a watchdog check-in for the currently running task.
pub fn watchdog_kick_current() -> Result<(), WatchdogError> {
    if interrupt::in_urgent_interrupt() {
        return Err(WatchdogError::UrgentContext);
    }
    with_runtime(|runtime| {
        let id = runtime
            .scheduler
            .current()
            .ok_or(WatchdogError::InvalidTask)?;
        runtime.watchdog.check_in(id, TICK.load(Ordering::Relaxed))
    })
}

/// Removes `task_id` from the watchdog table.
///
/// Only thread context may unregister a task. Task exit removes the exiting
/// task's entry automatically.
pub fn watchdog_unregister(task_id: TaskId) -> Result<(), WatchdogError> {
    if interrupt::in_urgent_interrupt() {
        return Err(WatchdogError::UrgentContext);
    }
    if interrupt::in_interrupt() {
        return Err(WatchdogError::InterruptContext);
    }
    with_runtime(|runtime| runtime.watchdog.unregister(task_id))
}

/// Returns a read-only snapshot of `task_id`'s watchdog entry, if registered.
///
/// In urgent interrupt context this returns `None` without borrowing the
/// runtime.
pub fn watchdog_info(task_id: TaskId) -> Option<WatchdogInfo> {
    if interrupt::in_urgent_interrupt() {
        return None;
    }
    with_runtime(|runtime| runtime.watchdog.info(task_id))
}

/// Returns the number of registered critical-task watchdog entries.
///
/// In urgent interrupt context this returns `0` without borrowing the runtime.
pub fn watchdog_count() -> usize {
    if interrupt::in_urgent_interrupt() {
        return 0;
    }
    with_runtime(|runtime| runtime.watchdog.count())
}

/// Returns whether the CPU is currently executing in an exception handler.
///
/// `false` means Thread mode (normal task or pre-scheduler `main` context);
/// `true` means Handler mode (any interrupt or exception handler).
pub fn in_interrupt() -> bool {
    interrupt::in_interrupt()
}

/// Returns whether the CPU is currently executing in an urgent interrupt
/// handler (an active exception whose priority is higher urgency than the
/// kernel-aware `BASEPRI` threshold).
pub fn in_urgent_interrupt() -> bool {
    interrupt::in_urgent_interrupt()
}

/// Blocking mutex for preemptive tasks with priority inheritance.
///
/// The mutex is a static-safe handle around [`MutexState`]; all operations run
/// in the kernel-aware `BASEPRI` critical section through the runtime
/// scheduler. Only the owning task may unlock. Locking a mutex already owned by
/// the caller is an error; a task may hold several distinct mutexes in a
/// nested order up to `kernel::mutex::MAX_NESTED_MUTEXES`, and exceeding that
/// depth returns [`MutexError::NestedLock`]. Lock and unlock from a
/// kernel-aware interrupt handler return [`MutexError::InterruptContext`];
/// from an urgent interrupt handler they return [`MutexError::UrgentContext`]
/// without touching runtime state.
///
/// When a task blocks on a held mutex, the owner's effective priority is
/// raised to the highest waiter's priority so medium-priority tasks cannot
/// delay the waiter. Inheritance propagates through nested ownership chains:
/// if the owner is itself waiting on another mutex, the boost reaches that
/// mutex's owner too. Unlock hands ownership to the highest-priority waiter
/// and pends a switch so that waiter runs next.
pub struct Mutex {
    state: MutexState,
}

impl Mutex {
    /// Creates an unlocked mutex.
    pub const fn new() -> Self {
        Self {
            state: MutexState::new(),
        }
    }

    /// Returns the current owner, or `None` when unlocked.
    pub fn owner(&self) -> Option<TaskId> {
        self.state.owner()
    }

    /// Returns whether the mutex is currently locked.
    pub fn is_locked(&self) -> bool {
        self.state.is_locked()
    }

    /// Returns the number of tasks waiting for the mutex.
    pub fn waiter_count(&self) -> u32 {
        self.state.waiter_count()
    }

    /// Locks the mutex, blocking the calling task until it owns the mutex.
    ///
    /// Must be called from task context. Returns
    /// [`MutexError::RecursiveLock`] when the caller already owns this mutex,
    /// [`MutexError::NestedLock`] when the caller already holds the maximum
    /// number of nested mutexes, [`MutexError::InterruptContext`] from a
    /// kernel-aware interrupt handler, and [`MutexError::UrgentContext`] from
    /// an urgent interrupt handler.
    pub fn lock(&self) -> Result<(), MutexError> {
        self.lock_until(None)
    }

    /// Locks the mutex, waiting at most `ticks` kernel ticks for ownership.
    ///
    /// Returns [`MutexError::Timeout`] if the mutex is still held when the
    /// timeout expires; the timed-out waiter is removed from the mutex wait
    /// list and any priority inheritance it caused is undone. A zero timeout
    /// acquires a free mutex immediately and otherwise returns `Timeout`
    /// without blocking.
    pub fn lock_timeout(&self, ticks: u32) -> Result<(), MutexError> {
        let deadline = Some(deadline_after(now(), ticks));
        self.lock_until(deadline)
    }

    fn lock_until(&self, deadline: Option<Tick>) -> Result<(), MutexError> {
        let context = if interrupt::in_urgent_interrupt() {
            ExecutionContext::Urgent
        } else if interrupt::in_interrupt() {
            ExecutionContext::Interrupt
        } else {
            ExecutionContext::Thread
        };
        match context {
            ExecutionContext::Urgent => return Err(MutexError::UrgentContext),
            ExecutionContext::Interrupt => return Err(MutexError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        let outcome = with_runtime(|runtime| {
            let now = TICK.load(Ordering::Relaxed);
            let outcome = runtime
                .scheduler
                .lock_mutex_until(&self.state, context, deadline, now);
            if matches!(outcome, Ok(LockOutcome::Blocked)) {
                pend_action_locked(runtime, PendingAction::Block);
            }
            outcome
        });
        match outcome {
            Ok(LockOutcome::Acquired) => Ok(()),
            Ok(LockOutcome::Blocked) => {
                let wait = with_runtime(|runtime| {
                    let now = TICK.load(Ordering::Relaxed);
                    runtime
                        .scheduler
                        .finish_mutex_wait(&self.state, context, deadline, now)
                });
                match wait {
                    Ok(MutexWaitOutcome::Acquired) => Ok(()),
                    Ok(MutexWaitOutcome::TimedOut) => Err(MutexError::Timeout),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Unlocks the mutex and hands ownership to the highest-priority waiter.
    ///
    /// Returns [`MutexError::NotOwner`] if the calling task does not own the
    /// mutex, [`MutexError::InterruptContext`] from a kernel-aware interrupt
    /// handler, and [`MutexError::UrgentContext`] from an urgent interrupt
    /// handler.
    pub fn unlock(&self) -> Result<(), MutexError> {
        let context = if interrupt::in_urgent_interrupt() {
            ExecutionContext::Urgent
        } else if interrupt::in_interrupt() {
            ExecutionContext::Interrupt
        } else {
            ExecutionContext::Thread
        };
        match context {
            ExecutionContext::Urgent => return Err(MutexError::UrgentContext),
            ExecutionContext::Interrupt => return Err(MutexError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        let outcome = with_runtime(|runtime| {
            let outcome = runtime.scheduler.unlock_mutex_in(&self.state, context);
            if matches!(outcome, Ok(UnlockOutcome::HandedOff(_))) {
                pend_action_locked(runtime, PendingAction::Task(TaskAction::Yield));
            }
            outcome
        });
        match outcome {
            Ok(UnlockOutcome::Unlocked | UnlockOutcome::HandedOff(_)) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

impl Default for Mutex {
    fn default() -> Self {
        Self::new()
    }
}

/// Fixed-capacity message queue for preemptive tasks.
///
/// The queue holds at most `CAP` `u32` messages and uses no heap. `send` and
/// `receive` block the calling task when the queue is full or empty and must be
/// called from task context. `send_from_isr` (and `try_send`) is non-blocking
/// and safe from a kernel-aware interrupt handler: it returns
/// [`QueueError::Full`] if the queue is full and otherwise wakes the
/// highest-priority blocked receiver.
///
/// Every operation runs through the runtime's kernel-aware `BASEPRI` critical
/// section, so a queue send from a kernel-aware interrupt cannot race with
/// thread-context or PendSV accesses to scheduler state. Urgent interrupt
/// handlers are never masked and must not touch the queue through the kernel:
/// every operation, including `send_from_isr`/`try_send`, returns
/// [`QueueError::UrgentContext`] from urgent context without changing state.
pub struct Queue<const CAP: usize> {
    state: MessageQueue<CAP>,
}

impl<const CAP: usize> Queue<CAP> {
    /// Creates an empty queue.
    pub const fn new() -> Self {
        Self {
            state: MessageQueue::new(),
        }
    }

    /// Returns the maximum number of messages the queue can hold.
    pub const fn capacity(&self) -> usize {
        CAP
    }

    /// Returns the number of messages currently queued.
    pub fn len(&self) -> u32 {
        self.state.len()
    }

    /// Returns whether the queue is empty.
    pub fn is_empty(&self) -> bool {
        self.state.is_empty()
    }

    /// Returns whether the queue is full.
    pub fn is_full(&self) -> bool {
        self.state.is_full()
    }

    /// Returns the number of tasks blocked waiting to send.
    pub fn send_waiter_count(&self) -> u32 {
        self.state.send_waiters().count_ones()
    }

    /// Returns the number of tasks blocked waiting to receive.
    pub fn receive_waiter_count(&self) -> u32 {
        self.state.receive_waiters().count_ones()
    }

    /// Sends a message, blocking the calling task while the queue is full.
    ///
    /// Must be called from task context; kernel-aware interrupt context
    /// returns [`QueueError::InterruptContext`] and urgent interrupt context
    /// returns [`QueueError::UrgentContext`].
    pub fn send(&self, value: u32) -> Result<(), QueueError> {
        self.send_until(value, None)
    }

    /// Sends a message, waiting at most `ticks` kernel ticks for space.
    ///
    /// Returns [`QueueError::Timeout`] if the queue remains full when the
    /// timeout expires; the timed-out send waiter is removed from the queue
    /// wait list. A zero timeout sends immediately when space is available and
    /// otherwise returns `Timeout` without blocking.
    pub fn send_timeout(&self, value: u32, ticks: u32) -> Result<(), QueueError> {
        let deadline = Some(deadline_after(now(), ticks));
        self.send_until(value, deadline)
    }

    fn send_until(&self, value: u32, deadline: Option<Tick>) -> Result<(), QueueError> {
        if interrupt::in_urgent_interrupt() {
            return Err(QueueError::UrgentContext);
        }
        if interrupt::in_interrupt() {
            return Err(QueueError::InterruptContext);
        }
        loop {
            let outcome = with_runtime(|runtime| {
                let now = TICK.load(Ordering::Relaxed);
                match runtime.scheduler.queue_send_until(
                    &self.state,
                    value,
                    ExecutionContext::Thread,
                    deadline,
                    now,
                ) {
                    Ok(SendOutcome::Sent { woke_receiver }) => {
                        if woke_receiver {
                            pend_action_locked(runtime, PendingAction::Task(TaskAction::Yield));
                        }
                        Ok(true)
                    }
                    Ok(SendOutcome::Blocked) => {
                        pend_action_locked(runtime, PendingAction::Block);
                        Ok(false)
                    }
                    Err(error) => Err(error),
                }
            });
            match outcome {
                Ok(true) => return Ok(()),
                Ok(false) => continue,
                Err(error) => return Err(error),
            }
        }
    }

    /// Receives a message, blocking the calling task while the queue is empty.
    ///
    /// Must be called from task context; kernel-aware interrupt context
    /// returns [`QueueError::InterruptContext`] and urgent interrupt context
    /// returns [`QueueError::UrgentContext`].
    pub fn receive(&self) -> Result<u32, QueueError> {
        self.receive_until(None)
    }

    /// Receives a message, waiting at most `ticks` kernel ticks for one.
    ///
    /// Returns [`QueueError::Timeout`] if the queue remains empty when the
    /// timeout expires; the timed-out receive waiter is removed from the queue
    /// wait list. A zero timeout receives immediately when a message is
    /// available and otherwise returns `Timeout` without blocking.
    pub fn receive_timeout(&self, ticks: u32) -> Result<u32, QueueError> {
        let deadline = Some(deadline_after(now(), ticks));
        self.receive_until(deadline)
    }

    fn receive_until(&self, deadline: Option<Tick>) -> Result<u32, QueueError> {
        if interrupt::in_urgent_interrupt() {
            return Err(QueueError::UrgentContext);
        }
        if interrupt::in_interrupt() {
            return Err(QueueError::InterruptContext);
        }
        loop {
            let outcome = with_runtime(|runtime| {
                let now = TICK.load(Ordering::Relaxed);
                match runtime.scheduler.queue_receive_until(
                    &self.state,
                    ExecutionContext::Thread,
                    deadline,
                    now,
                ) {
                    Ok(ReceiveOutcome::Received { value, woke_sender }) => {
                        if woke_sender {
                            pend_action_locked(runtime, PendingAction::Task(TaskAction::Yield));
                        }
                        Ok(Some(value))
                    }
                    Ok(ReceiveOutcome::Blocked) => {
                        pend_action_locked(runtime, PendingAction::Block);
                        Ok(None)
                    }
                    Err(error) => Err(error),
                }
            });
            match outcome {
                Ok(Some(value)) => return Ok(value),
                Ok(None) => continue,
                Err(error) => return Err(error),
            }
        }
    }

    /// Non-blocking send that is safe from a kernel-aware interrupt handler.
    ///
    /// Returns [`QueueError::Full`] if the queue is full, without changing task
    /// state, and [`QueueError::UrgentContext`] from an urgent interrupt
    /// handler (without touching the queue). On success, if a receiver was
    /// blocked it is made ready and a switch is pended so it can run after the
    /// interrupt returns. Only the PendSV pending bit is set; any pending
    /// action already recorded by the interrupted task (for example a `Sleep`)
    /// is preserved.
    pub fn send_from_isr(&self, value: u32) -> Result<(), QueueError> {
        self.try_send(value)
    }

    /// Non-blocking send usable from thread or kernel-aware interrupt context.
    ///
    /// Returns [`QueueError::Full`] if the queue is full and
    /// [`QueueError::UrgentContext`] from an urgent interrupt handler without
    /// changing the queue or pended state. On success, a woken receiver pends
    /// PendSV without overwriting the pending action, so a send from an
    /// interrupt cannot lose a `Sleep` recorded just before the interrupt.
    pub fn try_send(&self, value: u32) -> Result<(), QueueError> {
        if interrupt::in_urgent_interrupt() {
            return Err(QueueError::UrgentContext);
        }
        with_runtime(|runtime| {
            let woke_receiver = runtime.scheduler.queue_try_send(&self.state, value)?;
            if woke_receiver {
                pend_pendsv_locked();
            }
            Ok(())
        })
    }
}

impl<const CAP: usize> Default for Queue<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

/// Event flag group for preemptive tasks and kernel-aware interrupts.
///
/// Bits are latched: [`Self::set`] ORs bits in and wakes every waiter whose
/// `Any`/`All` condition is met, [`Self::clear`] removes bits explicitly, and
/// blocking waits never consume bits. `set`/`clear` are non-blocking and safe
/// from thread context or a kernel-aware interrupt handler; urgent context
/// returns [`EventError::UrgentContext`] without touching state. Blocking
/// `wait`/`wait_timeout` must be called from task context.
pub struct Event {
    state: EventState,
}

impl Event {
    /// Creates an event group with no bits set.
    pub const fn new() -> Self {
        Self {
            state: EventState::new(),
        }
    }

    /// Returns the current latched event bits.
    pub fn bits(&self) -> u32 {
        self.state.bits()
    }

    /// Returns the number of tasks currently waiting on this event.
    pub fn waiter_count(&self) -> u32 {
        self.state.waiter_count()
    }

    /// Sets event bits and wakes every satisfied waiter.
    ///
    /// Returns whether at least one waiting task was made ready; a ready task
    /// is scheduled by PendSV after the call. A zero mask returns
    /// [`EventError::InvalidMask`]. Urgent context returns
    /// [`EventError::UrgentContext`] without changing state.
    pub fn set(&self, mask: u32) -> Result<bool, EventError> {
        if interrupt::in_urgent_interrupt() {
            return Err(EventError::UrgentContext);
        }
        let context = if interrupt::in_interrupt() {
            ExecutionContext::Interrupt
        } else {
            ExecutionContext::Thread
        };
        with_runtime(|runtime| {
            let woke = runtime.scheduler.event_set(&self.state, mask, context)?;
            if woke {
                pend_pendsv_locked();
            }
            Ok(woke)
        })
    }

    /// Clears event bits and returns the remaining bits.
    ///
    /// A zero mask returns [`EventError::InvalidMask`]. Urgent context returns
    /// [`EventError::UrgentContext`] without changing state.
    pub fn clear(&self, mask: u32) -> Result<u32, EventError> {
        if interrupt::in_urgent_interrupt() {
            return Err(EventError::UrgentContext);
        }
        let context = if interrupt::in_interrupt() {
            ExecutionContext::Interrupt
        } else {
            ExecutionContext::Thread
        };
        with_runtime(|runtime| runtime.scheduler.event_clear(&self.state, mask, context))
    }

    /// Waits until `mask` is satisfied under `mode` and returns the event bits.
    ///
    /// Must be called from task context; kernel-aware interrupt context returns
    /// [`EventError::InterruptContext`] and urgent context returns
    /// [`EventError::UrgentContext`] without touching state.
    pub fn wait(&self, mask: u32, mode: EventWaitMode) -> Result<u32, EventError> {
        self.wait_until(mask, mode, None)
    }

    /// Waits up to `ticks` kernel ticks for `mask` under `mode`.
    ///
    /// Returns the event bits when satisfied or [`EventError::Timeout`] after
    /// removing this task from the event wait list. A zero timeout succeeds
    /// immediately if the condition is already met and otherwise returns
    /// `Timeout` without blocking.
    pub fn wait_timeout(
        &self,
        mask: u32,
        mode: EventWaitMode,
        ticks: u32,
    ) -> Result<u32, EventError> {
        let deadline = Some(deadline_after(now(), ticks));
        self.wait_until(mask, mode, deadline)
    }

    fn wait_until(
        &self,
        mask: u32,
        mode: EventWaitMode,
        deadline: Option<Tick>,
    ) -> Result<u32, EventError> {
        if interrupt::in_urgent_interrupt() {
            return Err(EventError::UrgentContext);
        }
        if interrupt::in_interrupt() {
            return Err(EventError::InterruptContext);
        }
        loop {
            let outcome = with_runtime(|runtime| {
                let now = TICK.load(Ordering::Relaxed);
                let outcome = runtime.scheduler.event_wait_until(
                    &self.state,
                    mode,
                    mask,
                    ExecutionContext::Thread,
                    deadline,
                    now,
                );
                if matches!(outcome, Ok(EventWaitOutcome::Blocked)) {
                    pend_action_locked(runtime, PendingAction::Block);
                }
                outcome
            });
            match outcome {
                Ok(EventWaitOutcome::Satisfied { bits }) => return Ok(bits),
                Ok(EventWaitOutcome::Blocked) => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

impl Default for Event {
    fn default() -> Self {
        Self::new()
    }
}

/// Static-safe software timer handle for preemptive tasks.
///
/// The handle binds to one scheduler timer slot on its first successful start
/// and reuses that slot for later starts and stops. Callbacks run from the
/// scheduler switch path with the kernel runtime locked, so they must be short
/// and must not call kernel APIs; updating atomics or urgent-safe state is the
/// intended use. Timer operations are rejected from kernel-aware interrupt
/// context with [`TimerError::InterruptContext`] and from urgent interrupt
/// context with [`TimerError::UrgentContext`].
pub struct Timer {
    handle: SoftwareTimer,
}

impl Timer {
    /// Creates an unbound software timer handle.
    pub const fn new() -> Self {
        Self {
            handle: SoftwareTimer::new(),
        }
    }

    /// Starts or restarts this timer as a one-shot timer for `ticks` ticks.
    pub fn start_one_shot(
        &self,
        ticks: u32,
        callback: TimerCallback,
    ) -> Result<TimerId, TimerError> {
        self.start(TimerMode::OneShot, ticks, callback)
    }

    /// Starts or restarts this timer as a periodic timer with period `ticks`.
    pub fn start_periodic(
        &self,
        ticks: u32,
        callback: TimerCallback,
    ) -> Result<TimerId, TimerError> {
        self.start(TimerMode::Periodic, ticks, callback)
    }

    fn start(
        &self,
        mode: TimerMode,
        ticks: u32,
        callback: TimerCallback,
    ) -> Result<TimerId, TimerError> {
        if interrupt::in_urgent_interrupt() {
            return Err(TimerError::UrgentContext);
        }
        if interrupt::in_interrupt() {
            return Err(TimerError::InterruptContext);
        }
        with_runtime(|runtime| {
            let now = TICK.load(Ordering::Relaxed);
            runtime
                .scheduler
                .start_timer(&self.handle, mode, ticks, callback, now)
        })
    }

    /// Stops this timer while keeping its slot bound to this handle.
    pub fn stop(&self) -> Result<(), TimerError> {
        if interrupt::in_urgent_interrupt() {
            return Err(TimerError::UrgentContext);
        }
        if interrupt::in_interrupt() {
            return Err(TimerError::InterruptContext);
        }
        with_runtime(|runtime| runtime.scheduler.stop_timer(&self.handle))
    }

    /// Returns a read-only snapshot of this timer, or `None` if it has never
    /// been started. Urgent context returns `None` without touching runtime
    /// state.
    pub fn info(&self) -> Option<TimerInfo> {
        if interrupt::in_urgent_interrupt() {
            return None;
        }
        with_runtime(|runtime| runtime.scheduler.timer_info(&self.handle))
    }

    /// Returns whether this timer is currently armed.
    pub fn is_active(&self) -> bool {
        self.info().is_some_and(|info| info.active)
    }
}

/// Returns a read-only snapshot of a bound software timer slot by ID.
///
/// In urgent interrupt context this returns `None` without borrowing the
/// runtime. Bound but stopped slots are still reported with `active == false`.
pub fn timer_info_by_id(id: TimerId) -> Option<TimerInfo> {
    if interrupt::in_urgent_interrupt() {
        return None;
    }
    with_runtime(|runtime| runtime.scheduler.timer_info_by_id(id))
}

impl Default for Timer {
    fn default() -> Self {
        Self::new()
    }
}

/// One-message coalescing wake channel for the async executor task.
static ASYNC_WAKE_QUEUE: Queue<1> = Queue::new();

/// Signals the preemptive task that runs the async executor.
///
/// Safe from thread context and kernel-aware interrupt handlers. Multiple
/// signals coalesce into one queued token; returns [`QueueError::UrgentContext`]
/// from an urgent handler without waking the task, matching the kernel rule
/// that urgent handlers never touch scheduler state. Callers that only need a
/// best-effort wake can ignore the result.
pub fn signal_async_wake() -> Result<(), QueueError> {
    ASYNC_WAKE_QUEUE.try_send(1)
}

/// Blocks the calling preemptive task until an async wake signal arrives.
///
/// The task moves to `Waiting` and the scheduler runs the built-in idle `WFI`
/// context instead of busy-polling. A kernel-aware interrupt or another task
/// calling [`signal_async_wake`] wakes it. Must be called from task context.
pub fn wait_async_wake() -> Result<(), QueueError> {
    ASYNC_WAKE_QUEUE.receive().map(|_| ())
}

/// C-callable yield entry used by assembly register-preservation probes.
#[no_mangle]
pub extern "C" fn nano_rx_yield_now() {
    let _ = yield_now();
}

fn park() -> ! {
    loop {
        asm::wfi();
    }
}

fn read_canary(bounds: StackBounds) -> u32 {
    // SAFETY: `bounds` was derived from a task stack moved into `spawn` for
    // `'static` or from the runtime's static idle stack. Both remain owned and
    // unaliased for the life of the program, and the canary address is the
    // 4-byte-aligned low word of that stack. A volatile read observes any
    // intentional or accidental canary damage.
    unsafe { core::ptr::read_volatile(bounds.canary_addr() as *const u32) }
}

/// Checks the outgoing context's canary and saved PSP against its stack bounds.
///
/// The MPU guard catches writes into the 128-byte guard below the canary before
/// they corrupt memory below the stack. This switch-time check remains a
/// second line of defense: it catches deliberate canary damage, a saved PSP
/// outside the usable bounds, or a context that somehow bypassed the guard.
/// On failure the overflow is reported with the task ID and the system halts
/// without restoring the corrupted context.
fn check_outgoing_stack(bounds: Option<StackBounds>, task_id: u32, sp: u32) {
    let Some(bounds) = bounds else {
        DIAGNOSTICS.record_error(KernelError::new(ErrorCode::SchedulerInvalidState, sp));
        park();
    };
    let canary = read_canary(bounds);
    if let Err(reason) = bounds.check(sp, canary) {
        fault::report_stack_overflow(&fault::StackOverflowInfo {
            fault_code: kernel::diag::FaultCode::StackOverflow,
            code: ErrorCode::FaultStackOverflow,
            task_id,
            saved_sp: sp,
            bounds_low: bounds.low(),
            bounds_high: bounds.high(),
            canary,
            reason,
        });
    }
}

/// Programs the MPU guard for `bounds`, returning `false` if the bounds do not
/// describe a valid guarded stack.
fn set_active_guard(bounds: Option<StackBounds>) -> bool {
    let Some(bounds) = bounds else {
        return false;
    };
    let Some(guard) = StackGuard::below(bounds) else {
        return false;
    };
    crate::mpu::set_stack_guard(guard);
    true
}

/// Called by the PendSV assembly after saving the current task's context.
///
/// Receives the saved PSP of the outgoing task and returns the saved PSP of
/// the incoming task. Before selecting the next context it verifies the
/// outgoing stack's canary and saved PSP against the recorded bounds (including
/// the built-in idle stack) and reports a fatal stack overflow if either check
/// fails. Scheduling is performed by the kernel's `Schedule` using the latest
/// tick recorded by [`on_tick`]. If no task is ready, the built-in idle
/// context is returned instead. Before returning, the MPU stack guard region
/// is reprogrammed for the incoming task or idle stack so the next task runs
/// with its own guard active.
#[no_mangle]
pub extern "C" fn nano_rx_pendsv_switch(current_sp: u32) -> u32 {
    let next = with_runtime(|runtime| {
        // Read the tick inside the runtime critical section so SysTick cannot
        // update it between this snapshot and the scheduling decision.
        let now = TICK.load(Ordering::Relaxed);
        account_elapsed_locked(runtime, now);
        let action = core::mem::replace(
            &mut runtime.pending_action,
            PendingAction::Task(TaskAction::Yield),
        );

        if runtime.in_idle {
            check_outgoing_stack(runtime.idle_bounds, IDLE_TASK_ID, current_sp);
            runtime.idle_sp = current_sp;
            if let Some((id, sp)) = runtime.scheduler.switch_from_idle(now) {
                runtime.in_idle = false;
                if !set_active_guard(runtime.scheduler.bounds(id)) {
                    return 0;
                }
                return sp;
            }
            if !set_active_guard(runtime.idle_bounds) {
                return 0;
            }
            return runtime.idle_sp;
        }

        let current = runtime.scheduler.current();
        let bounds = current.and_then(|id| runtime.scheduler.bounds(id));
        let task_id = current.map_or(IDLE_TASK_ID, |id| id.index() as u32);
        check_outgoing_stack(bounds, task_id, current_sp);

        let next = match action {
            PendingAction::Task(action) => runtime.scheduler.switch(current_sp, action, now),
            PendingAction::Block => runtime.scheduler.switch_blocked(current_sp, now),
            PendingAction::Exit => runtime.scheduler.switch_exit(current_sp, now),
        };
        match next {
            Some((id, sp)) => {
                runtime.in_idle = false;
                if !set_active_guard(runtime.scheduler.bounds(id)) {
                    return 0;
                }
                sp
            }
            None => {
                runtime.in_idle = true;
                runtime.idle_switches = runtime.idle_switches.wrapping_add(1);
                if !set_active_guard(runtime.idle_bounds) {
                    return 0;
                }
                runtime.idle_sp
            }
        }
    });

    if next == 0 {
        with_runtime(|runtime| {
            runtime
                .scheduler
                .record_error(ErrorCode::SchedulerInvalidState, current_sp);
        });
        park();
    }
    next
}
