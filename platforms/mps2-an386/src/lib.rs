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
pub mod selftest;
pub mod semihosting;
pub mod timer;
pub mod timer0;
pub mod uart;
pub mod vectors;

pub use vectors::__INTERRUPTS;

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
}

// SAFETY: `Interrupt` is a fieldless enum of distinct MPS2 AN386 external
// interrupt numbers; UART0RX is IRQ 0, UART0TX is IRQ 1, and Timer0 is IRQ 8
// as wired by QEMU's hw/arm/mps2.c.
unsafe impl cortex_m::interrupt::InterruptNumber for Interrupt {
    fn number(self) -> u16 {
        self as u16
    }
}
