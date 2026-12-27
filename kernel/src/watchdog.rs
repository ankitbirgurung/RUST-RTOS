//! Hardware-independent critical-task watchdog bookkeeping.
//!
//! A critical task registers itself with a timeout in kernel ticks and must
//! check in (kick) before that timeout expires. The architecture runtime polls
//! this state from the tick hook and hands an expired entry to the fatal
//! watchdog path, which records diagnostics and resets the system by default.
//!
//! This module contains no timers or hardware access and no `unsafe` code. It
//! stores a fixed number of entries, so no heap is required.

use crate::task::TaskId;
use crate::time::{deadline_after, has_reached, Tick, MAX_SLEEP_TICKS};

/// Maximum number of concurrently registered critical tasks.
pub const MAX_WATCHDOG_TASKS: usize = 8;

/// Error returned by watchdog registration, check-in, and removal operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchdogError {
    /// All fixed watchdog slots are occupied.
    Full,
    /// A timeout of zero ticks or a timeout above [`MAX_SLEEP_TICKS`] was given.
    InvalidTimeout,
    /// The task already has a registered watchdog entry.
    AlreadyRegistered,
    /// No watchdog entry is registered for the task.
    NotFound,
    /// The task ID does not refer to a registered preemptive task.
    InvalidTask,
    /// The operation is not allowed from a kernel-aware interrupt handler.
    InterruptContext,
    /// The operation is not allowed from an urgent interrupt handler.
    UrgentContext,
}

/// Read-only snapshot of one registered watchdog entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchdogInfo {
    /// Task whose check-ins are being watched.
    pub task_id: TaskId,
    /// Maximum allowed interval between check-ins, in kernel ticks.
    pub timeout_ticks: u32,
    /// Tick of the most recent registration or check-in.
    pub last_check_in: Tick,
    /// Tick at which the next check-in is due.
    pub deadline: Tick,
}

/// Description of a watchdog entry that has passed its deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchdogTimeout {
    /// Task that failed to check in in time.
    pub task_id: TaskId,
    /// Configured timeout in kernel ticks.
    pub timeout_ticks: u32,
    /// Tick of the last check-in (or registration).
    pub last_check_in: Tick,
    /// Deadline that was missed.
    pub deadline: Tick,
    /// Tick at which the timeout was detected.
    pub now: Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    task_id: TaskId,
    timeout_ticks: u32,
    last_check_in: Tick,
    deadline: Tick,
}

/// Fixed-capacity watchdog table.
pub struct Watchdog<const N: usize> {
    entries: [Option<Entry>; N],
}

impl<const N: usize> Watchdog<N> {
    /// Creates an empty watchdog table.
    pub const fn new() -> Self {
        Self { entries: [None; N] }
    }

    /// Registers `task_id` with an initial deadline `timeout_ticks` after
    /// `now`.
    ///
    /// A timeout of zero or above [`MAX_SLEEP_TICKS`] is rejected so every
    /// deadline stays in the wraparound-safe comparison window.
    pub fn register(
        &mut self,
        task_id: TaskId,
        timeout_ticks: u32,
        now: Tick,
    ) -> Result<(), WatchdogError> {
        if timeout_ticks == 0 || timeout_ticks > MAX_SLEEP_TICKS {
            return Err(WatchdogError::InvalidTimeout);
        }
        if self.entry_index(task_id).is_some() {
            return Err(WatchdogError::AlreadyRegistered);
        }
        let Some(slot) = self.entries.iter_mut().find(|entry| entry.is_none()) else {
            return Err(WatchdogError::Full);
        };
        *slot = Some(Entry {
            task_id,
            timeout_ticks,
            last_check_in: now,
            deadline: deadline_after(now, timeout_ticks),
        });
        Ok(())
    }

    /// Removes the watchdog entry for `task_id`.
    pub fn unregister(&mut self, task_id: TaskId) -> Result<(), WatchdogError> {
        let Some(index) = self.entry_index(task_id) else {
            return Err(WatchdogError::NotFound);
        };
        self.entries[index] = None;
        Ok(())
    }

    /// Records a check-in for `task_id` at `now`, restarting its deadline.
    pub fn check_in(&mut self, task_id: TaskId, now: Tick) -> Result<(), WatchdogError> {
        let Some(index) = self.entry_index(task_id) else {
            return Err(WatchdogError::NotFound);
        };
        if let Some(entry) = self.entries[index].as_mut() {
            entry.last_check_in = now;
            entry.deadline = deadline_after(now, entry.timeout_ticks);
        }
        Ok(())
    }

    /// Returns a snapshot of the entry for `task_id`, if registered.
    pub fn info(&self, task_id: TaskId) -> Option<WatchdogInfo> {
        let index = self.entry_index(task_id)?;
        let entry = self.entries[index]?;
        Some(WatchdogInfo {
            task_id: entry.task_id,
            timeout_ticks: entry.timeout_ticks,
            last_check_in: entry.last_check_in,
            deadline: entry.deadline,
        })
    }

    /// Returns the number of registered watchdog entries.
    pub fn count(&self) -> usize {
        self.entries.iter().filter(|entry| entry.is_some()).count()
    }

    /// Returns whether no critical task is registered.
    pub fn is_empty(&self) -> bool {
        self.entries.iter().all(Option::is_none)
    }

    /// Removes every watchdog entry.
    pub fn clear(&mut self) {
        self.entries = [None; N];
    }

    /// Returns the first registered entry whose deadline has been reached at
    /// `now`, in fixed slot order.
    ///
    /// The entry remains registered so a timeout handler that returns can
    /// observe it again; the architecture fatal path resets the system before
    /// returning to the scheduler.
    pub fn poll(&self, now: Tick) -> Option<WatchdogTimeout> {
        for entry in self.entries.iter().flatten() {
            if has_reached(now, entry.deadline) {
                return Some(WatchdogTimeout {
                    task_id: entry.task_id,
                    timeout_ticks: entry.timeout_ticks,
                    last_check_in: entry.last_check_in,
                    deadline: entry.deadline,
                    now,
                });
            }
        }
        None
    }

    fn entry_index(&self, task_id: TaskId) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.is_some_and(|entry| entry.task_id == task_id))
    }
}

impl<const N: usize> Default for Watchdog<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(index: usize) -> TaskId {
        TaskId::from_index(index)
    }

    #[test]
    fn register_and_check_in_refresh_deadline() {
        let mut watchdog = Watchdog::<4>::new();
        assert!(watchdog.is_empty());
        assert_eq!(watchdog.register(id(2), 10, 100), Ok(()));
        assert_eq!(watchdog.count(), 1);
        let info = watchdog.info(id(2)).unwrap();
        assert_eq!(info.task_id, id(2));
        assert_eq!(info.timeout_ticks, 10);
        assert_eq!(info.last_check_in, 100);
        assert_eq!(info.deadline, 110);
        assert_eq!(watchdog.poll(109), None);

        assert_eq!(watchdog.check_in(id(2), 105), Ok(()));
        let info = watchdog.info(id(2)).unwrap();
        assert_eq!(info.last_check_in, 105);
        assert_eq!(info.deadline, 115);
        assert_eq!(watchdog.poll(110), None);

        let timeout = watchdog.poll(115).unwrap();
        assert_eq!(timeout.task_id, id(2));
        assert_eq!(timeout.timeout_ticks, 10);
        assert_eq!(timeout.last_check_in, 105);
        assert_eq!(timeout.deadline, 115);
        assert_eq!(timeout.now, 115);
    }

    #[test]
    fn register_rejects_invalid_timeout_duplicates_and_capacity() {
        let mut watchdog = Watchdog::<2>::new();
        assert_eq!(
            watchdog.register(id(0), 0, 0),
            Err(WatchdogError::InvalidTimeout)
        );
        assert_eq!(
            watchdog.register(id(0), MAX_SLEEP_TICKS + 1, 0),
            Err(WatchdogError::InvalidTimeout)
        );
        assert_eq!(watchdog.register(id(0), 5, 0), Ok(()));
        assert_eq!(
            watchdog.register(id(0), 5, 1),
            Err(WatchdogError::AlreadyRegistered)
        );
        assert_eq!(watchdog.register(id(1), 5, 1), Ok(()));
        assert_eq!(watchdog.register(id(2), 5, 1), Err(WatchdogError::Full));
    }

    #[test]
    fn unregister_check_in_and_info_report_missing_entries() {
        let mut watchdog = Watchdog::<2>::new();
        assert_eq!(watchdog.unregister(id(0)), Err(WatchdogError::NotFound));
        assert_eq!(watchdog.check_in(id(0), 1), Err(WatchdogError::NotFound));
        assert_eq!(watchdog.info(id(0)), None);
        assert_eq!(watchdog.register(id(0), 3, 1), Ok(()));
        assert_eq!(watchdog.unregister(id(0)), Ok(()));
        assert!(watchdog.is_empty());
        assert_eq!(watchdog.info(id(0)), None);
    }

    #[test]
    fn poll_returns_first_expired_entry_and_handles_tick_wrap() {
        let mut watchdog = Watchdog::<3>::new();
        assert_eq!(watchdog.register(id(1), 20, 0xFFFF_FFF8), Ok(()));
        assert_eq!(watchdog.register(id(0), 10, 0xFFFF_FFF0), Ok(()));
        // id(1) deadline is 0x0C; id(0) deadline is 0xFFFF_FFFA. Neither has
        // expired just before the wrap; once both have expired, slot order
        // returns id(1) first.
        assert_eq!(watchdog.poll(0xFFFF_FFF9), None);
        let timeout = watchdog.poll(0x0000_000C).unwrap();
        assert_eq!(timeout.task_id, id(1));
        assert_eq!(timeout.deadline, 0x0C);
        assert_eq!(watchdog.poll(0x0000_0010).unwrap().task_id, id(1));
        assert_eq!(watchdog.unregister(id(1)), Ok(()));
        let timeout = watchdog.poll(0x0000_0010).unwrap();
        assert_eq!(timeout.task_id, id(0));
    }

    #[test]
    fn clear_removes_all_entries() {
        let mut watchdog = Watchdog::<4>::new();
        assert_eq!(watchdog.register(id(0), 5, 0), Ok(()));
        assert_eq!(watchdog.register(id(3), 5, 0), Ok(()));
        watchdog.clear();
        assert!(watchdog.is_empty());
        assert_eq!(watchdog.count(), 0);
        assert_eq!(watchdog.poll(100), None);
    }
}
