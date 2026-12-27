//! Preemptive task registration and PendSV scheduling for Cortex-M.
//!
//! The kernel's [`PreemptScheduler`] makes all scheduling decisions using
//! [`Schedule`]; this module only stores the global runtime state, builds
//! initial frames through `kernel::context`, bridges PendSV to the scheduler,
//! and provides an idle context that executes `WFI` when no task is ready.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m::asm;
use cortex_m::peripheral::SCB;
use kernel::context::write_initial_frame;
use kernel::diag::ErrorCode;
use kernel::preempt::PreemptScheduler;
use kernel::scheduler::RegisterError;
use kernel::task::{TaskAction, TaskId};
use kernel::time::Tick;

/// Maximum number of preemptive tasks supported by this architecture runtime.
pub const MAX_TASKS: usize = 8;

/// Stack size reserved for the built-in idle context, in 32-bit words.
const IDLE_STACK_WORDS: usize = 256;

/// Error returned when a task cannot be spawned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnError {
    /// All task slots are occupied.
    Full,
    /// The stack slice is too small or its initial frame would not be 8-byte
    /// aligned.
    InvalidStack,
}

#[repr(align(8))]
struct IdleStack([u32; IDLE_STACK_WORDS]);

struct Runtime {
    scheduler: PreemptScheduler<MAX_TASKS>,
    pending_action: TaskAction,
    idle_stack: IdleStack,
    idle_sp: u32,
    in_idle: bool,
    idle_switches: u32,
}

struct RuntimeCell(UnsafeCell<Runtime>);

// SAFETY: the Cortex-M target is single-core. Thread-context entry points
// mask interrupts with PRIMASK while touching the runtime, and the only
// handler access is from PendSV, which has the lowest priority and cannot be
// re-entered. SysTick only updates the separate atomic tick value and pends
// PendSV; it never touches this cell.
unsafe impl Sync for RuntimeCell {}

static RUNTIME: RuntimeCell = RuntimeCell(UnsafeCell::new(Runtime {
    scheduler: PreemptScheduler::new(),
    pending_action: TaskAction::Yield,
    idle_stack: IdleStack([0; IDLE_STACK_WORDS]),
    idle_sp: 0,
    in_idle: false,
    idle_switches: 0,
}));

/// Latest kernel tick supplied by the platform timer interrupt.
static TICK: AtomicU32 = AtomicU32::new(0);

fn with_runtime<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    // SAFETY: callers are either PRIMASK-masked thread-context functions or
    // the non-reentrant PendSV handler; see the `RuntimeCell` Sync comment.
    let runtime = unsafe { &mut *RUNTIME.0.get() };
    f(runtime)
}

/// Records the current kernel tick for sleep deadlines and wake-ups.
///
/// The platform SysTick handler must call this with the value returned by its
/// tick counter before pending `PendSV`.
pub fn set_tick(now: Tick) {
    TICK.store(now, Ordering::Relaxed);
}

/// Returns the latest kernel tick recorded by [`set_tick`].
pub fn now() -> Tick {
    TICK.load(Ordering::Relaxed)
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
/// alias it while the task may run. It must be at least 208 bytes and the frame
/// start must be 8-byte aligned. `arg` is passed to `entry` in `r0`.
pub fn spawn(
    stack: &'static mut [u32],
    entry: extern "C" fn(u32) -> !,
    arg: u32,
) -> Result<TaskId, SpawnError> {
    let entry_addr = entry as usize as u32;
    let sp = write_initial_frame(stack, entry_addr, arg).ok_or(SpawnError::InvalidStack)?;
    let sp = sp as u32;

    let result =
        cortex_m::interrupt::free(|_| with_runtime(|runtime| runtime.scheduler.register(sp)));
    result.map_err(|error| match error {
        RegisterError::Full => SpawnError::Full,
    })
}

/// Starts the first ready task and never returns to the caller.
pub fn start() -> ! {
    let initial_sp = cortex_m::interrupt::free(|_| {
        with_runtime(|runtime| {
            if runtime.idle_sp == 0 {
                let idle_entry_addr = idle_entry as *const () as usize as u32;
                let sp = write_initial_frame(&mut runtime.idle_stack.0, idle_entry_addr, 0)
                    .expect("preempt: idle stack too small");
                runtime.idle_sp = sp as u32;
            }
            runtime.scheduler.start().map(|(_, sp)| sp)
        })
    })
    .expect("preempt: no ready task to start");

    // SAFETY: `initial_sp` was built by `kernel::context::write_initial_frame`
    // for this architecture, points to a persistent static task stack, and
    // `start` is called once after all tasks are registered. The assembly
    // masks interrupts, sets PSP and BASEPRI so PendSV cannot run before the
    // task starts, enables interrupts, and exception-returns into the task
    // through SVCall using its saved EXC_RETURN.
    unsafe {
        cortex_m_arch_start_first_task(initial_sp);
    }
}

extern "C" {
    #[link_name = "nano_rx_start_first_task"]
    fn cortex_m_arch_start_first_task(initial_sp: u32) -> !;
}

/// Stores `action` and pends PendSV from thread context.
fn pend_switch(action: TaskAction) {
    cortex_m::interrupt::free(|_| {
        with_runtime(|runtime| runtime.pending_action = action);
        SCB::set_pendsv();
        asm::dsb();
        asm::isb();
    });
}

/// Pends PendSV to yield the calling task.
pub fn yield_now() {
    pend_switch(TaskAction::Yield);
}

/// Puts the calling task to sleep for `ticks` kernel ticks.
///
/// Must be called from task context. `ticks` is clamped by the kernel to
/// `MAX_SLEEP_TICKS`; zero ticks behaves as [`yield_now`]. The deadline is
/// armed when PendSV applies the action using the latest tick recorded by
/// [`set_tick`].
pub fn sleep(ticks: u32) {
    pend_switch(TaskAction::Sleep { ticks });
}

/// Pends PendSV from an interrupt handler (for example SysTick time slicing).
pub fn request_switch() {
    SCB::set_pendsv();
    asm::dsb();
    asm::isb();
}

/// Returns how many times the runtime has switched from a task to idle.
pub fn idle_switches() -> u32 {
    cortex_m::interrupt::free(|_| with_runtime(|runtime| runtime.idle_switches))
}

/// C-callable yield entry used by assembly register-preservation probes.
#[no_mangle]
pub extern "C" fn nano_rx_yield_now() {
    yield_now();
}

/// Called by the PendSV assembly after saving the current task's context.
///
/// Receives the saved PSP of the outgoing task and returns the saved PSP of
/// the incoming task. Scheduling is performed by the kernel's `Schedule` using
/// the latest tick recorded by [`set_tick`]. If no task is ready, the built-in
/// idle context is returned instead.
#[no_mangle]
pub extern "C" fn nano_rx_pendsv_switch(current_sp: u32) -> u32 {
    let now = TICK.load(Ordering::Relaxed);
    let next = with_runtime(|runtime| {
        let action = core::mem::replace(&mut runtime.pending_action, TaskAction::Yield);

        if runtime.in_idle {
            runtime.idle_sp = current_sp;
            if let Some((_id, sp)) = runtime.scheduler.switch_from_idle(now) {
                runtime.in_idle = false;
                return sp;
            }
            return runtime.idle_sp;
        }

        match runtime.scheduler.switch(current_sp, action, now) {
            Some((_id, sp)) => {
                runtime.in_idle = false;
                sp
            }
            None => {
                runtime.in_idle = true;
                runtime.idle_switches = runtime.idle_switches.wrapping_add(1);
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
        loop {
            asm::wfi();
        }
    }
    next
}
