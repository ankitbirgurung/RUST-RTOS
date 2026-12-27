//! MPS2 AN386 external interrupt vector table.
//!
//! Cortex-M4 on the AN386 image has 32 external interrupt inputs. This table
//! is placed in `.vector_table.interrupts` by `cortex-m-rt`'s `link.x`, right
//! after the 16 core exception vectors. The names correspond to the weak
//! aliases in `platforms/mps2-an386/device.x`; firmware overrides an entry by
//! defining a handler with the same name (for example
//! `#[cortex_m_rt::interrupt] fn TIMER0()`).

use crate::interrupt::*;

/// One vector table entry: either a handler address or a reserved zero word.
#[repr(C)]
#[allow(dead_code)]
pub union Vector {
    handler: unsafe extern "C" fn(),
    reserved: u32,
}

/// External interrupt vectors, IRQ0 through IRQ31.
#[link_section = ".vector_table.interrupts"]
#[no_mangle]
pub static __INTERRUPTS: [Vector; 32] = [
    Vector { handler: UART0RX },
    Vector { handler: UART0TX },
    Vector { handler: UART1RX },
    Vector { handler: UART1TX },
    Vector { handler: UART2RX },
    Vector { handler: UART2TX },
    Vector { handler: IRQ6 },
    Vector { handler: IRQ7 },
    Vector { handler: TIMER0 },
    Vector { handler: TIMER1 },
    Vector { handler: DUALTIMER },
    Vector { handler: SPI0 },
    Vector { handler: UARTOVF },
    Vector { handler: ETHERNET },
    Vector { handler: IRQ14 },
    Vector { handler: IRQ15 },
    Vector { handler: IRQ16 },
    Vector { handler: IRQ17 },
    Vector { handler: UART3RX },
    Vector { handler: UART3TX },
    Vector { handler: UART4RX },
    Vector { handler: UART4TX },
    Vector { handler: IRQ22 },
    Vector { handler: IRQ23 },
    Vector { handler: SPI1 },
    Vector { handler: IRQ25 },
    Vector { handler: IRQ26 },
    Vector { handler: IRQ27 },
    Vector { handler: IRQ28 },
    Vector { handler: IRQ29 },
    Vector { handler: IRQ30 },
    Vector { handler: IRQ31 },
];
