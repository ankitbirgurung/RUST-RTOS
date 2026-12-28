//! Cortex-M interrupt priority levels, critical sections, and platform
//! operations.
//!
//! NANO-RX has two interrupt priority levels:
//!
//! - **Urgent** ([`PRIORITY_URGENT`]): higher urgency (numerically lower
//!   priority) than [`BASEPRI_THRESHOLD`]. The preemptive kernel never masks
//!   urgent interrupts, even inside its critical sections. Urgent handlers
//!   must not call kernel functions or touch scheduler state; the kernel
//!   rejects those calls with an urgent-context error.
//! - **Kernel-aware** ([`PRIORITY_KERNEL_AWARE`]): priority equal to
//!   [`BASEPRI_THRESHOLD`] or numerically lower urgency. The kernel masks
//!   these interrupts with `BASEPRI` while it accesses shared scheduler state,
//!   so kernel-aware handlers may call the non-blocking `*_from_isr` kernel
//!   APIs.
//!
//! The preemptive runtime uses [`critical_section`], which raises `BASEPRI`
//! to [`BASEPRI_THRESHOLD`] and restores the previous value. The cooperative
//! compatibility executor's [`CortexMPlatform`] keeps its original `PRIMASK`
//! critical section and `WFI` path unchanged.
//!
//! All priority constants use the top implemented priority bits (Cortex-M4
//! implements at least three priority bits), so the same byte values read
//! back unchanged on every supported implementation.

use cortex_m::asm;
use cortex_m::interrupt::InterruptNumber;
use cortex_m::peripheral::scb::SystemHandler;
use cortex_m::peripheral::{NVIC, SCB};
use cortex_m::register::basepri;
use kernel::platform::Platform;
use kernel::time::Tick;

use super::idle;

/// Highest configurable priority, used by configurable fault handlers.
pub const PRIORITY_FAULT: u8 = 0x00;

/// Priority of `SVCall`, which must remain higher urgency than
/// [`BASEPRI_THRESHOLD`] so the start sequence can enter the first task while
/// kernel-aware interrupts stay masked.
pub const PRIORITY_SVCALL: u8 = 0x00;

/// Urgent interrupt priority. Urgent interrupts are never masked by the
/// preemptive kernel's `BASEPRI` critical sections.
pub const PRIORITY_URGENT: u8 = 0x40;

/// Kernel-aware interrupt priority: `SysTick`, `UART0RX`, `UART0TX`, `Timer0`,
/// and any other interrupt that calls kernel APIs. The kernel masks this level
/// (and every numerically higher value) while it holds shared state.
pub const PRIORITY_KERNEL_AWARE: u8 = 0x80;

/// Lowest priority, used by `PendSV`. `0xFF` sets every implemented priority
/// bit, so it is the lowest configurable priority on every Cortex-M
/// implementation.
pub const PRIORITY_PENDSV: u8 = 0xFF;

/// `BASEPRI` value used by the preemptive kernel's critical sections. It masks
/// kernel-aware and lower-priority interrupts while leaving urgent interrupts
/// and `SVCall`/faults unmasked.
pub const BASEPRI_THRESHOLD: u8 = PRIORITY_KERNEL_AWARE;

/// Computes the mask to write for a critical section entered with `previous`.
///
/// `BASEPRI == 0` means no masking. A nonzero value masks every priority that
/// is numerically greater than or equal to the value. The kernel must never
/// weaken an already stronger mask (for example `BASEPRI = 0x40` masks urgent
/// interrupts too), so it only raises the mask to [`BASEPRI_THRESHOLD`] when
/// the current mask is disabled or weaker than the threshold.
const fn effective_mask(previous: u8) -> u8 {
    if previous == 0 || previous > BASEPRI_THRESHOLD {
        BASEPRI_THRESHOLD
    } else {
        previous
    }
}

/// Restores `BASEPRI` when dropped unless the caller hands the mask over to
/// the start-first-task assembly.
pub(crate) struct KernelCriticalSection {
    previous: u8,
    mask: u8,
}

impl KernelCriticalSection {
    /// Enters a nested-safe kernel-aware critical section.
    pub(crate) fn enter() -> Self {
        let previous = basepri::read();
        let mask = effective_mask(previous);
        if mask != previous {
            // SAFETY: BASEPRI is the Cortex-M base-priority mask register.
            // Raising it only masks kernel-aware and lower-priority interrupts
            // for the duration of the critical section; the previous value is
            // restored by `Drop` (or intentionally kept by `keep_masked`).
            unsafe {
                basepri::write(mask);
            }
        }
        Self { previous, mask }
    }

    /// Leaves the mask raised so the start-first-task assembly can take over
    /// the transition into the first task.
    pub(crate) fn keep_masked(self) {
        core::mem::forget(self);
    }
}

impl Drop for KernelCriticalSection {
    fn drop(&mut self) {
        if self.mask != self.previous {
            // SAFETY: BASEPRI is the Cortex-M base-priority mask register and
            // `previous` is the exact value read when this guard was entered.
            // Restoring it re-enables the interrupts masked by this guard while
            // preserving any stronger mask that existed before.
            unsafe {
                basepri::write(self.previous);
            }
            // Ensure the restored mask takes effect before the caller continues
            // (and before any following code can rely on a pending interrupt
            // being delivered). See the Armv7-M exception priority rules.
            asm::isb();
        }
    }
}

/// Runs `f` with kernel-aware interrupts masked via `BASEPRI`.
///
/// Urgent interrupts remain enabled and can preempt `f`; they must not call
/// kernel functions. Nested calls are safe: an inner section keeps an already
/// stronger mask and otherwise leaves the outer section's mask in place.
pub fn critical_section<R>(f: impl FnOnce() -> R) -> R {
    let _guard = KernelCriticalSection::enter();
    f()
}

/// Reads the current Interrupt Program Status Register value (IPSR).
fn read_ipsr() -> u32 {
    let ipsr: u32;
    // SAFETY: MRS reads IPSR into a register without touching memory or
    // changing processor state. IPSR is zero in Thread mode and holds the
    // active exception number in Handler mode.
    unsafe {
        core::arch::asm!(
            "mrs {}, ipsr",
            out(reg) ipsr,
            options(nomem, nostack, preserves_flags)
        );
    }
    ipsr & 0x1FF
}

/// Wrapper used to look up the priority of an external interrupt read from
/// IPSR.
#[derive(Clone, Copy)]
struct RawInterrupt(u16);

// SAFETY: RawInterrupt is constructed only from an active external exception
// number read from IPSR (16..=511). The NVIC priority array has 496 byte
// entries, so `exception - 16` is always in bounds and every value maps to a
// distinct external interrupt slot.
unsafe impl InterruptNumber for RawInterrupt {
    fn number(self) -> u16 {
        self.0
    }
}

/// Returns the hardware priority byte of the active exception number.
///
/// Fixed-priority exceptions (NMI and HardFault) and reserved exception
/// numbers are treated as higher urgency than every configurable priority.
fn active_exception_priority(exception: u32) -> u8 {
    match exception {
        4 => SCB::get_priority(SystemHandler::MemoryManagement),
        5 => SCB::get_priority(SystemHandler::BusFault),
        6 => SCB::get_priority(SystemHandler::UsageFault),
        11 => SCB::get_priority(SystemHandler::SVCall),
        12 => SCB::get_priority(SystemHandler::DebugMonitor),
        14 => SCB::get_priority(SystemHandler::PendSV),
        15 => SCB::get_priority(SystemHandler::SysTick),
        n if (16..=511).contains(&n) => NVIC::get_priority(RawInterrupt((n - 16) as u16)),
        // NMI, HardFault, and reserved/unused system exceptions have fixed or
        // higher-than-configurable urgency.
        _ => 0,
    }
}

/// Returns whether the CPU is currently executing in Handler mode.
pub fn in_interrupt() -> bool {
    read_ipsr() != 0
}

/// Returns whether the CPU is currently executing in an urgent interrupt
/// handler.
///
/// This is true in Handler mode when the active exception's priority is
/// numerically lower (higher urgency) than [`BASEPRI_THRESHOLD`]. It is false
/// in Thread mode, in kernel-aware handlers, and in `PendSV`.
pub fn in_urgent_interrupt() -> bool {
    let exception = read_ipsr();
    exception != 0 && active_exception_priority(exception) < BASEPRI_THRESHOLD
}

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
        // The cooperative compatibility executor intentionally keeps the
        // original PRIMASK-based critical section unchanged.
        cortex_m::interrupt::free(|_| f())
    }

    fn wait_for_interrupt(&self, _next_deadline: Option<Tick>) {
        // SysTick is configured as a periodic 1 ms timebase, so the next tick
        // interrupt is always at most one tick away. No one-shot reprogramming
        // is required; the deadline is still checked after every wake-up.
        idle::wait_for_interrupt();
    }
}
