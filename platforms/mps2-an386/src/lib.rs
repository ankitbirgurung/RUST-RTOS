#![no_std]
#![cfg(target_arch = "arm")]
//! Platform support for the QEMU `mps2-an386` machine.
//!
//! This is the ARM MPS2 FPGA image described by ARM AN386: a Cortex-M4 at
//! 25 MHz with CMSDK APB UARTs and timers, 4 MiB of ZBT SSRAM at address 0,
//! and 4 MiB of ZBT SSRAM at `0x2000_0000`. It is a development platform for
//! QEMU, not an STM32. No STM32 peripheral addresses or PAC types are used
//! here.
//!
//! The crate is compiled only for ARM targets; host builds see an empty crate
//! so `cargo build --workspace` and host tests do not depend on Cortex-M
//! register code.

pub mod interrupt;
#[cfg(feature = "selftests")]
pub mod selftest;
pub mod semihosting;
pub mod timer;
pub mod timer0;
pub mod timer1;
pub mod uart;
#[cfg(feature = "usb-storage")]
pub mod usb_disk;
pub mod vectors;

pub use vectors::__INTERRUPTS;

use cortex_m::peripheral::NVIC;
use cortex_m_arch::interrupt::{PRIORITY_KERNEL_AWARE, PRIORITY_URGENT};

/// System clock of the QEMU MPS2 AN386 model, in hertz (QEMU `SYSCLK_FRQ`).
pub const SYSCLK_HZ: u32 = 25_000_000;

/// CPU architecture description used in the boot identification.
pub const ARCHITECTURE_NAME: &str = "ARM Cortex-M4F";

/// Platform description used in the boot identification.
pub const PLATFORM_NAME: &str = "QEMU ARM MPS2 AN386 (Cortex-M4)";

/// ZBT SSRAM1: 4 MiB at address 0. QEMU loads `-kernel` ELF images here.
pub const FLASH_BASE: u32 = 0x0000_0000;
/// Size of the code/vector-table region.
pub const FLASH_SIZE: u32 = 4 * 1024 * 1024;
/// ZBT SSRAM2&3: 4 MiB at `0x2000_0000`.
pub const RAM_BASE: u32 = 0x2000_0000;
/// Size of the data/stack region.
pub const RAM_SIZE: u32 = 4 * 1024 * 1024;
/// Initial main stack pointer (`ORIGIN(RAM) + LENGTH(RAM)`).
pub const STACK_TOP: u32 = RAM_BASE + RAM_SIZE;

/// NVIC interrupt numbers used by this platform's drivers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Interrupt {
    /// UART0 receive interrupt, wired to external interrupt 0 on MPS2 AN386.
    UART0RX = 0,
    /// UART0 transmit interrupt, wired to external interrupt 1 on MPS2 AN386.
    UART0TX = 1,
    /// CMSDK APB Timer0, wired to external interrupt 8 on MPS2 AN386.
    Timer0 = 8,
    /// CMSDK APB Timer1, wired to external interrupt 9 on MPS2 AN386.
    Timer1 = 9,
}

// SAFETY: `Interrupt` is a fieldless enum of distinct MPS2 AN386 external
// interrupt numbers; UART0RX is IRQ 0, UART0TX is IRQ 1, Timer0 is IRQ 8, and
// Timer1 is IRQ 9 as wired by QEMU's hw/arm/mps2.c.
unsafe impl cortex_m::interrupt::InterruptNumber for Interrupt {
    fn number(self) -> u16 {
        self as u16
    }
}

/// Sets the NVIC priority of every MPS2 external interrupt used by NANO-RX.
///
/// Timer1 is the urgent interrupt level (`PRIORITY_URGENT`, `0x40`): the
/// preemptive kernel's `BASEPRI` critical sections never mask it. Timer0,
/// UART0RX, and UART0TX are kernel-aware (`PRIORITY_KERNEL_AWARE`, `0x80`):
/// their handlers may call the non-blocking `*_from_isr` kernel APIs, and the
/// kernel masks them while it holds shared state. Firmware calls this once
/// during boot preparation, before any of these interrupts is unmasked or
/// pended.
pub fn configure_interrupt_priorities(nvic: &mut NVIC) {
    // SAFETY: `nvic` is the unique Cortex-M NVIC handle returned by
    // `cortex_m_arch::boot::init`, and this runs once during boot before the
    // affected interrupts are unmasked. Every `Interrupt` variant is a distinct
    // MPS2 AN386 external IRQ with an explicit priority; no active
    // priority-based critical section exists at boot, so changing these
    // priorities cannot weaken one.
    unsafe {
        nvic.set_priority(Interrupt::UART0RX, PRIORITY_KERNEL_AWARE);
        nvic.set_priority(Interrupt::UART0TX, PRIORITY_KERNEL_AWARE);
        nvic.set_priority(Interrupt::Timer0, PRIORITY_KERNEL_AWARE);
        nvic.set_priority(Interrupt::Timer1, PRIORITY_URGENT);
    }
}
