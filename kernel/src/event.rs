//! Hardware-independent event signal state for preemptive tasks.
//!
//! [`EventState`] is a 32-bit event flag group with a waiter bitmask. It has
//! no `unsafe` and no hardware dependency; [`crate::preempt::PreemptScheduler`]
//! combines it with task priorities and wait modes to block tasks until the
//! requested flags are set and to wake every waiter whose condition is met.
//!
//! Event bits are latched: setting bits ORs them in, waiting never clears
//! them, and only an explicit [`EventState::clear_bits`] (through the
//! scheduler's event-clear operation) removes them. This makes event signals
//! safe to set from a kernel-aware interrupt handler before a task waits.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::task::TaskId;

/// Maximum number of task IDs representable in an event waiter bitmask.
pub const MAX_EVENT_WAITERS: usize = 32;

/// Condition a waiter requires from an event flag group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventWaitMode {
    /// Satisfied when at least one requested bit is set.
    Any,
    /// Satisfied when every requested bit is set.
    All,
}

impl EventWaitMode {
    /// Returns whether `bits` satisfies `mask` under this mode.
    pub const fn satisfied(self, bits: u32, mask: u32) -> bool {
        match self {
            Self::Any => bits & mask != 0,
            Self::All => bits & mask == mask,
        }
    }
}

/// Error returned by an event operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventError {
    /// A wait or clear/set was requested with a zero bit mask.
    InvalidMask,
    /// The requested condition was not met within the timeout.
    Timeout,
    /// Blocking event waits are not allowed from kernel-aware interrupt
    /// context.
    InterruptContext,
    /// Event operations are not allowed from urgent interrupt context.
    UrgentContext,
    /// The scheduler has no running task, or the task ID is out of range.
    InvalidTask,
}

/// Result of a blocking event wait attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventWaitOutcome {
    /// The requested condition is already satisfied. The current event bits
    /// are returned.
    Satisfied {
        /// Current value of the event flag group.
        bits: u32,
    },
    /// The condition was not met; the caller is now `Waiting` on the event's
    /// wait list and must switch out until set or timeout.
    Blocked,
}

/// Event flag bits and waiter state shared between tasks.
///
/// All fields are atomics so the type is `Sync` and can live in a static
/// without `unsafe`. Compound operations are serialized by the caller (the
/// preemptive runtime masks kernel-aware interrupts with `BASEPRI`); host
/// tests are single-threaded.
pub struct EventState {
    bits: AtomicU32,
    waiters: AtomicU32,
}

impl EventState {
    /// Creates an event group with no bits set and no waiters.
    pub const fn new() -> Self {
        Self {
            bits: AtomicU32::new(0),
            waiters: AtomicU32::new(0),
        }
    }

    /// Returns the current event bits.
    pub fn bits(&self) -> u32 {
        self.bits.load(Ordering::SeqCst)
    }

    /// Returns the raw bitmask of tasks waiting for this event.
    pub fn waiters(&self) -> u32 {
        self.waiters.load(Ordering::SeqCst)
    }

    /// Returns the number of tasks waiting for this event.
    pub fn waiter_count(&self) -> u32 {
        self.waiters.load(Ordering::SeqCst).count_ones()
    }

    /// Returns whether `id` is currently recorded as a waiter.
    pub fn is_waiter(&self, id: TaskId) -> bool {
        id.index() < MAX_EVENT_WAITERS
            && self.waiters.load(Ordering::SeqCst) & (1u32 << id.index()) != 0
    }

    pub(crate) fn set_bits(&self, mask: u32) -> u32 {
        self.bits.fetch_or(mask, Ordering::SeqCst) | mask
    }

    pub(crate) fn clear_bits(&self, mask: u32) -> u32 {
        self.bits.fetch_and(!mask, Ordering::SeqCst) & !mask
    }

    pub(crate) fn add_waiter(&self, id: TaskId) -> bool {
        if id.index() >= MAX_EVENT_WAITERS {
            return false;
        }
        let bit = 1u32 << id.index();
        let previous = self.waiters.fetch_or(bit, Ordering::SeqCst);
        previous & bit == 0
    }

    pub(crate) fn remove_waiter(&self, id: TaskId) -> bool {
        if id.index() >= MAX_EVENT_WAITERS {
            return false;
        }
        let bit = 1u32 << id.index();
        let previous = self.waiters.fetch_and(!bit, Ordering::SeqCst);
        previous & bit != 0
    }
}

impl Default for EventState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_bits_are_latched_and_cleared_explicitly() {
        let event = EventState::new();
        assert_eq!(event.bits(), 0);
        assert_eq!(event.set_bits(0b0101), 0b0101);
        assert_eq!(event.set_bits(0b1000), 0b1101);
        assert_eq!(event.bits(), 0b1101);
        assert_eq!(event.clear_bits(0b0100), 0b1001);
        assert_eq!(event.bits(), 0b1001);
        assert_eq!(event.clear_bits(0b0001), 0b1000);
    }

    #[test]
    fn event_wait_modes_check_any_and_all() {
        assert!(EventWaitMode::Any.satisfied(0b0010, 0b0011));
        assert!(!EventWaitMode::Any.satisfied(0b0100, 0b0011));
        assert!(!EventWaitMode::All.satisfied(0b0010, 0b0011));
        assert!(EventWaitMode::All.satisfied(0b0011, 0b0011));
        assert!(EventWaitMode::All.satisfied(0b1111, 0b0011));
    }

    #[test]
    fn event_waiter_bitmask_round_trips_and_rejects_out_of_range_ids() {
        let event = EventState::new();
        let first = TaskId::from_index(2);
        let second = TaskId::from_index(5);
        let too_high = TaskId::from_index(MAX_EVENT_WAITERS);

        assert!(event.add_waiter(first));
        assert!(!event.add_waiter(first));
        assert!(event.add_waiter(second));
        assert_eq!(event.waiters(), (1 << 2) | (1 << 5));
        assert_eq!(event.waiter_count(), 2);
        assert!(event.is_waiter(first));
        assert!(event.is_waiter(second));

        assert!(event.remove_waiter(first));
        assert!(!event.remove_waiter(first));
        assert!(!event.is_waiter(first));
        assert!(event.is_waiter(second));

        assert!(!event.add_waiter(too_high));
        assert!(!event.remove_waiter(too_high));
        assert!(!event.is_waiter(too_high));
        assert!(event.remove_waiter(second));
        assert_eq!(event.waiters(), 0);
    }
}
