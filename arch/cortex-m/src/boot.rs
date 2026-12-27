//! Early Cortex-M boot initialization shared by all firmware images.
//!
//! Linker memory layout is supplied by the platform (each platform has its
//! own `memory.x`); this module only configures core architecture state.

use cortex_m::peripheral::Peripherals;

use super::{fault, set_vector_table};

extern "C" {
    /// Start of the vector table emitted by `cortex-m-rt`'s `link.x`.
    static __vector_table: u32;
}

/// Initializes state that must be configured before application code runs.
///
/// Call this once at the start of `main` and keep the returned core
/// peripherals for drivers that need them (for example, `SYST` for the timer).
/// The `cortex-m-rt` reset handler has already initialized `.data`/`.bss` and
/// enabled the FPU for the hard-float target; this function makes the kernel's
/// vector-table location explicit, enables the configurable fault handlers,
/// and hands out the core peripheral handles. The returned handles must not be
/// duplicated by calling this function more than once or by calling
/// `Peripherals::steal` separately.
pub fn init() -> Peripherals {
    // SAFETY: `boot::init` is called once at the start of `main`, before any
    // other code takes or steals core peripherals. The handles are returned to
    // the caller, so each core peripheral has at most one owner.
    let mut core = unsafe { Peripherals::steal() };

    // SAFETY: `__vector_table` is defined by `link.x` at the start of FLASH
    // for the platform's `memory.x`, is 128-byte aligned, and remains valid
    // for the lifetime of the image. `boot::init` runs before interrupts are
    // enabled and before the returned core peripherals are used.
    unsafe {
        set_vector_table(&mut core.SCB, core::ptr::addr_of!(__vector_table));
    }
    fault::enable_configurable_faults(&mut core.SCB);

    core
}
