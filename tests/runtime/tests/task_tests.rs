//! Task registration, capacity, and lifecycle tests.

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::{SimClock, TestPlatform};
use kernel::{
    Executor, IrqSignal, RegisterError, StepOutcome, Task, TaskAction, TaskContext, TaskId,
    TaskState,
};

struct YieldTask {
    polls: Rc<Cell<u32>>,
}

impl Task for YieldTask {
    fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
        self.polls.set(self.polls.get() + 1);
        TaskAction::Yield
    }
}

struct YieldThenComplete {
    polls: Rc<Cell<u32>>,
}

impl Task for YieldThenComplete {
    fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
        let count = self.polls.get() + 1;
        self.polls.set(count);
        if count == 1 {
            TaskAction::Yield
        } else {
            TaskAction::Complete
        }
    }
}

struct SleepThenComplete {
    ticks: u32,
    log: Rc<RefCell<Vec<u32>>>,
}

impl Task for SleepThenComplete {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        self.log.borrow_mut().push(ctx.now());
        if self.log.borrow().len() == 1 {
            TaskAction::Sleep { ticks: self.ticks }
        } else {
            TaskAction::Complete
        }
    }
}

struct CompleteImmediately;

impl Task for CompleteImmediately {
    fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
        TaskAction::Complete
    }
}

struct WaitThenComplete {
    log: Rc<RefCell<Vec<u32>>>,
}

impl Task for WaitThenComplete {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        self.log.borrow_mut().push(ctx.now());
        if self.log.borrow().len() == 1 {
            TaskAction::WaitNotification
        } else {
            TaskAction::Complete
        }
    }
}

#[test]
fn registration_assigns_unique_ids_and_ready_state() {
    let polls = Rc::new(Cell::new(0));
    let mut first = YieldTask {
        polls: Rc::clone(&polls),
    };
    let mut second = YieldTask {
        polls: Rc::clone(&polls),
    };
    let mut third = YieldTask {
        polls: Rc::clone(&polls),
    };

    let mut executor = Executor::<3>::new();
    let first_id = executor.register(&mut first).unwrap();
    let second_id = executor.register(&mut second).unwrap();
    let third_id = executor.register(&mut third).unwrap();

    assert_eq!(first_id, TaskId::from_index(0));
    assert_eq!(second_id, TaskId::from_index(1));
    assert_eq!(third_id, TaskId::from_index(2));
    assert_ne!(first_id, second_id);
    assert_ne!(second_id, third_id);

    assert_eq!(executor.task_state(first_id), Some(TaskState::Ready));
    assert_eq!(executor.task_state(second_id), Some(TaskState::Ready));
    assert_eq!(executor.task_state(third_id), Some(TaskState::Ready));
    assert_eq!(executor.task_state(TaskId::from_index(3)), None);
    assert_eq!(executor.task_state(TaskId::from_index(usize::MAX)), None);
}

#[test]
fn capacity_exhaustion_is_reported_without_changing_state() {
    let polls = Rc::new(Cell::new(0));
    let mut first = YieldTask {
        polls: Rc::clone(&polls),
    };
    let mut second = YieldTask {
        polls: Rc::clone(&polls),
    };
    let mut overflow = YieldTask {
        polls: Rc::clone(&polls),
    };

    let mut executor = Executor::<2>::new();
    let first_id = executor.register(&mut first).unwrap();
    let second_id = executor.register(&mut second).unwrap();
    assert_eq!(executor.register(&mut overflow), Err(RegisterError::Full));

    assert_eq!(first_id, TaskId::from_index(0));
    assert_eq!(second_id, TaskId::from_index(1));
    assert_eq!(executor.task_state(first_id), Some(TaskState::Ready));
    assert_eq!(executor.task_state(second_id), Some(TaskState::Ready));
    assert_eq!(executor.task_state(TaskId::from_index(2)), None);
    assert_eq!(polls.get(), 0);
}

#[test]
fn completed_slots_remain_occupied_and_are_not_reused() {
    let polls = Rc::new(Cell::new(0));
    let mut completing = CompleteImmediately;
    let mut replacement = YieldTask {
        polls: Rc::clone(&polls),
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut completing).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<1>::new();

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));

    // Task IDs are stable slot indices and completed slots are not reclaimed.
    assert_eq!(
        executor.register(&mut replacement),
        Err(RegisterError::Full)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::AllComplete
    );
    assert_eq!(polls.get(), 0);
}

#[test]
fn zero_capacity_executor_has_no_tasks() {
    let mut executor = Executor::<0>::new();
    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<0>::new();

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::NoTasks
    );
    assert_eq!(executor.task_state(TaskId::from_index(0)), None);
    assert_eq!(platform.wait_count(), 0);
}

#[test]
fn yield_then_complete_transitions_through_ready_and_completed() {
    let polls = Rc::new(Cell::new(0));
    let mut task = YieldThenComplete {
        polls: Rc::clone(&polls),
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let platform = TestPlatform::new();
    let clock = SimClock::new(0);
    let signals = IrqSignal::<1>::new();

    assert_eq!(executor.task_state(id), Some(TaskState::Ready));
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Ready));
    assert_eq!(polls.get(), 1);

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(polls.get(), 2);

    // A completed task is never polled again.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::AllComplete
    );
    assert_eq!(polls.get(), 2);
    assert_eq!(platform.wait_count(), 0);
}

#[test]
fn sleep_transitions_through_sleeping_back_to_ready() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut task = SleepThenComplete {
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
    assert_eq!(&*log.borrow(), &[0]);

    // The idle path waits through ticks 1, 2, and 3, then runs the task.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(&*log.borrow(), &[0, 3]);
    assert_eq!(platform.wait_count(), 3);
}

#[test]
fn wait_notification_transitions_waiting_to_ready_and_then_completed() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut task = WaitThenComplete {
        log: Rc::clone(&log),
    };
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
    assert_eq!(platform.wait_count(), 0);

    assert!(executor.notify(&platform, id));
    assert_eq!(executor.task_state(id), Some(TaskState::Ready));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(&*log.borrow(), &[0, 0]);

    assert!(!executor.notify(&platform, id));
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::AllComplete
    );
}
