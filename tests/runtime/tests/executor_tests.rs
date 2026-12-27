//! Executor scheduling, idle, and completion tests.

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::{SimClock, TestPlatform};
use kernel::{Executor, IrqSignal, StepOutcome, Task, TaskAction, TaskContext, TaskId, TaskState};

struct LoggingYieldTask {
    name: &'static str,
    log: Rc<RefCell<Vec<&'static str>>>,
}

impl Task for LoggingYieldTask {
    fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
        self.log.borrow_mut().push(self.name);
        TaskAction::Yield
    }
}

struct CompleteOnFirstPoll {
    polls: Rc<Cell<u32>>,
}

impl Task for CompleteOnFirstPoll {
    fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
        self.polls.set(self.polls.get() + 1);
        TaskAction::Complete
    }
}

struct SleepLogger {
    ticks: u32,
    log: Rc<RefCell<Vec<u32>>>,
}

impl Task for SleepLogger {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        self.log.borrow_mut().push(ctx.now());
        if self.log.borrow().len() == 1 {
            TaskAction::Sleep { ticks: self.ticks }
        } else {
            TaskAction::Complete
        }
    }
}

struct WaitLogger {
    log: Rc<RefCell<Vec<u32>>>,
    polls: Rc<Cell<u32>>,
}

impl Task for WaitLogger {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        self.polls.set(self.polls.get() + 1);
        self.log.borrow_mut().push(ctx.now());
        if self.log.borrow().len() == 1 {
            TaskAction::WaitNotification
        } else {
            TaskAction::Complete
        }
    }
}

#[test]
fn round_robin_runs_ready_tasks_in_registration_order() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut a = LoggingYieldTask {
        name: "A",
        log: Rc::clone(&log),
    };
    let mut b = LoggingYieldTask {
        name: "B",
        log: Rc::clone(&log),
    };
    let mut c = LoggingYieldTask {
        name: "C",
        log: Rc::clone(&log),
    };

    let mut executor = Executor::<3>::new();
    let a_id = executor.register(&mut a).unwrap();
    let b_id = executor.register(&mut b).unwrap();
    let c_id = executor.register(&mut c).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<3>::new();

    let expected = [
        (a_id, "A"),
        (b_id, "B"),
        (c_id, "C"),
        (a_id, "A"),
        (b_id, "B"),
        (c_id, "C"),
    ];
    for (id, _) in expected {
        assert_eq!(
            executor.step(&platform, &clock, &signals),
            StepOutcome::Ran(id)
        );
    }

    assert_eq!(&*log.borrow(), &["A", "B", "C", "A", "B", "C"]);
    assert_eq!(platform.wait_count(), 0);
}

#[test]
fn cooperative_yield_returns_control_after_each_poll() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut a = LoggingYieldTask {
        name: "A",
        log: Rc::clone(&log),
    };
    let mut b = LoggingYieldTask {
        name: "B",
        log: Rc::clone(&log),
    };

    let mut executor = Executor::<2>::new();
    let a_id = executor.register(&mut a).unwrap();
    let b_id = executor.register(&mut b).unwrap();
    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<2>::new();

    // Each call to `step` polls exactly one task. Task A yields, but the next
    // poll belongs to B before A runs again.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(a_id)
    );
    assert_eq!(&*log.borrow(), &["A"]);
    assert_eq!(executor.task_state(a_id), Some(TaskState::Ready));
    assert_eq!(executor.task_state(b_id), Some(TaskState::Ready));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(b_id)
    );
    assert_eq!(&*log.borrow(), &["A", "B"]);

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(a_id)
    );
    assert_eq!(&*log.borrow(), &["A", "B", "A"]);
}

#[test]
fn completed_tasks_are_not_polled_again() {
    let polls = Rc::new(Cell::new(0));
    let log = Rc::new(RefCell::new(Vec::new()));

    let mut completing = CompleteOnFirstPoll {
        polls: Rc::clone(&polls),
    };
    let mut yielder = LoggingYieldTask {
        name: "Y",
        log: Rc::clone(&log),
    };

    let mut executor = Executor::<2>::new();
    let completing_id = executor.register(&mut completing).unwrap();
    let yielder_id = executor.register(&mut yielder).unwrap();
    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<2>::new();

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(completing_id)
    );
    assert_eq!(
        executor.task_state(completing_id),
        Some(TaskState::Completed)
    );

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(yielder_id)
    );
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(yielder_id)
    );

    assert_eq!(polls.get(), 1);
    assert_eq!(&*log.borrow(), &["Y", "Y"]);
    assert!(!executor.notify(&platform, completing_id));
}

#[test]
fn empty_executor_reports_no_tasks_without_entering_idle() {
    let mut executor = Executor::<4>::new();
    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<4>::new();

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::NoTasks
    );
    assert_eq!(platform.wait_count(), 0);
    assert_eq!(executor.task_state(TaskId::from_index(0)), None);
}

#[test]
fn idle_waits_for_each_tick_until_sleep_deadline() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut task = SleepLogger {
        ticks: 3,
        log: Rc::clone(&log),
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let clock = SimClock::new(0);
    let signals = IrqSignal::<1>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |_| clock_for_wait.advance(1));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Sleeping));
    assert_eq!(platform.wait_count(), 0);

    // No task is ready. The executor must idle-wait through ticks 1, 2, and 3
    // and then poll the task once its deadline expires.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(platform.wait_count(), 3);
    assert_eq!(&*log.borrow(), &[0, 3]);
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert!(platform.critical_section_count() > 0);
}

#[test]
fn idle_wakes_on_irq_signal_without_running_task_in_interrupt() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let polls = Rc::new(Cell::new(0));
    let mut task = WaitLogger {
        log: Rc::clone(&log),
        polls: Rc::clone(&polls),
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = Rc::new(IrqSignal::<1>::new());

    let polls_in_isr = Rc::new(Cell::new(u32::MAX));
    let signals_for_wait = Rc::clone(&signals);
    let polls_for_wait = Rc::clone(&polls);
    let polls_in_isr_for_wait = Rc::clone(&polls_in_isr);
    platform.set_on_wait(move |_| {
        // This closure plays the role of an interrupt handler: it only posts
        // the interrupt-safe signal. It must not poll the task.
        polls_in_isr_for_wait.set(polls_for_wait.get());
        assert!(signals_for_wait.notify(id));
    });

    // First poll returns WaitNotification; no ready task remains.
    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Waiting));
    assert_eq!(polls.get(), 1);

    // The idle path enters WFI, the simulated ISR posts a signal, and the
    // executor drains it and polls the task outside interrupt context.
    assert_eq!(
        executor.step(&platform, &clock, signals.as_ref()),
        StepOutcome::Ran(id)
    );
    assert_eq!(platform.wait_count(), 1);
    assert_eq!(polls_in_isr.get(), 1);
    assert_eq!(polls.get(), 2);
    assert_eq!(&*log.borrow(), &[0, 0]);
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
}

#[test]
fn run_returns_after_all_tasks_complete() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut task = SleepLogger {
        ticks: 2,
        log: Rc::clone(&log),
    };
    let mut executor = Executor::<1>::new();
    let _id = executor.register(&mut task).unwrap();

    let clock = SimClock::new(0);
    let signals = IrqSignal::<1>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |_| clock_for_wait.advance(1));

    executor.run(&platform, &clock, &signals);

    assert_eq!(&*log.borrow(), &[0, 2]);
    assert_eq!(platform.wait_count(), 2);
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::AllComplete
    );
}
