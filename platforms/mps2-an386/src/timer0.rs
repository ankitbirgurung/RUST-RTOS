//! CMSDK APB Timer0 driver used by the MPS2 interrupt self-test.
//!
//! QEMU maps Timer0 at `0x4000_0000` and wires it to external interrupt 8
//! (`hw/arm/mps2.c`: `irqno = 8 + i` for `timer[i]`; the timer is clocked by
//! the 25 MHz system clock). Register layout (QEMU
//! `hw/timer/cmsdk-apb-timer.c`):
//!
//! | Offset | Register | Meaning |
//! | --- | --- | --- |
//! | 0x00 | CTRL | EN (bit 0), IRQEN (bit 3) |
//! | 0x04 | VALUE | current counter value |
//! | 0x08 | RELOAD | reload value; writing it also loads VALUE |
//! | 0x0C | INTSTATUS | IRQ (bit 0) |
//! | 0x10 | INTCLEAR | write 1 to clear the interrupt on CMSDK hardware |
//!
//! QEMU's model treats a write of 1 to `INTSTATUS` as write-one-to-clear and
//! does not implement the separate `INTCLEAR` offset. [`clear_interrupt`]
//! writes to both so the same driver clears the interrupt on QEMU and on
//! CMSDK hardware.
//!
//! The timer is configured in periodic mode with `RELOAD = ticks`. QEMU
//! raises the interrupt when the counter transitions from 1 to 0, so the
//! first interrupt arrives after `ticks` timer-clock cycles.

use core::ptr::{read_volatile, write_volatile};

const TIMER0_BASE: usize = 0x4000_0000;
const CTRL: usize = 0x00;
const VALUE: usize = 0x04;
const RELOAD: usize = 0x08;
const INTSTATUS: usize = 0x0C;
const INTCLEAR: usize = 0x10;

const CTRL_EN: u32 = 1 << 0;
const CTRL_IRQEN: u32 = 1 << 3;
const IRQ_BIT: u32 = 1 << 0;

/// Stops the timer and clears any latched interrupt.
pub fn stop_and_clear() {
    // SAFETY: Timer0 is a fixed memory-mapped peripheral on MPS2 AN386 and
    // these are its documented control and interrupt-clear registers.
    unsafe {
        write_volatile((TIMER0_BASE + CTRL) as *mut u32, 0);
        write_volatile((TIMER0_BASE + INTSTATUS) as *mut u32, IRQ_BIT);
        write_volatile((TIMER0_BASE + INTCLEAR) as *mut u32, IRQ_BIT);
    }
}

/// Starts Timer0 in periodic mode with interrupt enabled.
///
/// `reload` is the number of 25 MHz timer-clock cycles between interrupts and
/// must be nonzero. At 25 MHz, `reload = 25_000` gives a 1 ms period and
/// `reload = 2_500` gives 0.1 ms.
pub fn init_periodic(reload: u32) {
    debug_assert!(reload > 0);
    stop_and_clear();
    // SAFETY: same fixed Timer0 register block; RELOAD is written before the
    // timer is enabled so the first period uses the requested value.
    unsafe {
        write_volatile((TIMER0_BASE + RELOAD) as *mut u32, reload);
        write_volatile((TIMER0_BASE + CTRL) as *mut u32, CTRL_EN | CTRL_IRQEN);
    }
}

/// Clears the latched interrupt using both the QEMU (W1C INTSTATUS) and CMSDK
/// hardware (INTCLEAR) conventions.
pub fn clear_interrupt() {
    // SAFETY: fixed Timer0 interrupt-clear registers; writing 1 clears the
    // single IRQ bit and has no effect on other bits.
    unsafe {
        write_volatile((TIMER0_BASE + INTSTATUS) as *mut u32, IRQ_BIT);
        write_volatile((TIMER0_BASE + INTCLEAR) as *mut u32, IRQ_BIT);
    }
}

/// Returns whether the timer interrupt is currently latched.
pub fn int_status() -> bool {
    // SAFETY: read-only access to the Timer0 interrupt status register.
    unsafe { read_volatile((TIMER0_BASE + INTSTATUS) as *const u32) & IRQ_BIT != 0 }
}

/// Reads the current timer counter value.
pub fn value() -> u32 {
    // SAFETY: read-only access to the Timer0 value register.
    unsafe { read_volatile((TIMER0_BASE + VALUE) as *const u32) }
}
