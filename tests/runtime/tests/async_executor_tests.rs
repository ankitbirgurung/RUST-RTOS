//! Host tests for the no-heap Rust async executor.

use core::future::Future;
use core::pin::{pin, Pin};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

use kernel::async_exec::{AsyncExecutor, PollOutcome, RegisterError, WakeSet, MAX_WAKE_TASKS};

struct TestWake {
    wake_set: Arc<WakeSet>,
    index: usize,
}

impl Wake for TestWake {
    fn wake(self: Arc<Self>) {
        self.wake_set.wake(self.index);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wake_set.wake(self.index);
    }
}

fn waker_for(wake_set: &Arc<WakeSet>, index: usize) -> Waker {
    Waker::from(Arc::new(TestWake {
        wake_set: Arc::clone(wake_set),
        index,
    }))
}

struct IrqState {
    ready: AtomicBool,
    waker: Mutex<Option<Waker>>,
    polls: AtomicU32,
}

/// Simulated interrupt source that wakes the future through its stored waker.
#[derive(Clone)]
struct SimulatedIrq {
    state: Arc<IrqState>,
}

impl SimulatedIrq {
    fn new() -> Self {
        Self {
            state: Arc::new(IrqState {
                ready: AtomicBool::new(false),
                waker: Mutex::new(None),
                polls: AtomicU32::new(0),
            }),
        }
    }

    fn raise(&self) {
        self.state.ready.store(true, Ordering::SeqCst);
        let waker = self
            .state
            .waker
            .lock()
            .expect("waker mutex poisoned")
            .take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn poll_count(&self) -> u32 {
        self.state.polls.load(Ordering::SeqCst)
    }
}

impl Future for SimulatedIrq {
    type Output = u32;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<u32> {
        let polls = self.state.polls.fetch_add(1, Ordering::SeqCst) + 1;
        if self.state.ready.load(Ordering::SeqCst) {
            Poll::Ready(polls)
        } else {
            *self.state.waker.lock().expect("waker mutex poisoned") = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

#[test]
fn interrupt_wake_polls_only_after_wake_and_completes() {
    let wake_set = Arc::new(WakeSet::new());
    let irq = SimulatedIrq::new();
    let future_irq = irq.clone();
    let result = Arc::new(AtomicU32::new(0));
    let future_result = Arc::clone(&result);
    let mut executor = AsyncExecutor::<2>::new();
    let mut future = pin!(async move {
        let polls = future_irq.await;
        future_result.store(polls, Ordering::SeqCst);
    });

    executor
        .register(future.as_mut(), waker_for(&wake_set, 0))
        .expect("first task fits");
    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Pending);
    assert_eq!(irq.poll_count(), 1);
    assert_eq!(result.load(Ordering::SeqCst), 0);

    // With no wake-up, the executor must not poll the future again.
    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Pending);
    assert_eq!(irq.poll_count(), 1);

    // The simulated interrupt sets the event and calls the waker from the
    // interrupt side; only then does the executor poll again.
    irq.raise();
    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Complete);
    assert_eq!(irq.poll_count(), 2);
    assert_eq!(result.load(Ordering::SeqCst), 2);
    assert!(executor.is_complete());
}

#[test]
fn woken_task_is_polled_without_polling_other_pending_tasks() {
    let wake_set = Arc::new(WakeSet::new());
    let irq0 = SimulatedIrq::new();
    let irq1 = SimulatedIrq::new();
    let done0 = Arc::new(AtomicBool::new(false));
    let done1 = Arc::new(AtomicBool::new(false));
    let mut executor = AsyncExecutor::<2>::new();

    let future_irq0 = irq0.clone();
    let future_done0 = Arc::clone(&done0);
    let mut future0 = pin!(async move {
        future_irq0.await;
        future_done0.store(true, Ordering::SeqCst);
    });
    let future_irq1 = irq1.clone();
    let future_done1 = Arc::clone(&done1);
    let mut future1 = pin!(async move {
        future_irq1.await;
        future_done1.store(true, Ordering::SeqCst);
    });

    let id0 = executor
        .register(future0.as_mut(), waker_for(&wake_set, 0))
        .expect("task 0 fits");
    let id1 = executor
        .register(future1.as_mut(), waker_for(&wake_set, 1))
        .expect("task 1 fits");
    assert_eq!(id0.index(), 0);
    assert_eq!(id1.index(), 1);

    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Pending);
    assert_eq!(irq0.poll_count(), 1);
    assert_eq!(irq1.poll_count(), 1);

    irq1.raise();
    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Pending);
    assert_eq!(irq0.poll_count(), 1);
    assert_eq!(irq1.poll_count(), 2);
    assert!(!done0.load(Ordering::SeqCst));
    assert!(done1.load(Ordering::SeqCst));

    irq0.raise();
    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Complete);
    assert_eq!(irq0.poll_count(), 2);
    assert_eq!(irq1.poll_count(), 2);
    assert!(done0.load(Ordering::SeqCst));
}

struct WakeOnce {
    polls: Arc<AtomicU32>,
}

impl Future for WakeOnce {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let polls = self.polls.fetch_add(1, Ordering::SeqCst) + 1;
        if polls == 1 {
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

#[test]
fn self_wake_is_repolled_in_the_same_poll_ready_pass() {
    let wake_set = Arc::new(WakeSet::new());
    let polls = Arc::new(AtomicU32::new(0));
    let mut executor = AsyncExecutor::<1>::new();
    let mut future = pin!(WakeOnce {
        polls: Arc::clone(&polls)
    });
    executor
        .register(future.as_mut(), waker_for(&wake_set, 0))
        .expect("task fits");

    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Complete);
    assert_eq!(polls.load(Ordering::SeqCst), 2);
}

#[test]
fn coalesced_wakes_do_not_cause_extra_polls() {
    let wake_set = Arc::new(WakeSet::new());
    let irq = SimulatedIrq::new();
    let future_irq = irq.clone();
    let mut executor = AsyncExecutor::<1>::new();
    let mut future = pin!(async move {
        let _ = future_irq.await;
    });
    executor
        .register(future.as_mut(), waker_for(&wake_set, 0))
        .expect("task fits");

    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Pending);
    assert_eq!(irq.poll_count(), 1);

    assert!(wake_set.wake(0));
    assert!(wake_set.wake(0));
    irq.raise();
    assert!(wake_set.wake(0));
    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Complete);
    assert_eq!(irq.poll_count(), 2);
}

#[test]
fn capacity_is_fixed_and_completed_slots_are_not_reused() {
    let wake_set = Arc::new(WakeSet::new());
    let mut executor = AsyncExecutor::<1>::new();
    let mut first = pin!(core::future::ready(()));
    let mut second = pin!(core::future::pending::<()>());

    executor
        .register(first.as_mut(), waker_for(&wake_set, 0))
        .expect("first task fits");
    assert_eq!(executor.poll_ready(&wake_set), PollOutcome::Complete);
    assert_eq!(executor.task_count(), 1);
    assert_eq!(
        executor.register(second.as_mut(), waker_for(&wake_set, 0)),
        Err(RegisterError::Full)
    );

    let mut empty = AsyncExecutor::<1>::new();
    assert_eq!(empty.poll_ready(&wake_set), PollOutcome::Complete);
}

#[test]
fn wake_set_ignores_out_of_range_task_indices() {
    let wake_set = WakeSet::new();
    assert!(wake_set.wake(MAX_WAKE_TASKS - 1));
    assert!(!wake_set.wake(MAX_WAKE_TASKS));
    assert!(wake_set.has_pending());
    assert_eq!(wake_set.take_ready(), 1 << (MAX_WAKE_TASKS - 1));
    assert!(!wake_set.has_pending());
    assert_eq!(wake_set.take_ready(), 0);
}
