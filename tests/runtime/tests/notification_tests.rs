//! Notification delivery, coalescing, and sleep-interaction tests.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::{SimClock, TestPlatform};
use kernel::{Executor, IrqSignal, StepOutcome, Task, TaskAction, TaskContext, TaskId, TaskState};

/// Task that consumes one pending notification per poll and waits again.
struct WaitTask {
    polls: Rc<Cell<u32>>,
    notifications: Rc<Cell<u32>>,
}

impl WaitTask {
    fn new(polls: &Rc<Cell<u32>>, notifications: &Rc<Cell<u32>>) -> Self {
        Self {
            polls: Rc::clone(polls),
            notifications: Rc::clone(notifications),
        }
    }
}

impl Task for WaitTask {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        self.polls.set(self.polls.get() + 1);
        if ctx.take_notification() {
            self.notifications.set(self.notifications.get() + 1);
        }
        TaskAction::WaitNotification
    }
}

#[test]
fn notification_wakes_waiting_task_and_is_delivered_once() {
    let polls = Rc::new(Cell::new(0));
    let notifications = Rc::new(Cell::new(0));
    let mut task = WaitTask::new(&polls, &notifications);
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<1>::new();

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Waiting));
    assert_eq!(polls.get(), 1);
    assert_eq!(notifications.get(), 0);

    assert!(executor.notify(&platform, id));
    assert_eq!(executor.task_state(id), Some(TaskState::Ready));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(notifications.get(), 1);
    assert_eq!(executor.task_state(id), Some(TaskState::Waiting));

    assert!(executor.notify(&platform, id));
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(notifications.get(), 2);
    assert_eq!(polls.get(), 3);
    assert_eq!(platform.wait_count(), 0);
    assert!(!executor.notify(&platform, TaskId::from_index(1)));
}

#[test]
fn multiple_pending_notifications_coalesce_to_one_delivery() {
    let polls = Rc::new(Cell::new(0));
    let notifications = Rc::new(Cell::new(0));
    let mut task = WaitTask::new(&polls, &notifications);
    let mut executor = Executor::<2>::new();
    let id = executor.register(&mut task).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<2>::new();

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Waiting));

    // An ISR can signal several times before the executor drains the mailbox.
    assert!(signals.notify(id));
    assert!(signals.notify(id));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(notifications.get(), 1);
    assert_eq!(executor.task_state(id), Some(TaskState::Waiting));

    // The coalesced notification was consumed and the task blocks again.
    // A later single notification produces exactly one more delivery.
    assert!(signals.notify(id));
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(notifications.get(), 2);
    assert_eq!(polls.get(), 3);
    assert_eq!(executor.task_state(id), Some(TaskState::Waiting));
}

#[test]
fn pending_notification_does_not_veto_sleep_and_is_preserved() {
    struct NotifyBeforeSleep {
        phase: u8,
        wake_tick: Rc<Cell<u32>>,
        saw_pending: Rc<Cell<bool>>,
        consumed: Rc<Cell<bool>>,
    }

    impl Task for NotifyBeforeSleep {
        fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
            match self.phase {
                0 => {
                    self.phase = 1;
                    TaskAction::Yield
                }
                1 => {
                    self.phase = 2;
                    // Ask to sleep without consuming the pending notification.
                    // The executor must arm the deadline and preserve the
                    // notification rather than keeping the task ready.
                    TaskAction::Sleep { ticks: 50 }
                }
                _ => {
                    self.wake_tick.set(ctx.now());
                    self.saw_pending.set(ctx.has_notification());
                    self.consumed.set(ctx.take_notification());
                    TaskAction::Complete
                }
            }
        }
    }

    let wake_tick = Rc::new(Cell::new(0));
    let saw_pending = Rc::new(Cell::new(false));
    let consumed = Rc::new(Cell::new(false));
    let mut task = NotifyBeforeSleep {
        phase: 0,
        wake_tick: Rc::clone(&wake_tick),
        saw_pending: Rc::clone(&saw_pending),
        consumed: Rc::clone(&consumed),
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<1>::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |_| clock_for_wait.advance(1));

    // First poll yields; the task is Ready, not blocked.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Ready));

    // Notification arrives while the task is Ready, before it asks to sleep.
    assert!(executor.notify(&platform, id));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    // The task is genuinely asleep: the pending notification did not veto
    // Sleep and was not consumed.
    assert_eq!(executor.task_state(id), Some(TaskState::Sleeping));
    assert_eq!(platform.wait_count(), 0);

    // The sleep runs to its full 50-tick deadline, then the task observes the
    // preserved notification exactly once.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(platform.wait_count(), 50);
    assert_eq!(wake_tick.get(), 50);
    assert!(saw_pending.get());
    assert!(consumed.get());
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
}

#[test]
fn notification_during_sleep_wakes_early_through_irq_mailbox() {
    struct SleepUntilNotified {
        notifications: Rc<Cell<u32>>,
        phase: u8,
    }

    impl Task for SleepUntilNotified {
        fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
            if ctx.take_notification() {
                self.notifications.set(self.notifications.get() + 1);
                return TaskAction::Complete;
            }
            if self.phase == 0 {
                self.phase = 1;
                // A 100-tick sleep that should be cut short by the interrupt.
                TaskAction::Sleep { ticks: 100 }
            } else {
                TaskAction::Complete
            }
        }
    }

    let notifications = Rc::new(Cell::new(0));
    let mut task = SleepUntilNotified {
        notifications: Rc::clone(&notifications),
        phase: 0,
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = Rc::new(IrqSignal::<1>::new());

    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Sleeping));

    // Simulated ISR only posts to the mailbox; scheduler state is untouched
    // until the executor drains it in thread context.
    assert!(signals.notify(id));
    assert_eq!(executor.task_state(id), Some(TaskState::Sleeping));

    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(id)
    );
    assert_eq!(notifications.get(), 1);
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(clock.now(), 0);
    assert_eq!(platform.wait_count(), 0);
}

#[test]
fn pending_notification_satisfies_wait_without_blocking() {
    let polls = Rc::new(Cell::new(0));
    let notifications = Rc::new(Cell::new(0));
    let mut task = WaitTask::new(&polls, &notifications);
    let mut executor = Executor::<2>::new();
    let id = executor.register(&mut task).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<2>::new();

    // Notify while the task is Ready, before it ever waits.
    assert!(executor.notify(&platform, id));

    // The first poll consumes the pending notification and then blocks again,
    // because returning WaitNotification satisfies the wait immediately.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(notifications.get(), 1);
    assert_eq!(executor.task_state(id), Some(TaskState::Waiting));
    assert_eq!(platform.wait_count(), 0);
}

#[test]
fn simultaneous_notifications_wake_multiple_tasks_in_round_robin_order() {
    let a_polls = Rc::new(Cell::new(0));
    let b_polls = Rc::new(Cell::new(0));
    let a_notifications = Rc::new(Cell::new(0));
    let b_notifications = Rc::new(Cell::new(0));
    let mut a = WaitTask::new(&a_polls, &a_notifications);
    let mut b = WaitTask::new(&b_polls, &b_notifications);
    let mut executor = Executor::<2>::new();
    let a_id = executor.register(&mut a).unwrap();
    let b_id = executor.register(&mut b).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<2>::new();

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(a_id)
    );
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(b_id)
    );
    assert_eq!(executor.task_state(a_id), Some(TaskState::Waiting));
    assert_eq!(executor.task_state(b_id), Some(TaskState::Waiting));

    assert!(signals.notify(a_id));
    assert!(signals.notify(b_id));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(a_id)
    );
    assert_eq!(a_notifications.get(), 1);
    assert_eq!(executor.task_state(b_id), Some(TaskState::Ready));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(b_id)
    );
    assert_eq!(b_notifications.get(), 1);
    assert_eq!(a_polls.get(), 2);
    assert_eq!(b_polls.get(), 2);
    assert_eq!(platform.wait_count(), 0);
}

#[test]
fn notification_to_completed_task_is_rejected() {
    struct CompleteNow;

    impl Task for CompleteNow {
        fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
            TaskAction::Complete
        }
    }

    let mut task = CompleteNow;
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();
    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<1>::new();

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));

    // Thread-context and ISR notifications for completed tasks are ignored.
    assert!(!executor.notify(&platform, id));
    assert!(signals.notify(id));
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::AllComplete
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(platform.wait_count(), 0);
}
