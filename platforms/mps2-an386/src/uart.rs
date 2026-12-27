//! Polling console driver for the CMSDK APB UART0 on MPS2 AN386.
//!
//! QEMU maps UART0 at `0x4000_4000` (RX interrupt 0, TX interrupt 1) and
//! connects it to the first `-serial` backend. Transmit is polled; receive is
//! polled during boot and can be switched to the RX interrupt for the shell.
//!
//! Register layout (QEMU `hw/char/cmsdk-apb-uart.c` and the CMSDK APB UART
//! Technical Reference Manual):
//!
//! | Offset | Register | Used bits |
//! | --- | --- | --- |
//! | 0x00 | DATA | TX byte / received byte (bits 7:0) |
//! | 0x04 | STATE | TXFULL (bit 0), RXFULL (bit 1), TXOVERRUN (bit 2), RXOVERRUN (bit 3) |
//! | 0x08 | CTRL | TX_EN (bit 0), RX_EN (bit 1), TX_INTEN (bit 2), RX_INTEN (bit 3), TXO_INTEN (bit 4), RXO_INTEN (bit 5) |
//! | 0x0C | INTSTATUS | TX (bit 0), RX (bit 1), TXO (bit 2), RXO (bit 3); write 1 to clear |
//! | 0x10 | BAUDDIV | baud-rate divider, must be at least 16 |
//!
//! QEMU latches `INTSTATUS.RX` when a byte arrives with `CTRL.RX_INTEN` set
//! and does not clear that bit when `DATA` is read, so the interrupt handler
//! must both drain `STATE.RXFULL` and write 1 to `INTSTATUS.RX`. `STATE` bits
//! 2 and 3 are write-one-to-clear on QEMU and CMSDK hardware.

use core::fmt::{self, Write};
use core::ptr::{read_volatile, write_volatile};

const UART0_BASE: usize = 0x4000_4000;
const DATA: usize = 0x00;
const STATE: usize = 0x04;
const CTRL: usize = 0x08;
const INTSTATUS: usize = 0x0C;
const BAUDDIV: usize = 0x10;

const STATE_TXFULL: u32 = 1 << 0;
const STATE_RXFULL: u32 = 1 << 1;
const STATE_RXOVERRUN: u32 = 1 << 3;
const CTRL_TX_EN: u32 = 1 << 0;
const CTRL_RX_EN: u32 = 1 << 1;
const CTRL_RX_INTEN: u32 = 1 << 3;
/// `INTSTATUS.RX`: a received byte is waiting / RX interrupt is latched.
pub const INTSTATUS_RX: u32 = 1 << 1;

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

    /// Enables the UART0 receive interrupt while keeping transmit and receive
    /// enabled. Callers must also unmask `Interrupt::UART0RX` in the NVIC and
    /// provide the `UART0RX` handler.
    pub fn enable_rx_interrupt(&self) {
        // SAFETY: read-modify-write of the documented UART0 CTRL register on
        // MPS2 AN386; other bits (transmit/receive enables) are preserved.
        unsafe {
            let ctrl = read_volatile((UART0_BASE + CTRL) as *const u32);
            write_volatile(
                (UART0_BASE + CTRL) as *mut u32,
                ctrl | CTRL_TX_EN | CTRL_RX_EN | CTRL_RX_INTEN,
            );
        }
    }

    /// Returns whether a received byte is waiting in the UART0 receive buffer.
    pub fn rx_ready(&self) -> bool {
        self.state() & STATE_RXFULL != 0
    }

    /// Reads the UART0 interrupt status register.
    pub fn interrupt_status(&self) -> u32 {
        // SAFETY: read-only access to the UART0 interrupt status register.
        unsafe { read_volatile((UART0_BASE + INTSTATUS) as *const u32) }
    }

    /// Clears interrupt status bits by writing them back (write-one-to-clear).
    pub fn clear_interrupt(&self, mask: u32) {
        // SAFETY: INTSTATUS is the documented write-one-to-clear interrupt
        // status register; writing the selected bits clears only those bits.
        unsafe {
            write_volatile((UART0_BASE + INTSTATUS) as *mut u32, mask);
        }
    }

    /// Reads and returns the received byte from `DATA`.
    ///
    /// Reading `DATA` clears `STATE.RXFULL` and releases QEMU's receive
    /// backpressure so the next serial byte can arrive.
    pub fn read_byte(&self) -> u8 {
        // SAFETY: read-only access to the UART0 DATA register; the low eight
        // bits hold the received byte on the CMSDK APB UART.
        unsafe { read_volatile((UART0_BASE + DATA) as *const u32) as u8 }
    }

    /// Reads and clears the UART receive overrun flag.
    ///
    /// Returns `true` if a byte was lost because the receive buffer was still
    /// full when the next byte arrived. `STATE` bits 2 and 3 are
    /// write-one-to-clear on both QEMU and CMSDK hardware.
    pub fn take_rx_overrun(&self) -> bool {
        // SAFETY: read-modify-write of the documented UART0 STATE register;
        // only the RXOVERRUN W1C bit is written back.
        unsafe {
            let state = read_volatile((UART0_BASE + STATE) as *const u32);
            if state & STATE_RXOVERRUN == 0 {
                return false;
            }
            write_volatile((UART0_BASE + STATE) as *mut u32, STATE_RXOVERRUN);
            true
        }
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

/// Runs `f` with UART0 while kernel-aware interrupts are masked via `BASEPRI`.
///
/// This is the shared console lock for preemptive tasks: masking kernel-aware
/// interrupts (including SysTick) and `PendSV` keeps a task from being
/// preempted in the middle of a formatted report, so output from different
/// tasks cannot interleave. Urgent interrupts remain enabled and must not use
/// the console. It is intended for short console writes only.
pub fn with_console<R>(f: impl FnOnce(&mut Uart0) -> R) -> R {
    cortex_m_arch::interrupt::critical_section(|| {
        let mut console = Uart0::new();
        f(&mut console)
    })
}
