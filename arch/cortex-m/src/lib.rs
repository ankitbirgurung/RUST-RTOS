#![no_std]
#![cfg(all(target_arch = "arm", target_os = "none"))]
//! Cortex-M4F architecture support for NANO-RX.
//!
//! This crate is the only place in the workspace that owns architecture
//! intrinsics, VTOR setup, interrupt priorities, `BASEPRI` kernel critical
//! sections, the cooperative executor's `PRIMASK` critical section, `WFI`
//! idle, configurable fault handlers, and the bare-metal panic handler. It has
//! no STM32 or MPS2 peripheral addresses. The `kernel` crate stays
//! hardware-independent and free of `unsafe`.
//!
//! The crate is compiled only for bare-metal ARM targets; host builds see an
//! empty crate so `cargo test --workspace` does not link Cortex-M register code.

pub mod boot;
pub mod context;
pub mod fault;
pub mod idle;
pub mod interrupt;
pub mod mpu;
pub mod preempt;
pub mod waker;

pub use interrupt::CortexMPlatform;

use ::cortex_m::asm;
use ::cortex_m::peripheral::SCB;

/// Points the Vector Table Offset Register (VTOR) at `vector_table`.
///
/// `cortex-m-rt` does not write VTOR itself; on a normal boot the reset value
/// works through the platform's boot alias. Writing VTOR makes the table
/// location explicit and keeps the image correct if it is entered through a
/// bootloader that left VTOR pointing somewhere else.
///
/// # Safety
///
/// `vector_table` must be 128-byte aligned and point to a valid vector table
/// that remains valid for as long as the image executes. This function must run
/// before interrupts are enabled and before any other code uses the vector
/// table.
pub unsafe fn set_vector_table(scb: &mut SCB, vector_table: *const u32) {
    scb.vtor.write(vector_table as u32);

    // ARMv7-M requires a DSB followed by an ISB after changing VTOR.
    asm::dsb();
    asm::isb();
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    fault::panic(info)
}
