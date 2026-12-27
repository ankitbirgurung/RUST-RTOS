//! Deadline expiration, simultaneous wake-ups, and idle behavior tests.

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::{SimClock, TestPlatform};
use kernel::time::Tick;
use kernel::{Executor, IrqSignal, StepOutcome, Task, TaskAction, TaskContext, TaskId, TaskState};

type EventLog = Rc<RefCell<Vec<(&'static str, Tick)>>>;

struct SleepOnceTask {
    name: &'static str,
    ticks: u32,
    log: EventLog,
    sleeping: bool,
}

impl SleepOnceTask {
    fn new(name: &'static str, ticks: u32, log: &EventLog) -> Self {
        Self {
            name,
            ticks,
            log: Rc::clone(log),
            sleeping: false,
        }
    }
}

impl Task for SleepOnceTask {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        self.log.borrow_mut().push((self.name, ctx.now()));
        if !self.sleeping {
            self.sleeping = true;
            TaskAction::Sleep { ticks: self.ticks }
        } else {
            TaskAction::Complete
        }
    }
}

struct WaitOnceTask {
    name: &'static str,
    log: EventLog,
    waiting: bool,
}

impl WaitOnceTask {
    fn new(name: &'static str, log: &EventLog) -> Self {
        Self {
            name,
            log: Rc::clone(log),
            waiting: false,
        }
    }
}

impl Task for WaitOnceTask {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        self.log.borrow_mut().push((self.name, ctx.now()));
        if !self.waiting {
            self.waiting = true;
            TaskAction::WaitNotification
        } else {
            TaskAction::Complete
        }
    }
}

#[test]
fn sleep_deadline_expires_exactly_at_deadline_not_before() {
    let log: EventLog = Rc::new(RefCell::new(Vec::new()));
    let mut task = SleepOnceTask::new("A", 5, &log);
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let clock = SimClock::new(100);
    let signals = IrqSignal::<1>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |_| clock_for_wait.advance(1));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Sleeping));
    assert_eq!(&*log.borrow(), &[("A", 100)]);
    assert_eq!(platform.wait_count(), 0);

    // A single `step` keeps idling until the deadline is reached at tick 105.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(&*log.borrow(), &[("A", 100), ("A", 105)]);
    assert_eq!(platform.wait_count(), 5);
    assert_eq!(platform.wait_deadlines(), vec![Some(105); 5]);
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
}

#[test]
fn multiple_sleeping_tasks_wake_at_same_deadline_in_round_robin_order() {
    let log: EventLog = Rc::new(RefCell::new(Vec::new()));
    let mut a = SleepOnceTask::new("A", 4, &log);
    let mut b = SleepOnceTask::new("B", 4, &log);
    let mut executor = Executor::<2>::new();
    let a_id = executor.register(&mut a).unwrap();
    let b_id = executor.register(&mut b).unwrap();

    let clock = SimClock::new(0);
    let signals = IrqSignal::<2>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |_| clock_for_wait.advance(1));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(a_id)
    );
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(b_id)
    );
    assert_eq!(executor.task_state(a_id), Some(TaskState::Sleeping));
    assert_eq!(executor.task_state(b_id), Some(TaskState::Sleeping));

    // Both deadlines are tick 4. The executor idles once through four ticks,
    // then makes both tasks ready; A and B run on successive steps without
    // idling again.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(a_id)
    );
    assert_eq!(executor.task_state(a_id), Some(TaskState::Completed));
    assert_eq!(executor.task_state(b_id), Some(TaskState::Ready));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(b_id)
    );
    assert_eq!(executor.task_state(b_id), Some(TaskState::Completed));

    assert_eq!(&*log.borrow(), &[("A", 0), ("B", 0), ("A", 4), ("B", 4)]);
    assert_eq!(platform.wait_count(), 4);
    assert_eq!(platform.wait_deadlines(), vec![Some(4); 4]);
}

#[test]
fn notification_and_timer_wakeups_are_both_serviced_while_idle() {
    let log: EventLog = Rc::new(RefCell::new(Vec::new()));
    let mut sleeper = SleepOnceTask::new("sleep", 10, &log);
    let mut waiter = WaitOnceTask::new("wait", &log);
    let mut executor = Executor::<2>::new();
    let sleep_id = executor.register(&mut sleeper).unwrap();
    let wait_id = executor.register(&mut waiter).unwrap();

    let clock = SimClock::new(0);
    let signals = Rc::new(IrqSignal::<2>::new());
    let platform = TestPlatform::new();

    let clock_for_wait = clock.clone();
    let signals_for_wait = Rc::clone(&signals);
    platform.set_on_wait(move |_| {
        clock_for_wait.advance(1);
        // Simulated timer interrupt: at tick 3 it signals the waiting task
        // through the interrupt-safe mailbox without touching task code.
        if clock_for_wait.now() == 3 {
            assert!(signals_for_wait.notify(wait_id));
        }
    });

    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(sleep_id)
    );
    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(wait_id)
    );
    assert_eq!(executor.task_state(sleep_id), Some(TaskState::Sleeping));
    assert_eq!(executor.task_state(wait_id), Some(TaskState::Waiting));

    // Idle until tick 3, when the notification wakes the waiter early.
    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(wait_id)
    );
    assert_eq!(executor.task_state(wait_id), Some(TaskState::Completed));
    assert_eq!(clock.now(), 3);
    assert_eq!(platform.wait_count(), 3);

    // The sleeper still expires at its original deadline, tick 10.
    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(sleep_id)
    );
    assert_eq!(executor.task_state(sleep_id), Some(TaskState::Completed));
    assert_eq!(clock.now(), 10);
    assert_eq!(platform.wait_count(), 10);

    assert_eq!(
        &*log.borrow(),
        &[("sleep", 0), ("wait", 0), ("wait", 3), ("sleep", 10)]
    );
}

#[test]
fn idle_with_only_waiting_tasks_reports_no_timer_deadline() {
    struct WaitingOnly {
        polls: Rc<Cell<u32>>,
    }

    impl Task for WaitingOnly {
        fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
            self.polls.set(self.polls.get() + 1);
            TaskAction::WaitNotification
        }
    }

    let polls = Rc::new(Cell::new(0));
    let mut task = WaitingOnly {
        polls: Rc::clone(&polls),
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let clock = SimClock::new(50);
    let signals = Rc::new(IrqSignal::<1>::new());
    let platform = TestPlatform::new();
    let signals_for_wait = Rc::clone(&signals);
    platform.set_on_wait(move |deadline| {
        // There is no sleeping task, so there is no timer deadline to report.
        assert_eq!(deadline, None);
        assert!(signals_for_wait.notify(TaskId::from_index(0)));
    });

    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Waiting));
    assert_eq!(platform.wait_count(), 0);

    // The idle wait wakes on the simulated notification interrupt and then
    // polls the task in thread context.
    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(id)
    );
    assert_eq!(platform.wait_count(), 1);
    assert_eq!(platform.wait_deadlines(), vec![None]);
    assert_eq!(polls.get(), 2);
}

#[test]
fn sleep_zero_ticks_is_a_yield_and_does_not_block() {
    let log: EventLog = Rc::new(RefCell::new(Vec::new()));
    let mut task = SleepOnceTask::new("A", 0, &log);
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let clock = SimClock::new(10);
    let signals = IrqSignal::<1>::new();
    let platform = TestPlatform::new();

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Ready));
    assert_eq!(platform.wait_count(), 0);

    // The task runs again immediately on the next step without any idle wait.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(platform.wait_count(), 0);
    assert_eq!(&*log.borrow(), &[("A", 10), ("A", 10)]);
}

#[test]
fn sleep_deadline_is_anchored_when_action_is_applied_not_at_poll_start() {
    struct SlowPollTask {
        clock: SimClock,
        log: EventLog,
        phase: u8,
    }

    impl Task for SlowPollTask {
        fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
            self.log.borrow_mut().push(("A", ctx.now()));
            match self.phase {
                0 => {
                    self.phase = 1;
                    // Simulate a poll that takes 3 ticks after ctx.now() was
                    // captured. The Sleep deadline must start from the time
                    // the action is applied, not from the poll start time.
                    self.clock.advance(3);
                    TaskAction::Sleep { ticks: 5 }
                }
                _ => TaskAction::Complete,
            }
        }
    }

    let log: EventLog = Rc::new(RefCell::new(Vec::new()));
    let clock = SimClock::new(10);
    let mut task = SlowPollTask {
        clock: clock.clone(),
        log: Rc::clone(&log),
        phase: 0,
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let signals = IrqSignal::<1>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |_| clock_for_wait.advance(1));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    // ctx.now() was 10, the clock advanced to 13 during poll, so the deadline
    // is 13 + 5 = 18 rather than 10 + 5 = 15.
    assert_eq!(clock.now(), 13);
    assert_eq!(executor.task_state(id), Some(TaskState::Sleeping));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(platform.wait_count(), 5);
    assert_eq!(platform.wait_deadlines(), vec![Some(18); 5]);
    assert_eq!(&*log.borrow(), &[("A", 10), ("A", 18)]);
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
}
