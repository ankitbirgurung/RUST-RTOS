//! Fixed-size message queue state for preemptive tasks.
//!
//! [`MessageQueue`] is a ring buffer of `u32` messages with a compile-time
//! capacity. It uses no heap and no `unsafe`; all fields are atomics so the
//! queue can live in a `static`. Compound ring-buffer updates must be
//! serialized by the caller (the Cortex-M runtime masks kernel-aware
//! interrupts with `BASEPRI`); host tests are single-threaded.
//!
//! Blocking send/receive and waiter selection are implemented by
//! [`crate::preempt::PreemptScheduler`], which combines the queue's waiter
//! bitmasks with task priorities. A non-blocking send is available for
//! interrupt context.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::task::TaskId;

/// Maximum number of task IDs representable in a queue waiter bitmask.
pub const MAX_QUEUE_WAITERS: usize = 32;

/// Error returned by a queue operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueError {
    /// The queue is full and the send was non-blocking.
    Full,
    /// The queue is empty and the receive was non-blocking.
    Empty,
    /// A blocking queue operation is not allowed from kernel-aware interrupt
    /// context.
    InterruptContext,
    /// Queue operations, including `send_from_isr`/`try_send`, are not allowed
    /// from urgent interrupt context.
    UrgentContext,
    /// The scheduler has no running task, or the task ID is out of range.
    InvalidTask,
    /// The queue operation did not complete within the requested timeout.
    Timeout,
}

/// Result of a blocking or non-blocking send attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    /// The message was queued. `woke_receiver` is true when a blocked
    /// receiver was made `Ready` and should be scheduled.
    Sent {
        /// Whether a blocked receiver was woken.
        woke_receiver: bool,
    },
    /// The queue was full; the caller is now `Waiting` on the send wait list.
    Blocked,
}

/// Result of a blocking receive attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiveOutcome {
    /// A message was dequeued. `woke_sender` is true when a blocked sender was
    /// made `Ready` and should be scheduled.
    Received {
        /// The dequeued message.
        value: u32,
        /// Whether a blocked sender was woken.
        woke_sender: bool,
    },
    /// The queue was empty; the caller is now `Waiting` on the receive wait
    /// list.
    Blocked,
}

/// Fixed-capacity FIFO queue of `u32` messages.
///
/// `CAP` is the maximum number of queued messages and must be greater than
/// zero. Creating a zero-capacity queue panics at compile time or runtime.
pub struct MessageQueue<const CAP: usize> {
    messages: [AtomicU32; CAP],
    head: AtomicU32,
    tail: AtomicU32,
    len: AtomicU32,
    send_waiters: AtomicU32,
    recv_waiters: AtomicU32,
}

impl<const CAP: usize> MessageQueue<CAP> {
    /// Creates an empty queue.
    pub const fn new() -> Self {
        assert!(CAP > 0, "queue capacity must be greater than zero");
        Self {
            messages: [const { AtomicU32::new(0) }; CAP],
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            len: AtomicU32::new(0),
            send_waiters: AtomicU32::new(0),
            recv_waiters: AtomicU32::new(0),
        }
    }

    /// Returns the maximum number of messages the queue can hold.
    pub const fn capacity(&self) -> usize {
        CAP
    }

    /// Returns the number of messages currently queued.
    pub fn len(&self) -> u32 {
        self.len.load(Ordering::SeqCst)
    }

    /// Returns whether the queue has no messages.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns whether the queue has reached its capacity.
    pub fn is_full(&self) -> bool {
        self.len() as usize >= CAP
    }

    /// Returns the bitmask of tasks blocked sending to this queue.
    pub fn send_waiters(&self) -> u32 {
        self.send_waiters.load(Ordering::SeqCst)
    }

    /// Returns the bitmask of tasks blocked receiving from this queue.
    pub fn receive_waiters(&self) -> u32 {
        self.recv_waiters.load(Ordering::SeqCst)
    }

    /// Returns whether `id` is recorded as a blocked sender.
    pub fn is_send_waiter(&self, id: TaskId) -> bool {
        id.index() < MAX_QUEUE_WAITERS
            && self.send_waiters.load(Ordering::SeqCst) & (1u32 << id.index()) != 0
    }

    /// Returns whether `id` is recorded as a blocked receiver.
    pub fn is_receive_waiter(&self, id: TaskId) -> bool {
        id.index() < MAX_QUEUE_WAITERS
            && self.recv_waiters.load(Ordering::SeqCst) & (1u32 << id.index()) != 0
    }

    pub(crate) fn try_push(&self, value: u32) -> bool {
        let len = self.len.load(Ordering::SeqCst);
        if len as usize >= CAP {
            return false;
        }
        let tail = (self.tail.load(Ordering::SeqCst) as usize) % CAP;
        self.messages[tail].store(value, Ordering::SeqCst);
        self.tail.store(((tail + 1) % CAP) as u32, Ordering::SeqCst);
        self.len.store(len + 1, Ordering::SeqCst);
        true
    }

    pub(crate) fn try_pop(&self) -> Option<u32> {
        let len = self.len.load(Ordering::SeqCst);
        if len == 0 {
            return None;
        }
        let head = (self.head.load(Ordering::SeqCst) as usize) % CAP;
        let value = self.messages[head].load(Ordering::SeqCst);
        self.head.store(((head + 1) % CAP) as u32, Ordering::SeqCst);
        self.len.store(len - 1, Ordering::SeqCst);
        Some(value)
    }

    pub(crate) fn add_send_waiter(&self, id: TaskId) -> bool {
        add_waiter(&self.send_waiters, id)
    }

    pub(crate) fn remove_send_waiter(&self, id: TaskId) -> bool {
        remove_waiter(&self.send_waiters, id)
    }

    pub(crate) fn add_receive_waiter(&self, id: TaskId) -> bool {
        add_waiter(&self.recv_waiters, id)
    }

    pub(crate) fn remove_receive_waiter(&self, id: TaskId) -> bool {
        remove_waiter(&self.recv_waiters, id)
    }
}

impl<const CAP: usize> Default for MessageQueue<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

fn add_waiter(mask: &AtomicU32, id: TaskId) -> bool {
    if id.index() >= MAX_QUEUE_WAITERS {
        return false;
    }
    let bit = 1u32 << id.index();
    let previous = mask.fetch_or(bit, Ordering::SeqCst);
    previous & bit == 0
}

fn remove_waiter(mask: &AtomicU32, id: TaskId) -> bool {
    if id.index() >= MAX_QUEUE_WAITERS {
        return false;
    }
    let bit = 1u32 << id.index();
    let previous = mask.fetch_and(!bit, Ordering::SeqCst);
    previous & bit != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_is_fifo_and_wraps_without_heap() {
        let queue = MessageQueue::<3>::new();
        assert!(queue.is_empty());
        assert!(!queue.is_full());
        assert_eq!(queue.capacity(), 3);
        assert_eq!(queue.try_pop(), None);

        assert!(queue.try_push(10));
        assert!(queue.try_push(20));
        assert!(queue.try_push(30));
        assert!(queue.is_full());
        assert!(!queue.try_push(40));
        assert_eq!(queue.len(), 3);

        assert_eq!(queue.try_pop(), Some(10));
        assert!(queue.try_push(40));
        assert_eq!(queue.try_pop(), Some(20));
        assert_eq!(queue.try_pop(), Some(30));
        assert_eq!(queue.try_pop(), Some(40));
        assert_eq!(queue.try_pop(), None);
        assert!(queue.is_empty());

        for value in 0..10 {
            assert!(queue.try_push(value));
            assert_eq!(queue.try_pop(), Some(value));
        }
    }

    #[test]
    fn queue_waiter_masks_track_send_and_receive_waiters_separately() {
        let queue = MessageQueue::<2>::new();
        let first = TaskId::from_index(1);
        let second = TaskId::from_index(3);
        let too_high = TaskId::from_index(MAX_QUEUE_WAITERS);

        assert!(queue.add_send_waiter(first));
        assert!(!queue.add_send_waiter(first));
        assert!(queue.add_receive_waiter(second));
        assert_eq!(queue.send_waiters(), 1 << 1);
        assert_eq!(queue.receive_waiters(), 1 << 3);

        assert!(queue.remove_send_waiter(first));
        assert!(!queue.remove_send_waiter(first));
        assert!(queue.remove_receive_waiter(second));
        assert_eq!(queue.send_waiters(), 0);
        assert_eq!(queue.receive_waiters(), 0);

        assert!(!queue.add_send_waiter(too_high));
        assert!(!queue.add_receive_waiter(too_high));
        assert!(!queue.remove_send_waiter(too_high));
        assert!(!queue.remove_receive_waiter(too_high));
    }
}
