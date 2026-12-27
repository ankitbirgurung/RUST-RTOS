//! Tick conversion, wraparound-safe deadline arithmetic, and wrapped sleeps.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{SimClock, TestPlatform};
use kernel::time::{
    clamp_sleep_ticks, deadline_after, has_reached, ms_to_ticks, ticks_to_ms, Tick,
    MAX_SLEEP_TICKS, TICKS_PER_MS, TICK_HZ,
};
use kernel::{Executor, IrqSignal, StepOutcome, Task, TaskAction, TaskContext, TaskState};

struct SleepThenLog {
    ticks: u32,
    log: Rc<RefCell<Vec<Tick>>>,
    sleeping: bool,
}

impl Task for SleepThenLog {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        self.log.borrow_mut().push(ctx.now());
        if !self.sleeping {
            self.sleeping = true;
            TaskAction::Sleep { ticks: self.ticks }
        } else {
            TaskAction::Complete
        }
    }
}

#[test]
fn tick_conversion_is_documented_and_saturating() {
    assert_eq!(TICKS_PER_MS, 1);
    assert_eq!(TICK_HZ, 1_000);
    assert_eq!(ms_to_ticks(0), 0);
    assert_eq!(ms_to_ticks(1), 1);
    assert_eq!(ms_to_ticks(500), 500);
    assert_eq!(ticks_to_ms(1_000), 1_000);
    assert_eq!(MAX_SLEEP_TICKS, 0x7FFF_FFFF);
    assert_eq!(ms_to_ticks(MAX_SLEEP_TICKS), MAX_SLEEP_TICKS);
    assert_eq!(ms_to_ticks(MAX_SLEEP_TICKS + 1), MAX_SLEEP_TICKS);
    assert_eq!(ms_to_ticks(u32::MAX), MAX_SLEEP_TICKS);
    assert_eq!(clamp_sleep_ticks(u32::MAX), MAX_SLEEP_TICKS);
    assert_eq!(ticks_to_ms(Tick::MAX), u32::MAX);
}

#[test]
fn deadline_arithmetic_wraps_modulo_u32() {
    let now = 0xFFFF_FFF0;
    let deadline = deadline_after(now, 0x20);
    assert_eq!(deadline, 0x10);

    assert!(!has_reached(now, deadline));
    assert!(!has_reached(0x0000_000F, deadline));
    assert!(has_reached(0x0000_0010, deadline));
    assert!(has_reached(0x0000_0011, deadline));
}

#[test]
fn deadline_exactly_at_current_tick_is_reached() {
    assert!(has_reached(100, 100));
    assert!(!has_reached(99, 100));
    assert!(has_reached(0, 0));
}

#[test]
fn max_sleep_boundary_and_half_range_edges() {
    assert_eq!(MAX_SLEEP_TICKS, i32::MAX as u32);
    assert_eq!(MAX_SLEEP_TICKS, 0x7FFF_FFFF);
    assert_eq!(clamp_sleep_ticks(MAX_SLEEP_TICKS), MAX_SLEEP_TICKS);
    assert_eq!(clamp_sleep_ticks(MAX_SLEEP_TICKS + 1), MAX_SLEEP_TICKS);
    // 2^31 ticks is the first value that would break signed-difference
    // deadline ordering if it were not clamped.
    assert_eq!(clamp_sleep_ticks(1u32 << 31), MAX_SLEEP_TICKS);
    assert_eq!(clamp_sleep_ticks(u32::MAX), MAX_SLEEP_TICKS);

    let now = 0x8000_0000;
    let deadline = deadline_after(now, MAX_SLEEP_TICKS);
    assert_eq!(deadline, 0xFFFF_FFFF);
    assert!(!has_reached(now, deadline));
    assert!(!has_reached(deadline.wrapping_sub(1), deadline));
    assert!(has_reached(deadline, deadline));
    assert!(has_reached(deadline.wrapping_add(1), deadline));
    assert!(has_reached(0, deadline));
}

#[test]
fn sleep_request_at_2_31_ticks_is_clamped_to_max_sleep() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut task = SleepThenLog {
        ticks: 1u32 << 31,
        log: Rc::clone(&log),
        sleeping: false,
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let start = 0xFFFF_FFF0;
    let clock = SimClock::new(start);
    let signals = IrqSignal::<1>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |deadline| {
        clock_for_wait.set(deadline.expect("a sleeping task has a deadline"));
    });

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Sleeping));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    let expected = start.wrapping_add(MAX_SLEEP_TICKS);
    assert_eq!(expected, 0x7FFF_FFEF);
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(&*log.borrow(), &[start, expected]);
    assert_eq!(platform.wait_deadlines(), vec![Some(expected)]);
}

#[test]
fn sleep_expires_correctly_across_tick_counter_wraparound() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut task = SleepThenLog {
        ticks: 0x20,
        log: Rc::clone(&log),
        sleeping: false,
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let start = 0xFFFF_FFF0;
    let clock = SimClock::new(start);
    let signals = IrqSignal::<1>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |_| clock_for_wait.advance(1));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Sleeping));

    // The deadline is 0x0000_0010. The executor must idle for 32 ticks and
    // resume the task at that wrapped tick, not 2^32 ticks later.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(&*log.borrow(), &[start, 0x0000_0010]);
    assert_eq!(platform.wait_count(), 0x20);
    assert_eq!(clock.now(), 0x0000_0010);
    assert_eq!(platform.wait_deadlines(), vec![Some(0x0000_0010); 0x20]);
}

#[test]
fn sleep_longer_than_max_is_clamped_and_does_not_wake_immediately() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut task = SleepThenLog {
        ticks: u32::MAX,
        log: Rc::clone(&log),
        sleeping: false,
    };
    let mut executor = Executor::<1>::new();
    let id = executor.register(&mut task).unwrap();

    let start = 100;
    let clock = SimClock::new(start);
    let signals = IrqSignal::<1>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    // Jump straight to whatever deadline the executor reports. If the
    // scheduler armed an out-of-range deadline, the task would wake at the
    // wrong tick and the assertion below would fail.
    platform.set_on_wait(move |deadline| {
        clock_for_wait.set(deadline.expect("a sleeping task has a deadline"));
    });

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    assert_eq!(executor.task_state(id), Some(TaskState::Sleeping));
    assert_eq!(clock.now(), start);

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(id)
    );
    let expected = start.wrapping_add(MAX_SLEEP_TICKS);
    assert_eq!(executor.task_state(id), Some(TaskState::Completed));
    assert_eq!(&*log.borrow(), &[start, expected]);
    assert_eq!(platform.wait_deadlines(), vec![Some(expected)]);
}

#[test]
fn mixed_long_and_short_sleeps_wake_in_deadline_order() {
    struct NamedSleep {
        name: &'static str,
        ticks: u32,
        log: Rc<RefCell<Vec<(&'static str, Tick)>>>,
        sleeping: bool,
    }

    impl Task for NamedSleep {
        fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
            self.log.borrow_mut().push((self.name, ctx.now()));
            if self.sleeping {
                TaskAction::Complete
            } else {
                self.sleeping = true;
                TaskAction::Sleep { ticks: self.ticks }
            }
        }
    }

    let log = Rc::new(RefCell::new(Vec::new()));
    let mut long = NamedSleep {
        name: "long",
        ticks: u32::MAX,
        log: Rc::clone(&log),
        sleeping: false,
    };
    let mut short = NamedSleep {
        name: "short",
        ticks: 5,
        log: Rc::clone(&log),
        sleeping: false,
    };
    let mut executor = Executor::<2>::new();
    let long_id = executor.register(&mut long).unwrap();
    let short_id = executor.register(&mut short).unwrap();

    let start = 100;
    let clock = SimClock::new(start);
    let signals = IrqSignal::<2>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |_| clock_for_wait.advance(1));

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(long_id)
    );
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(short_id)
    );
    assert_eq!(executor.task_state(long_id), Some(TaskState::Sleeping));
    assert_eq!(executor.task_state(short_id), Some(TaskState::Sleeping));

    // Only the short sleep expires first; the idle wait reports its deadline.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(short_id)
    );
    assert_eq!(executor.task_state(short_id), Some(TaskState::Completed));
    assert_eq!(executor.task_state(long_id), Some(TaskState::Sleeping));
    assert_eq!(platform.wait_count(), 5);
    assert_eq!(platform.wait_deadlines(), vec![Some(start + 5); 5]);

    // Jump to the clamped long deadline and verify the long sleeper wakes
    // exactly there, not immediately and not 2^32 ticks later.
    let long_deadline = start.wrapping_add(MAX_SLEEP_TICKS);
    clock.set(long_deadline);
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(long_id)
    );
    assert_eq!(executor.task_state(long_id), Some(TaskState::Completed));
    assert_eq!(
        &*log.borrow(),
        &[
            ("long", start),
            ("short", start),
            ("short", start + 5),
            ("long", long_deadline)
        ]
    );
}
