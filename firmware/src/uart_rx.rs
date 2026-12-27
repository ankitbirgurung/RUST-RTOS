//! Interrupt-driven UART0 receive driver for the QEMU MPS2 AN386 shell.
//!
//! The `UART0RX` handler drains received bytes into a fixed-capacity preemptive
//! queue with `Queue::send_from_isr`, so the shell task can block on
//! `receive_byte` instead of polling. Bytes that arrive while the queue is full
//! are counted as dropped; bytes lost in the UART receive buffer are counted
//! from `STATE.RXOVERRUN`. Both counters are read-only diagnostics.

use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m_arch::preempt::{self, Queue};
use mps2_an386::uart::{Uart0, INTSTATUS_RX};

/// Capacity of the receive byte queue.
///
/// The queue holds one `u32` per byte, so 64 entries use 256 bytes of static
/// storage. The shell task has the highest priority and is woken by the ISR on
/// every byte, which keeps this queue from filling during normal typing.
pub const RX_QUEUE_CAPACITY: usize = 64;

static RX_QUEUE: Queue<RX_QUEUE_CAPACITY> = Queue::new();
static DROPPED_BYTES: AtomicU32 = AtomicU32::new(0);
static OVERRUN_BYTES: AtomicU32 = AtomicU32::new(0);

/// Enables the UART0 receive interrupt and drains any byte that arrived while
/// the interrupt was disabled.
///
/// The caller must unmask `Interrupt::UART0RX` in the NVIC and provide the
/// `UART0RX` handler. This is separate from the shared boot path so existing
/// images never enable a receive interrupt they do not handle.
pub fn init() {
    let uart = Uart0::new();
    uart.enable_rx_interrupt();
    // A byte can already be sitting in RXFULL from before RX_INTEN was set.
    // QEMU does not latch INTSTATUS.RX retroactively, so drain it once now.
    handle_interrupt();
}

/// Drains the UART0 receive path and queues every available byte.
///
/// Intended to be called from the `UART0RX` interrupt handler (and once from
/// [`init`] before the NVIC line is unmasked). Each byte is passed to
/// `send_from_isr`; a full queue increments the dropped-byte counter. The
/// latched `INTSTATUS.RX` bit is cleared with a write-one-to-clear because
/// QEMU leaves it set after `DATA` is read. UART receive overruns are read and
/// cleared from `STATE`.
pub fn handle_interrupt() {
    let uart = Uart0::new();
    loop {
        if uart.rx_ready() {
            let byte = uart.read_byte();
            if RX_QUEUE.send_from_isr(u32::from(byte)).is_err() {
                DROPPED_BYTES.fetch_add(1, Ordering::Relaxed);
            }
            continue;
        }

        if uart.interrupt_status() & INTSTATUS_RX != 0 {
            uart.clear_interrupt(INTSTATUS_RX);
            // A byte may have arrived between the readiness check and the
            // clear; re-check before returning so it is not left unserviced.
            if uart.rx_ready() {
                continue;
            }
        }
        break;
    }

    if uart.take_rx_overrun() {
        OVERRUN_BYTES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Blocks the calling task until one received byte is available.
///
/// Must be called from task context. Bytes are returned in arrival order.
pub fn receive_byte() -> Result<u8, preempt::QueueError> {
    RX_QUEUE.receive().map(|value| (value & 0xFF) as u8)
}

/// Returns the number of received bytes dropped because the RX queue was full.
pub fn dropped_bytes() -> u32 {
    DROPPED_BYTES.load(Ordering::Relaxed)
}

/// Returns the number of UART receive overruns observed and cleared.
pub fn overrun_bytes() -> u32 {
    OVERRUN_BYTES.load(Ordering::Relaxed)
}

/// Returns the number of received bytes currently waiting in the RX queue.
pub fn queued_bytes() -> u32 {
    RX_QUEUE.len()
}
