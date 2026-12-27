//! Cortex-M interrupt masking and platform operations.
//!
//! `cortex-m`'s `interrupt::free` saves PRIMASK, disables interrupts, runs the
//! closure, and restores the previous PRIMASK value. This module exposes that
//! safe primitive through the hardware-independent [`Platform`] interface.

use kernel::platform::Platform;
use kernel::time::Tick;

use super::idle;

/// Cortex-M implementation of the executor's architecture interface.
#[derive(Clone, Copy, Debug, Default)]
pub struct CortexMPlatform;

impl CortexMPlatform {
    /// Creates a platform handle.
    pub const fn new() -> Self {
        Self
    }
}

impl Platform for CortexMPlatform {
    fn critical_section<R, F: FnOnce() -> R>(&self, f: F) -> R {
        // `free` saves PRIMASK, masks interrupts, runs `f`, and restores the
        // previous mask. No unsafe block is needed at this boundary.
        cortex_m::interrupt::free(|_| f())
    }

    fn wait_for_interrupt(&self, _next_deadline: Option<Tick>) {
        // SysTick is configured as a periodic 1 ms timebase, so the next tick
        // interrupt is always at most one tick away. No one-shot reprogramming
        // is required; the deadline is still checked after every wake-up.
        idle::wait_for_interrupt();
    }
}
