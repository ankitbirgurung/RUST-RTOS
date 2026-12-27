//! Hardware-independent software timer control blocks.
//!
//! A [`SoftwareTimer`] is a small handle that owns one slot in the preemptive
//! scheduler's fixed timer table. It has no heap and no `unsafe`; all mutable
//! timing state lives in [`crate::preempt::PreemptScheduler`]. Starting a timer
//! records a callback, a one-shot or periodic mode, and a tick deadline.
//! `PreemptScheduler::process_timers` fires expired callbacks from the switch
//! path (and host tests may call it directly).
//!
//! Timer callbacks execute while the kernel runtime is locked. They must be
//! short and must not call blocking kernel APIs; touching atomics or other
//! urgent-safe state is the intended use.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::time::Tick;

/// Maximum number of distinct software timer handles tracked by one scheduler.
pub const MAX_SOFTWARE_TIMERS: usize = 8;

/// Sentinel stored in a [`SoftwareTimer`] before its first successful start.
pub const NO_TIMER_SLOT: u32 = u32::MAX;

/// Callback invoked when a software timer expires.
///
/// The callback receives the timer's stable slot ID (`u32`) and uses the C
/// calling convention so the same callback type is usable from Rust and the C
/// ABI. It runs inside the kernel runtime critical section from the scheduling
/// path, so it must be short and must not call kernel APIs (which would
/// re-enter the runtime). Updating atomics or other urgent-safe state is the
/// intended use.
pub type TimerCallback = extern "C" fn(u32);

/// Internal scheduler slot for one software timer handle.
#[derive(Clone, Copy)]
pub(crate) struct TimerSlot {
    pub(crate) bound: bool,
    pub(crate) active: bool,
    pub(crate) mode: TimerMode,
    pub(crate) period: Tick,
    pub(crate) deadline: Tick,
    pub(crate) callback: Option<TimerCallback>,
}

impl TimerSlot {
    pub(crate) const fn empty() -> Self {
        Self {
            bound: false,
            active: false,
            mode: TimerMode::OneShot,
            period: 0,
            deadline: 0,
            callback: None,
        }
    }
}

/// Whether a software timer fires once or repeats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerMode {
    /// Fire once and become inactive.
    OneShot,
    /// Reload the period and stay active after each expiry.
    Periodic,
}

/// Error returned by a software timer operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerError {
    /// A zero-tick period or deadline is not allowed.
    InvalidTicks,
    /// All scheduler timer slots are occupied by other handles.
    Full,
    /// The handle has not been started or the slot is invalid.
    InvalidTimer,
    /// Timer operations are not allowed from kernel-aware interrupt context.
    InterruptContext,
    /// Timer operations are not allowed from urgent interrupt context.
    UrgentContext,
}

/// Stable identifier of a timer slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TimerId(usize);

impl TimerId {
    /// Constructs an identifier for a slot index.
    pub const fn from_index(index: usize) -> Self {
        Self(index)
    }

    /// Returns the timer slot index.
    pub const fn index(self) -> usize {
        self.0
    }
}

/// Read-only snapshot of a started software timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerInfo {
    /// Stable timer slot identifier.
    pub id: TimerId,
    /// Whether the timer is currently armed.
    pub active: bool,
    /// One-shot or periodic behavior.
    pub mode: TimerMode,
    /// Clamped period in kernel ticks.
    pub period: Tick,
    /// Next expiry deadline in kernel ticks.
    pub deadline: Tick,
}

/// Handle to one scheduler timer slot.
///
/// The handle is `Sync` and can live in a `static` without `unsafe`. Its slot
/// is assigned on the first successful start and reused for later start/stop/
/// restart calls on the same handle.
pub struct SoftwareTimer {
    slot: AtomicU32,
}

impl SoftwareTimer {
    /// Creates an unbound timer handle.
    pub const fn new() -> Self {
        Self {
            slot: AtomicU32::new(NO_TIMER_SLOT),
        }
    }

    /// Returns the assigned slot index, or `None` before the first start.
    pub fn slot(&self) -> Option<usize> {
        let slot = self.slot.load(Ordering::SeqCst);
        if slot == NO_TIMER_SLOT {
            None
        } else {
            Some(slot as usize)
        }
    }

    pub(crate) fn raw_slot(&self) -> u32 {
        self.slot.load(Ordering::SeqCst)
    }

    pub(crate) fn bind_slot(&self, slot: usize) {
        self.slot.store(slot as u32, Ordering::SeqCst);
    }
}

impl Default for SoftwareTimer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_handle_starts_unbound_and_can_bind_once() {
        let timer = SoftwareTimer::new();
        assert_eq!(timer.slot(), None);
        assert_eq!(timer.raw_slot(), NO_TIMER_SLOT);
        timer.bind_slot(3);
        assert_eq!(timer.slot(), Some(3));
        assert_eq!(timer.raw_slot(), 3);
    }

    #[test]
    fn timer_ids_round_trip() {
        let id = TimerId::from_index(5);
        assert_eq!(id.index(), 5);
        assert!(TimerId::from_index(1) < id);
    }
}
