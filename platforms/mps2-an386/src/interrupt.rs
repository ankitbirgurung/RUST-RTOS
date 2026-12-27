//! External interrupt handler declarations for the QEMU MPS2 AN386 machine.
//!
//! The names match the weak `PROVIDE` aliases in `platforms/mps2-an386/device.x`
//! and the 32 entries of [`crate::vectors::__INTERRUPTS`]. `cortex_m_rt::interrupt`
//! expands to a reference to `interrupt::<NAME>`, so firmware that defines an
//! interrupt handler imports this module.
//!
//! Inputs with verified peripheral names come from QEMU's `hw/arm/mps2.c`
//! (UARTs 0-4, timers, dual timer, SPI0/1, overflow, and Ethernet); the
//! remaining inputs use generic `IRQ<n>` names rather than guessed names.

extern "C" {
    /// UART0 receive interrupt (IRQ 0).
    pub fn UART0RX();
    /// UART0 transmit interrupt (IRQ 1).
    pub fn UART0TX();
    /// UART1 receive interrupt (IRQ 2).
    pub fn UART1RX();
    /// UART1 transmit interrupt (IRQ 3).
    pub fn UART1TX();
    /// UART2 receive interrupt (IRQ 4).
    pub fn UART2RX();
    /// UART2 transmit interrupt (IRQ 5).
    pub fn UART2TX();
    /// External interrupt 6.
    pub fn IRQ6();
    /// External interrupt 7.
    pub fn IRQ7();
    /// CMSDK APB Timer0 interrupt (IRQ 8).
    pub fn TIMER0();
    /// CMSDK APB Timer1 interrupt (IRQ 9).
    pub fn TIMER1();
    /// CMSDK APB dual timer interrupt (IRQ 10).
    pub fn DUALTIMER();
    /// SPI0 interrupt (IRQ 11).
    pub fn SPI0();
    /// UART overflow interrupt (IRQ 12).
    pub fn UARTOVF();
    /// Ethernet interrupt (IRQ 13).
    pub fn ETHERNET();
    /// External interrupt 14.
    pub fn IRQ14();
    /// External interrupt 15.
    pub fn IRQ15();
    /// External interrupt 16.
    pub fn IRQ16();
    /// External interrupt 17.
    pub fn IRQ17();
    /// UART3 receive interrupt (IRQ 18).
    pub fn UART3RX();
    /// UART3 transmit interrupt (IRQ 19).
    pub fn UART3TX();
    /// UART4 receive interrupt (IRQ 20).
    pub fn UART4RX();
    /// UART4 transmit interrupt (IRQ 21).
    pub fn UART4TX();
    /// External interrupt 22.
    pub fn IRQ22();
    /// External interrupt 23.
    pub fn IRQ23();
    /// SPI1 interrupt (IRQ 24).
    pub fn SPI1();
    /// External interrupt 25.
    pub fn IRQ25();
    /// External interrupt 26.
    pub fn IRQ26();
    /// External interrupt 27.
    pub fn IRQ27();
    /// External interrupt 28.
    pub fn IRQ28();
    /// External interrupt 29.
    pub fn IRQ29();
    /// External interrupt 30.
    pub fn IRQ30();
    /// External interrupt 31.
    pub fn IRQ31();
}
