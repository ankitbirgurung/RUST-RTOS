//! Polling console driver for the CMSDK APB UART0 on MPS2 AN386.
//!
//! QEMU maps UART0 at `0x4000_4000` (RX interrupt 0, TX interrupt 1) and
//! connects it to the first `-serial` backend. The driver uses polled TX only;
//! no UART interrupt is enabled.
//!
//! Register layout (QEMU `hw/char/cmsdk-apb-uart.c` and the CMSDK APB UART
//! Technical Reference Manual):
//!
//! | Offset | Register | Used bits |
//! | --- | --- | --- |
//! | 0x00 | DATA | TX byte (bits 7:0) |
//! | 0x04 | STATE | TXFULL (bit 0) |
//! | 0x08 | CTRL | TX_EN (bit 0), RX_EN (bit 1) |
//! | 0x10 | BAUDDIV | baud-rate divider, must be at least 16 |

use core::fmt::{self, Write};
use core::ptr::{read_volatile, write_volatile};

const UART0_BASE: usize = 0x4000_4000;
const DATA: usize = 0x00;
const STATE: usize = 0x04;
const CTRL: usize = 0x08;
const BAUDDIV: usize = 0x10;

const STATE_TXFULL: u32 = 1 << 0;
const CTRL_TX_EN: u32 = 1 << 0;
const CTRL_RX_EN: u32 = 1 << 1;

/// Baud-rate divider written to `BAUDDIV`. QEMU's UART model accepts output
/// independently of this value; 16 is the minimum legal CMSDK divider.
pub const BAUDDIV_VALUE: u32 = 16;

/// Polled UART0 console.
///
/// The type is a zero-sized handle to fixed MMIO registers, so it can be
/// copied freely and used from fault handlers without ownership of a
/// peripheral singleton.
#[derive(Clone, Copy, Debug, Default)]
pub struct Uart0;

impl Uart0 {
    /// Creates a console handle.
    pub const fn new() -> Self {
        Self
    }

    /// Enables UART0 transmitter and receiver.
    pub fn init(&self) {
        // SAFETY: UART0 is a fixed memory-mapped peripheral on MPS2 AN386 and
        // these are its documented configuration registers.
        unsafe {
            write_volatile((UART0_BASE + BAUDDIV) as *mut u32, BAUDDIV_VALUE);
            write_volatile((UART0_BASE + CTRL) as *mut u32, CTRL_TX_EN | CTRL_RX_EN);
        }
    }

    /// Reads the UART0 control register.
    pub fn ctrl(&self) -> u32 {
        // SAFETY: read-only access to the UART0 control register.
        unsafe { read_volatile((UART0_BASE + CTRL) as *const u32) }
    }

    /// Reads the UART0 baud divider register.
    pub fn bauddiv(&self) -> u32 {
        // SAFETY: read-only access to the UART0 baud divider register.
        unsafe { read_volatile((UART0_BASE + BAUDDIV) as *const u32) }
    }

    /// Reads the UART0 state register.
    pub fn state(&self) -> u32 {
        // SAFETY: read-only access to the UART0 state register.
        unsafe { read_volatile((UART0_BASE + STATE) as *const u32) }
    }

    /// Writes one raw byte, waiting while the transmit holding register is
    /// full. QEMU's model clears TXFULL as soon as the byte is accepted.
    pub fn write_byte(&self, byte: u8) {
        // SAFETY: polling STATE and writing DATA are the documented TX
        // sequence for the CMSDK APB UART.
        unsafe {
            while read_volatile((UART0_BASE + STATE) as *const u32) & STATE_TXFULL != 0 {
                core::hint::spin_loop();
            }
            write_volatile((UART0_BASE + DATA) as *mut u32, u32::from(byte));
        }
    }

    /// Writes a byte, translating `\n` to `\r\n` for serial terminals.
    pub fn put_byte(&self, byte: u8) {
        if byte == b'\n' {
            self.write_byte(b'\r');
        }
        self.write_byte(byte);
    }

    /// Writes a string through the polled console.
    pub fn put_str(&self, text: &str) {
        for byte in text.bytes() {
            self.put_byte(byte);
        }
    }
}

impl Write for Uart0 {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.put_str(text);
        Ok(())
    }
}

/// Runs `f` with UART0 while interrupts are masked.
///
/// This is the shared console lock for preemptive tasks: masking interrupts
/// keeps a task from being preempted in the middle of a formatted report, so
/// output from different tasks cannot interleave. It is intended for short
/// console writes only.
pub fn with_console<R>(f: impl FnOnce(&mut Uart0) -> R) -> R {
    cortex_m::interrupt::free(|_| {
        let mut console = Uart0::new();
        f(&mut console)
    })
}
