//! SysTick-based 1 ms kernel tick for QEMU MPS2 AN386.
//!
//! Clock derivation (QEMU `hw/arm/mps2.c` and the Cortex-M4 SysTick
//! architecture):
//!
//! - QEMU models the AN386 system clock at [`crate::SYSCLK_HZ`] = 25 MHz and
//!   connects it to the CPU clock input.
//! - SysTick is configured with `CLKSOURCE = 1` (processor clock).
//! - The kernel tick rate is [`kernel::time::TICK_HZ`] (1000 Hz, 1 ms/tick).
//! - `RELOAD = SYSCLK_HZ / TICK_HZ - 1 = 25_000_000 / 1000 - 1 = 24_999`.
//!
//! QEMU time is virtual. With `-icount` the tick rate is deterministic
//! relative to executed instructions; it is not a measurement of wall-clock
//! accuracy. The SysTick exception handler lives in the firmware and must
//! call [`on_systick`] once per interrupt.

use core::ptr::read_volatile;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m::peripheral::syst::SystClkSource;
use cortex_m::peripheral::SYST;
use kernel::time::{Clock, Tick, TICK_HZ};

use crate::SYSCLK_HZ;

/// SysTick reload value for a 1 kHz tick from the 25 MHz processor clock.
pub const SYSTICK_RELOAD: u32 = SYSCLK_HZ / TICK_HZ - 1;

// The reload must fit SysTick's 24-bit counter and divide evenly.
const _: () = assert!(SYSTICK_RELOAD <= 0x00FF_FFFF);
const _: () = assert!(SYSCLK_HZ.is_multiple_of(TICK_HZ));

const SYST_CSR: usize = 0xE000_E010;
const SYST_RVR: usize = 0xE000_E014;
const SYST_CVR: usize = 0xE000_E018;

/// `SYST_CSR.ENABLE`: counter enabled.
pub const SYST_CSR_ENABLE: u32 = 1 << 0;
/// `SYST_CSR.TICKINT`: count to zero raises the SysTick exception.
pub const SYST_CSR_TICKINT: u32 = 1 << 1;
/// `SYST_CSR.CLKSOURCE`: processor clock selected.
pub const SYST_CSR_CLKSOURCE: u32 = 1 << 2;

static TICKS: AtomicU32 = AtomicU32::new(0);

/// Monotonic 1 ms tick clock backed by the SysTick interrupt counter.
#[derive(Clone, Copy, Debug, Default)]
pub struct SysTickClock;

impl SysTickClock {
    /// Creates a clock handle reading the SysTick tick counter.
    pub const fn new() -> Self {
        Self
    }
}

impl Clock for SysTickClock {
    fn now(&self) -> Tick {
        TICKS.load(Ordering::Relaxed)
    }
}

/// Configures SysTick to raise a 1 kHz interrupt from the processor clock.
///
/// `syst` is the core SysTick peripheral returned by `cortex_m_arch::boot::init`.
/// This must be called once before [`on_systick`] is expected to run. The
/// counter and interrupt are stopped, the platform tick counter and the
/// preemptive scheduler's kernel tick baseline are both reset to zero, then the
/// counter is cleared and interrupts are enabled before the counter starts.
/// Restarting the timer therefore cannot leave a stale kernel tick from boot
/// self-tests in any image that calls this function.
pub fn init(syst: &mut SYST) {
    syst.disable_counter();
    syst.disable_interrupt();
    TICKS.store(0, Ordering::Relaxed);
    let _ = cortex_m_arch::preempt::reset_tick();

    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(SYSTICK_RELOAD);
    syst.clear_current();
    syst.enable_interrupt();
    syst.enable_counter();
}

/// Increments the tick counter and returns the new tick value.
///
/// Must be called exactly once from the SysTick exception handler.
pub fn on_systick() -> Tick {
    TICKS.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

/// Returns the current tick count without constructing a [`SysTickClock`].
pub fn now() -> Tick {
    TICKS.load(Ordering::Relaxed)
}

/// Reads `SYST_CSR` directly for self-tests.
pub fn csr() -> u32 {
    // SAFETY: SYST_CSR is a fixed core peripheral register; read-only access.
    unsafe { read_volatile(SYST_CSR as *const u32) }
}

/// Reads `SYST_RVR` directly for self-tests.
pub fn reload_value() -> u32 {
    // SAFETY: SYST_RVR is a fixed core peripheral register; read-only access.
    unsafe { read_volatile(SYST_RVR as *const u32) }
}

/// Reads `SYST_CVR` directly for self-tests.
pub fn current_value() -> u32 {
    // SAFETY: SYST_CVR is a fixed core peripheral register; read-only access.
    unsafe { read_volatile(SYST_CVR as *const u32) }
}
