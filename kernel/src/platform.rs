//! Execution-environment interface used by the hardware-independent kernel.
//!
//! The Cortex-M implementation lives in the separate `cortex-m-arch` crate;
//! host tests provide a simulated implementation. The executor only uses these
//! two operations from the underlying architecture.

use crate::time::Tick;

/// Architecture operations needed by the executor.
pub trait Platform {
    /// Runs `f` with interrupts masked and restores the previous interrupt
    /// state before returning, even if `f` returns early.
    fn critical_section<R, F: FnOnce() -> R>(&self, f: F) -> R;

    /// Waits for an interrupt (Cortex-M `WFI` on the target).
    ///
    /// The executor calls this with interrupts masked, after rechecking that no
    /// task is ready and no wake-up signal is pending. `next_deadline` is the
    /// earliest deadline among sleeping tasks, or `None` when only notification
    /// waits remain. A platform with a one-shot timer can use it to program the
    /// next wake-up; the MPS2 AN386 implementation uses a periodic 1 ms
    /// SysTick interrupt and therefore does not need to reprogram anything.
    fn wait_for_interrupt(&self, next_deadline: Option<Tick>);
}
