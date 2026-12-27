//! Small no-heap executor for Rust `async` tasks.
//!
//! The executor owns a fixed number of pinned futures and polls only tasks that
//! have been woken. It never allocates and never busy-polls: when every task is
//! pending, it returns [`PollOutcome::Pending`] so the caller can block the
//! surrounding preemptive task until an interrupt (or another task) wakes the
//! executor through a [`Waker`].
//!
//! Wake-ups are recorded in a [`WakeSet`], an interrupt-safe atomic bitmask.
//! The architecture crate supplies the [`Waker`] implementation that marks the
//! task bit and wakes the preemptive task; the kernel stays free of `unsafe`
//! and hardware dependencies. A typical firmware pattern is:
//!
//! 1. Pin a future on the stack of one preemptive task and register it with a
//!    [`Waker`] tied to a [`WakeSet`].
//! 2. Call [`AsyncExecutor::poll_ready`] in a loop.
//! 3. On [`PollOutcome::Pending`], block the preemptive task until a wake
//!    arrives (for example with an interrupt-safe queue receive).
//! 4. When the executor completes, finish the preemptive task.
//!
//! Only tasks whose bit was set, plus newly registered tasks, are polled. A
//! wake that arrives while a task is being polled is seen by the same
//! `poll_ready` call, so a self-waking future makes progress without returning
//! to the caller.

use core::future::Future;
use core::pin::Pin;
use core::sync::atomic::{AtomicU32, Ordering};
use core::task::{Context, Waker};

pub use crate::scheduler::RegisterError;

/// Maximum number of tasks whose wake bits can be tracked in one [`WakeSet`].
pub const MAX_WAKE_TASKS: usize = 32;

/// Interrupt-safe readiness bitmask for async tasks.
///
/// `wake(index)` sets the bit for task `index` and is safe from kernel-aware
/// interrupt handlers and thread context. Multiple wakes before the executor
/// drains the set coalesce into one bit. The executor calls [`Self::take_ready`]
/// to atomically take and clear all pending bits.
pub struct WakeSet {
    ready: AtomicU32,
}

impl WakeSet {
    /// Creates an empty wake set.
    pub const fn new() -> Self {
        Self {
            ready: AtomicU32::new(0),
        }
    }

    /// Marks task `index` ready.
    ///
    /// Returns `false` without changing state if `index` is at least
    /// [`MAX_WAKE_TASKS`]. Multiple wakes before the next poll coalesce.
    pub fn wake(&self, index: usize) -> bool {
        if index >= MAX_WAKE_TASKS {
            return false;
        }
        self.ready.fetch_or(1u32 << index, Ordering::Release);
        true
    }

    /// Takes and clears all pending readiness bits.
    pub fn take_ready(&self) -> u32 {
        self.ready.swap(0, Ordering::AcqRel)
    }

    /// Returns whether any wake bit is currently pending.
    pub fn has_pending(&self) -> bool {
        self.ready.load(Ordering::Acquire) != 0
    }
}

impl Default for WakeSet {
    fn default() -> Self {
        Self::new()
    }
}

/// Stable identifier for a future registered in an [`AsyncExecutor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AsyncTaskId(usize);

impl AsyncTaskId {
    /// Returns the registration slot index.
    pub const fn index(self) -> usize {
        self.0
    }
}

/// Result of one [`AsyncExecutor::poll_ready`] pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollOutcome {
    /// At least one registered future is still pending. The caller should wait
    /// for a wake-up before polling again; polling again without a wake is a
    /// no-op and is not needed.
    Pending,
    /// Every registered future has completed.
    Complete,
}

struct TaskSlot<'a> {
    future: Pin<&'a mut (dyn Future<Output = ()> + 'a)>,
    waker: Waker,
    started: bool,
    completed: bool,
}

/// Fixed-capacity executor for pinned futures with no heap allocation.
///
/// `N` is a compile-time capacity and must not exceed [`MAX_WAKE_TASKS`].
/// Futures are borrowed for the lifetime of the executor, so firmware can pin
/// them on the stack of the preemptive task that runs the executor. Slots are
/// not reclaimed after completion.
pub struct AsyncExecutor<'a, const N: usize> {
    slots: [Option<TaskSlot<'a>>; N],
}

impl<'a, const N: usize> AsyncExecutor<'a, N> {
    /// Creates an empty executor.
    pub const fn new() -> Self {
        const { assert!(N <= MAX_WAKE_TASKS) };
        Self {
            slots: [const { None }; N],
        }
    }

    /// Registers a pinned future and the [`Waker`] the executor passes to it.
    ///
    /// The first free slot is used. If all `N` slots are occupied, no state is
    /// changed and [`RegisterError::Full`] is returned. Newly registered tasks
    /// are polled on the next [`Self::poll_ready`] call even without a wake.
    pub fn register(
        &mut self,
        future: Pin<&'a mut (dyn Future<Output = ()> + 'a)>,
        waker: Waker,
    ) -> Result<AsyncTaskId, RegisterError> {
        let Some(index) = self.slots.iter().position(Option::is_none) else {
            return Err(RegisterError::Full);
        };
        self.slots[index] = Some(TaskSlot {
            future,
            waker,
            started: false,
            completed: false,
        });
        Ok(AsyncTaskId(index))
    }

    /// Returns the number of occupied task slots, including completed tasks.
    pub fn task_count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }

    /// Returns whether at least one registered task has not completed.
    pub fn has_active(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| slot.as_ref().is_some_and(|slot| !slot.completed))
    }

    /// Returns whether every registered task has completed.
    pub fn is_complete(&self) -> bool {
        !self.has_active()
    }

    /// Polls newly registered and woken tasks, returning when no more work is
    /// immediately ready.
    ///
    /// The first call polls every newly registered future once. Later calls
    /// poll only tasks whose bit was set in `wake`, plus any task woken during
    /// the pass itself. If a task's waker is called synchronously while it is
    /// being polled, the executor polls that task again in the same call rather
    /// than returning [`PollOutcome::Pending`]. Calling `poll_ready` again
    /// without any new wake performs no polls.
    pub fn poll_ready(&mut self, wake: &WakeSet) -> PollOutcome {
        loop {
            let ready = wake.take_ready();
            for (index, slot) in self.slots.iter_mut().enumerate() {
                let Some(slot) = slot.as_mut() else {
                    continue;
                };
                if slot.completed {
                    continue;
                }
                let woken = (ready & (1u32 << index)) != 0;
                if slot.started && !woken {
                    continue;
                }
                slot.started = true;
                let waker = slot.waker.clone();
                let mut context = Context::from_waker(&waker);
                if slot.future.as_mut().poll(&mut context).is_ready() {
                    slot.completed = true;
                }
            }
            if wake.has_pending() {
                continue;
            }
            break;
        }

        if self.has_active() {
            PollOutcome::Pending
        } else {
            PollOutcome::Complete
        }
    }
}

impl<const N: usize> Default for AsyncExecutor<'_, N> {
    fn default() -> Self {
        Self::new()
    }
}
