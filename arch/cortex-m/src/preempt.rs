//! Preemptive task registration and PendSV scheduling for Cortex-M.
//!
//! The kernel's [`PreemptScheduler`] makes all scheduling decisions using
//! [`Schedule`]; this module only stores the global runtime state, builds
//! initial frames through `kernel::context`, and bridges PendSV to the
//! scheduler.

use core::cell::UnsafeCell;

use cortex_m::asm;
use cortex_m::peripheral::SCB;
use kernel::context::write_initial_frame;
use kernel::diag::ErrorCode;
use kernel::preempt::PreemptScheduler;
use kernel::scheduler::RegisterError;
use kernel::task::{TaskAction, TaskId};

/// Maximum number of preemptive tasks supported by this architecture runtime.
pub const MAX_TASKS: usize = 8;

/// Error returned when a task cannot be spawned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnError {
    /// All task slots are occupied.
    Full,
    /// The stack slice is too small or its initial frame would not be 8-byte
    /// aligned.
    InvalidStack,
}

struct Runtime {
    scheduler: PreemptScheduler<MAX_TASKS>,
}

struct RuntimeCell(UnsafeCell<Runtime>);

// SAFETY: the Cortex-M target is single-core. Thread-context entry points
// mask interrupts with PRIMASK while touching the runtime, and the only
// handler access is from PendSV, which has the lowest priority and cannot be
// re-entered. SysTick only pends PendSV; it never touches this cell.
unsafe impl Sync for RuntimeCell {}

static RUNTIME: RuntimeCell = RuntimeCell(UnsafeCell::new(Runtime {
    scheduler: PreemptScheduler::new(),
}));

fn with_runtime<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    // SAFETY: callers are either PRIMASK-masked thread-context functions or
    // the non-reentrant PendSV handler; see the `RuntimeCell` Sync comment.
    let runtime = unsafe { &mut *RUNTIME.0.get() };
    f(runtime)
}

/// Builds an initial task frame at the top of `stack` and registers the task.
///
/// The stack must be at least 208 bytes and the frame start must be 8-byte
/// aligned. `arg` is passed to `entry` in `r0`.
pub fn spawn(
    stack: &mut [u32],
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
        with_runtime(|runtime| runtime.scheduler.start().map(|(_, sp)| sp))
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

/// Pends PendSV to request a context switch from task code.
pub fn yield_now() {
    SCB::set_pendsv();
    asm::dsb();
    asm::isb();
}

/// Pends PendSV from an interrupt handler (for example SysTick time slicing).
pub fn request_switch() {
    SCB::set_pendsv();
    asm::dsb();
    asm::isb();
}

/// C-callable yield entry used by assembly register-preservation probes.
#[no_mangle]
pub extern "C" fn nano_rx_yield_now() {
    yield_now();
}

/// Called by the PendSV assembly after saving the current task's context.
///
/// Receives the saved PSP of the outgoing task and returns the saved PSP of
/// the incoming task. Scheduling is performed by the kernel's `Schedule`.
#[no_mangle]
pub extern "C" fn nano_rx_pendsv_switch(current_sp: u32) -> u32 {
    let next = with_runtime(|runtime| runtime.scheduler.switch(current_sp, TaskAction::Yield, 0));

    match next {
        Some((_id, sp)) => sp,
        None => {
            with_runtime(|runtime| {
                runtime
                    .scheduler
                    .record_error(ErrorCode::SchedulerInvalidState, current_sp);
            });
            loop {
                asm::wfi();
            }
        }
    }
}
