//! Hardware-independent blocking mutex state for preemptive tasks.
//!
//! [`MutexState`] stores the owner and a fixed-size waiter bitmask. It has no
//! `unsafe` and no hardware dependency; [`crate::preempt::PreemptScheduler`]
//! combines it with task priorities to implement blocking lock, owner-only
//! unlock, highest-priority handoff, and priority inheritance.
//!
//! A mutex is non-recursive: locking a mutex already owned by the caller
//! returns [`MutexError::RecursiveLock`]. A task may hold several distinct
//! mutexes in a nested order up to [`MAX_NESTED_MUTEXES`]; exceeding that depth
//! returns [`MutexError::NestedLock`]. Lock and unlock from a kernel-aware
//! interrupt return [`MutexError::InterruptContext`], and from an urgent
//! interrupt return [`MutexError::UrgentContext`], without changing state.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::task::TaskId;

/// Sentinel stored in the owner field when the mutex is unlocked.
const NO_OWNER: u32 = u32::MAX;

/// Maximum number of task IDs representable in the waiter bitmask.
pub const MAX_MUTEX_WAITERS: usize = 32;

/// Maximum number of distinct mutexes one task may hold at once.
pub const MAX_NESTED_MUTEXES: usize = 4;

/// Execution context in which a mutex operation is attempted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionContext {
    /// Thread-mode task context.
    Thread,
    /// Kernel-aware interrupt/exception handler context. The kernel masks
    /// these interrupts during its critical sections.
    Interrupt,
    /// Urgent interrupt context. Urgent interrupts are never masked by the
    /// kernel and must not call kernel functions at all.
    Urgent,
}

/// Error returned by a mutex operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MutexError {
    /// The calling task does not own the mutex.
    NotOwner,
    /// The calling task already owns this mutex.
    RecursiveLock,
    /// The calling task already holds [`MAX_NESTED_MUTEXES`] other mutexes.
    NestedLock,
    /// Mutex operations are not allowed from kernel-aware interrupt context.
    InterruptContext,
    /// Mutex operations are not allowed from urgent interrupt context.
    UrgentContext,
    /// The scheduler has no running task, or the task ID is out of range.
    InvalidTask,
    /// The mutex was not acquired within the requested timeout.
    Timeout,
}

/// Result of a lock attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockOutcome {
    /// The calling task now owns the mutex and may continue.
    Acquired,
    /// The mutex was held; the calling task is now `Waiting` and must be
    /// switched out until unlock hands ownership to it.
    Blocked,
}

/// Result of finishing a blocked mutex lock after the task resumes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MutexWaitOutcome {
    /// Ownership was handed to the waiting task before any timeout.
    Acquired,
    /// The timeout expired first; the task was removed from the wait list and
    /// does not own the mutex.
    TimedOut,
}

/// Result of an unlock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlockOutcome {
    /// No task was waiting; the mutex is now unlocked.
    Unlocked,
    /// Ownership was handed directly to this highest-priority waiter, which
    /// has been made `Ready`.
    HandedOff(TaskId),
}

/// Mutex owner and waiter state shared between tasks.
///
/// All fields are atomics so the type is `Sync` and can live in a static
/// without `unsafe`. On a target, callers serialize compound operations with a
/// critical section; on the host tests are single-threaded.
pub struct MutexState {
    owner: AtomicU32,
    waiters: AtomicU32,
}

impl MutexState {
    /// Creates an unlocked mutex with no waiters.
    pub const fn new() -> Self {
        Self {
            owner: AtomicU32::new(NO_OWNER),
            waiters: AtomicU32::new(0),
        }
    }

    /// Returns the current owner, or `None` when unlocked.
    pub fn owner(&self) -> Option<TaskId> {
        let owner = self.owner.load(Ordering::SeqCst);
        if owner == NO_OWNER {
            None
        } else {
            Some(TaskId::from_index(owner as usize))
        }
    }

    /// Returns whether the mutex is currently locked.
    pub fn is_locked(&self) -> bool {
        self.owner.load(Ordering::SeqCst) != NO_OWNER
    }

    /// Returns the raw bitmask of tasks waiting for the mutex.
    pub fn waiters(&self) -> u32 {
        self.waiters.load(Ordering::SeqCst)
    }

    /// Returns the number of tasks waiting for the mutex.
    pub fn waiter_count(&self) -> u32 {
        self.waiters.load(Ordering::SeqCst).count_ones()
    }

    /// Returns whether `id` is currently recorded as a waiter.
    pub fn is_waiter(&self, id: TaskId) -> bool {
        id.index() < MAX_MUTEX_WAITERS
            && self.waiters.load(Ordering::SeqCst) & (1u32 << id.index()) != 0
    }

    pub(crate) fn set_owner(&self, owner: Option<TaskId>) {
        self.owner.store(
            owner.map_or(NO_OWNER, |id| id.index() as u32),
            Ordering::SeqCst,
        );
    }

    pub(crate) fn add_waiter(&self, id: TaskId) -> bool {
        if id.index() >= MAX_MUTEX_WAITERS {
            return false;
        }
        let bit = 1u32 << id.index();
        let previous = self.waiters.fetch_or(bit, Ordering::SeqCst);
        previous & bit == 0
    }

    pub(crate) fn remove_waiter(&self, id: TaskId) -> bool {
        if id.index() >= MAX_MUTEX_WAITERS {
            return false;
        }
        let bit = 1u32 << id.index();
        let previous = self.waiters.fetch_and(!bit, Ordering::SeqCst);
        previous & bit != 0
    }

    pub(crate) fn clear_waiters(&self) {
        self.waiters.store(0, Ordering::SeqCst);
    }
}

impl Default for MutexState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_and_waiter_state_round_trip() {
        let mutex = MutexState::new();
        assert!(!mutex.is_locked());
        assert_eq!(mutex.owner(), None);
        assert_eq!(mutex.waiters(), 0);

        let first = TaskId::from_index(1);
        let second = TaskId::from_index(3);
        mutex.set_owner(Some(first));
        assert!(mutex.is_locked());
        assert_eq!(mutex.owner(), Some(first));

        assert!(mutex.add_waiter(second));
        assert!(!mutex.add_waiter(second));
        assert_eq!(mutex.waiters(), 1 << 3);
        assert_eq!(mutex.waiter_count(), 1);
        assert!(mutex.is_waiter(second));
        assert!(!mutex.is_waiter(first));

        assert!(mutex.remove_waiter(second));
        assert!(!mutex.remove_waiter(second));
        assert_eq!(mutex.waiter_count(), 0);
    }

    #[test]
    fn waiter_bitmask_rejects_out_of_range_ids() {
        let mutex = MutexState::new();
        let too_high = TaskId::from_index(MAX_MUTEX_WAITERS);
        assert!(!mutex.add_waiter(too_high));
        assert!(!mutex.remove_waiter(too_high));
        assert!(!mutex.is_waiter(too_high));
        assert_eq!(mutex.waiters(), 0);
    }
}
