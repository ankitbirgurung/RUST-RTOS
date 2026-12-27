//! Interrupt-safe wake-up signaling and task notification semantics.
//!
//! There are two layers:
//!
//! 1. [`IrqSignal`] is a lock-free mailbox for interrupt handlers. An ISR only
//!    sets an atomic bit for a task ID and a wake flag; it never touches the
//!    scheduler or task code. The executor drains the mailbox in thread
//!    context at the start of a scheduling pass.
//! 2. The scheduler keeps a one-bit pending notification per task. A
//!    notification wakes a `Waiting` or `Sleeping` task. A pending
//!    notification is preserved across `Sleep`: it does not veto the sleep,
//!    and the task can still observe it with
//!    [`TaskContext::has_notification`](crate::task::TaskContext::has_notification)
//!    or consume it with
//!    [`TaskContext::take_notification`](crate::task::TaskContext::take_notification)
//!    after waking. Returning
//!    [`TaskAction::WaitNotification`](crate::task::TaskAction::WaitNotification)
//!    while a notification is pending consumes it immediately instead of
//!    blocking.
//!
//! Notifications are binary and coalesce. An ISR notification for a task that
//! is not registered when the executor drains it is discarded.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::task::TaskId;

/// Interrupt-safe per-task notification mailbox with a fixed capacity `N`.
///
/// `N` must match the executor's task capacity. Multiple notifications for the
/// same task before the executor drains them coalesce into one bit. All
/// operations use sequentially consistent atomics so the mailbox is safe to
/// call from an interrupt handler on a single-core Cortex-M.
pub struct IrqSignal<const N: usize> {
    pending: [AtomicBool; N],
    wake: AtomicBool,
}

impl<const N: usize> IrqSignal<N> {
    /// Creates an empty signal mailbox.
    pub const fn new() -> Self {
        Self {
            pending: [const { AtomicBool::new(false) }; N],
            wake: AtomicBool::new(false),
        }
    }

    /// Signals a notification for `id` from any context, including an ISR.
    ///
    /// Returns `false` without changing state if `id` is outside this
    /// mailbox's capacity. A successful call only records the request; the
    /// task runs later when the executor drains the mailbox.
    pub fn notify(&self, id: TaskId) -> bool {
        let Some(flag) = self.pending.get(id.index()) else {
            return false;
        };
        flag.store(true, Ordering::SeqCst);
        self.wake.store(true, Ordering::SeqCst);
        true
    }

    /// Takes and clears the pending signal for `id` (executor only).
    pub(crate) fn take(&self, id: TaskId) -> bool {
        self.pending
            .get(id.index())
            .is_some_and(|flag| flag.swap(false, Ordering::SeqCst))
    }

    /// Clears the wake flag before the executor rechecks for work.
    pub(crate) fn clear_wake(&self) {
        self.wake.store(false, Ordering::SeqCst);
    }

    /// Returns whether a wake-up signal was recorded.
    pub(crate) fn has_wake(&self) -> bool {
        self.wake.load(Ordering::SeqCst)
    }
}

impl<const N: usize> Default for IrqSignal<N> {
    fn default() -> Self {
        Self::new()
    }
}
