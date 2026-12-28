//! Early Cortex-M boot initialization shared by all firmware images.
//!
//! Linker memory layout is supplied by the platform (each platform has its
//! own `memory.x`); this module only configures core architecture state.

use cortex_m::peripheral::scb::SystemHandler;
use cortex_m::peripheral::{Peripherals, FPU, SCB};

use super::interrupt::{PRIORITY_FAULT, PRIORITY_KERNEL_AWARE, PRIORITY_PENDSV, PRIORITY_SVCALL};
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
/// sets every configurable core exception priority explicitly, and hands out
/// the core peripheral handles. The returned handles must not be duplicated by
/// calling this function more than once or by calling `Peripherals::steal`
/// separately.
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
    configure_fpu_stacking(&mut core.FPU);
    configure_core_priorities(&mut core.SCB);

    core
}

/// Enables automatic FP context stacking and disables lazy stacking.
///
/// With `ASPEN = 1` and `LSPEN = 0`, exception entry always saves the
/// extended FP frame when the interrupted thread has an active FP context,
/// and sets `EXC_RETURN` bit 4 clear. PendSV can then save `s16`..`s31`
/// deterministically without triggering a deferred lazy-stack operation.
fn configure_fpu_stacking(fpu: &mut FPU) {
    const FPCCR_ASPEN: u32 = 1 << 31;
    const FPCCR_LSPEN: u32 = 1 << 30;

    let current = fpu.fpccr.read();
    // SAFETY: FPCCR is the writable Floating Point Context Control register.
    // This read-modify-write runs once at boot with interrupts not yet enabled
    // and changes only the ASPEN and LSPEN bits.
    unsafe {
        fpu.fpccr.write((current | FPCCR_ASPEN) & !FPCCR_LSPEN);
    }
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
}

/// Requests a full system reset through the Cortex-M `SYSRESETREQ` bit.
///
/// The `cortex-m` peripheral API writes the keyed AIRCR reset request, keeps
/// the configured priority grouping, and waits for the reset to take effect.
/// This function never returns on hardware or QEMU; after reset the firmware
/// starts again from its reset vector. Interrupts are masked first so no
/// handler can race the reset sequence.
pub fn system_reset() -> ! {
    fault::notify_safe_state(kernel::safety::SafeStateReason::Reset);
    cortex_m::interrupt::disable();
    cortex_m::asm::dsb();
    SCB::sys_reset()
}

/// Sets every configurable core exception priority explicitly.
///
/// - Configurable faults and `SVCall` run at priority `0x00`, higher urgency
///   than urgent interrupts, so `SVCall` can enter the first task while
///   `BASEPRI` masks kernel-aware interrupts and faults preempt urgent
///   handlers.
/// - `SysTick` is kernel-aware (`0x80`) because its handler calls the kernel
///   tick hook and must be masked by `BASEPRI` critical sections.
/// - `PendSV` is lowest (`0xFF`) so context switches run after all interrupt
///   work, including urgent and kernel-aware handlers.
fn configure_core_priorities(scb: &mut SCB) {
    // SAFETY: SHPR2/SHPR3 are the writable system-handler priority registers.
    // This runs once at boot before interrupts are enabled. The constants use
    // the top implemented priority bits, so every value is representable on
    // Cortex-M4 implementations with three or more priority bits. No handler
    // is active yet, so no priority-based critical section is weakened.
    unsafe {
        scb.set_priority(SystemHandler::MemoryManagement, PRIORITY_FAULT);
        scb.set_priority(SystemHandler::BusFault, PRIORITY_FAULT);
        scb.set_priority(SystemHandler::UsageFault, PRIORITY_FAULT);
        scb.set_priority(SystemHandler::DebugMonitor, PRIORITY_FAULT);
        scb.set_priority(SystemHandler::SVCall, PRIORITY_SVCALL);
        scb.set_priority(SystemHandler::SysTick, PRIORITY_KERNEL_AWARE);
        scb.set_priority(SystemHandler::PendSV, PRIORITY_PENDSV);
    }
}
