//! Integration tests for runtime diagnostics snapshots, fault codes, and the
//! self-test framework through the public kernel API.

mod common;

use std::sync::Mutex;

use common::{SimClock, TestPlatform};
use kernel::diag::{ErrorCode, FaultCode, KernelError, DIAGNOSTICS};
use kernel::selftest::{self, SystemStatus, KERNEL_CASES};
use kernel::{Executor, IrqSignal, StepOutcome, Task, TaskAction, TaskContext, TaskId, TaskState};

/// Serializes tests that touch the process-wide `DIAGNOSTICS` block.
static DIAG_LOCK: Mutex<()> = Mutex::new(());

struct SleepOnce {
    slept: bool,
}

impl Task for SleepOnce {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        if self.slept {
            let _ = ctx.now();
            TaskAction::Complete
        } else {
            self.slept = true;
            TaskAction::Sleep { ticks: 3 }
        }
    }
}

struct WaitOnce {
    polls: u32,
}

impl Task for WaitOnce {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        self.polls += 1;
        if ctx.take_notification() {
            TaskAction::Complete
        } else {
            TaskAction::WaitNotification
        }
    }
}

#[test]
fn diagnostics_and_selftests_are_consistent_and_snapshots_are_read_only() {
    let _guard = DIAG_LOCK.lock().unwrap();

    // Run the real kernel self-tests through the public runner and check both
    // the report and the summary stored in diagnostics.
    let mut output = String::new();
    let report = selftest::run(KERNEL_CASES.iter().copied(), &mut output);
    assert!(report.ready(), "{output}");
    assert_eq!(report.status(), SystemStatus::Ready);
    assert_eq!(report.passed(), KERNEL_CASES.len() as u32);
    assert_eq!(report.failed(), 0);
    assert_eq!(report.skipped(), 0);
    assert!(output.contains("Tests Passed"));
    assert!(output.contains("Tests Failed"));
    assert!(output.contains("System Status: READY"));

    // Self-tests used scratch executors; clear activity counters while keeping
    // the stored self-test summary.
    DIAGNOSTICS.reset_runtime_counters();
    let baseline = DIAGNOSTICS.snapshot();
    assert_eq!(baseline.scheduler_steps, 0);
    assert_eq!(baseline.task_polls, 0);
    assert_eq!(baseline.idle_waits, 0);
    assert_eq!(baseline.timer_ticks, 0);
    assert_eq!(baseline.uptime_ticks, 0);
    assert_eq!(baseline.task_count, 0);
    assert_eq!(baseline.pending_notifications, 0);
    assert_eq!(baseline.error_count, 0);
    assert_eq!(baseline.last_fault_code, None);
    assert_eq!(baseline.selftest_passed, KERNEL_CASES.len() as u32);
    assert_eq!(baseline.selftest_failed, 0);
    assert_eq!(baseline.selftest_skipped, 0);
    assert_eq!(
        baseline.selftest.passed, baseline.selftest_passed,
        "flat and grouped self-test summaries must agree"
    );

    let mut sleeper = SleepOnce { slept: false };
    let mut waiter = WaitOnce { polls: 0 };
    let mut executor = Executor::<2>::new();
    let sleep_id = executor.register(&mut sleeper).unwrap();
    let wait_id = executor.register(&mut waiter).unwrap();
    assert_eq!(sleep_id, TaskId::from_index(0));
    assert_eq!(wait_id, TaskId::from_index(1));

    let clock = SimClock::new(0);
    let signals = IrqSignal::<2>::new();
    let platform = TestPlatform::new();
    let clock_for_wait = clock.clone();
    platform.set_on_wait(move |_| clock_for_wait.advance(1));

    // First poll: task 0 asks to sleep for 3 ticks.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(sleep_id)
    );
    let after_sleep_arm = DIAGNOSTICS.snapshot();
    assert_eq!(after_sleep_arm.task_count, 2);
    assert_eq!(after_sleep_arm.task_state(0), Some(TaskState::Sleeping));
    assert_eq!(after_sleep_arm.task_state(1), Some(TaskState::Ready));
    assert_eq!(after_sleep_arm.scheduler_steps, 1);
    assert_eq!(after_sleep_arm.task_polls, 1);
    assert_eq!(after_sleep_arm.idle_waits, 0);
    assert_eq!(after_sleep_arm.timer_ticks, 0);
    assert_eq!(after_sleep_arm.uptime_ticks, 0);
    assert_eq!(after_sleep_arm.pending_notifications, 0);
    assert_eq!(after_sleep_arm.error_count, 0);
    assert_eq!(after_sleep_arm.last_fault_code, None);

    // Taking snapshots must not alter the scheduler or diagnostic counters.
    let snapshot_again = DIAGNOSTICS.snapshot();
    assert_eq!(after_sleep_arm, snapshot_again);
    assert_eq!(executor.task_state(sleep_id), Some(TaskState::Sleeping));
    assert_eq!(executor.task_state(wait_id), Some(TaskState::Ready));

    // Second poll: task 1 blocks waiting for a notification.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(wait_id)
    );
    let after_wait = DIAGNOSTICS.snapshot();
    assert_eq!(after_wait.task_state(0), Some(TaskState::Sleeping));
    assert_eq!(after_wait.task_state(1), Some(TaskState::Waiting));
    assert_eq!(after_wait.scheduler_steps, 2);
    assert_eq!(after_wait.task_polls, 2);
    assert_eq!(after_wait.idle_waits, 0);

    // Third poll: idle through ticks 1, 2, 3, then task 0 completes.
    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(sleep_id)
    );
    let after_wake = DIAGNOSTICS.snapshot();
    assert_eq!(after_wake.task_state(0), Some(TaskState::Completed));
    assert_eq!(after_wake.task_state(1), Some(TaskState::Waiting));
    assert_eq!(after_wake.scheduler_steps, 3);
    assert_eq!(after_wake.task_polls, 3);
    assert_eq!(after_wake.idle_waits, 3);
    assert_eq!(after_wake.timer_ticks, 3);
    assert_eq!(after_wake.uptime_ticks, 3);

    // A notification from thread context becomes a pending notification in the
    // snapshot and wakes the waiting task on its next poll.
    assert!(executor.notify(&platform, wait_id));
    let after_notify = DIAGNOSTICS.snapshot();
    assert_eq!(after_notify.task_state(1), Some(TaskState::Ready));
    assert_eq!(after_notify.pending_notifications, 1);
    assert_eq!(after_notify.notifications_delivered, 1);
    assert_eq!(executor.task_state(wait_id), Some(TaskState::Ready));
    assert_eq!(DIAGNOSTICS.snapshot(), after_notify);

    assert_eq!(
        executor.step(&platform, &clock, &signals),
        StepOutcome::Ran(wait_id)
    );
    let after_consume = DIAGNOSTICS.snapshot();
    assert_eq!(after_consume.task_state(1), Some(TaskState::Completed));
    assert_eq!(after_consume.pending_notifications, 0);
    assert_eq!(after_consume.scheduler_steps, 4);
    assert_eq!(after_consume.task_polls, 4);
    assert_eq!(after_consume.error_count, 0);

    // Fatal faults are classified and retained; recoverable errors do not
    // overwrite the last fatal fault code.
    DIAGNOSTICS.record_error(KernelError::new(ErrorCode::TimerNotRunning, 0x11));
    let after_fatal = DIAGNOSTICS.snapshot();
    assert_eq!(after_fatal.error_count, 1);
    assert_eq!(after_fatal.last_fault_code, Some(FaultCode::TimerFailure));
    assert_eq!(
        after_fatal.last_fault,
        Some(KernelError::new(ErrorCode::TimerNotRunning, 0x11))
    );

    DIAGNOSTICS.record_error(KernelError::new(ErrorCode::TaskCapacityFull, 2));
    let after_recoverable = DIAGNOSTICS.snapshot();
    assert_eq!(after_recoverable.error_count, 2);
    assert_eq!(
        after_recoverable.last_error,
        Some(KernelError::new(ErrorCode::TaskCapacityFull, 2))
    );
    assert_eq!(
        after_recoverable.last_fault_code,
        Some(FaultCode::TimerFailure)
    );

    DIAGNOSTICS.record_fault(KernelError::new(ErrorCode::FaultUsage, 0x2000_0000));
    let after_exception = DIAGNOSTICS.snapshot();
    assert_eq!(after_exception.error_count, 3);
    assert_eq!(after_exception.last_fault_code, Some(FaultCode::HardFault));
    assert_eq!(
        after_exception.last_fault,
        Some(KernelError::new(ErrorCode::FaultUsage, 0x2000_0000))
    );
    assert_eq!(
        FaultCode::from_error_code(ErrorCode::FaultUsage),
        Some(FaultCode::HardFault)
    );

    // The stored self-test summary survives both runtime counter resets and
    // later errors/faults.
    assert_eq!(
        after_exception.selftest, baseline.selftest,
        "runtime diagnostics must preserve the stored self-test summary"
    );
}
