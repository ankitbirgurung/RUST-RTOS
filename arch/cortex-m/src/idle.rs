//! Cortex-M idle instruction wrapper.

/// Executes `WFI`, placing the core in low-power wait-for-interrupt state until
/// an interrupt becomes pending.
///
/// The executor calls this with interrupts masked after confirming that no task
/// is ready. A pending interrupt still wakes `WFI`; the executor then restores
/// the interrupt mask and rechecks task readiness.
#[inline]
pub fn wait_for_interrupt() {
    cortex_m::asm::wfi();
}
