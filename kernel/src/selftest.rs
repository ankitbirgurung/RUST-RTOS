//! Fixed-capacity self-test framework and hardware-independent kernel tests.
//!
//! Firmware assembles a list of [`SelfTestCase`] values, runs them with
//! [`SelfTestRunner`] (or the [`run`] convenience function), and only reports
//! `System Status: READY` when every required test passes. The framework has no
//! heap: the report is a fixed-size array, and overflowing it is treated as a
//! failure rather than silently dropping tests.
//!
//! Self-tests are non-destructive: each case creates its own scratch executor,
//! clock, and platform rather than touching the application's live scheduler.
//! [`KERNEL_CASES`] contains real kernel tests (registration, round-robin
//! scheduling, notifications, sleep semantics, deadline clamping) that run on
//! every target. Platform crates add tests for their own timer, interrupt, and
//! console hardware.

use core::fmt::{self, Write};

use crate::diag::{ErrorCode, SelfTestSummary, DIAGNOSTICS};

/// Maximum number of test results stored in one [`SelfTestReport`].
pub const MAX_SELFTESTS: usize = 16;

/// Stable identifier for a self-test case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SelfTestId(&'static str);

impl SelfTestId {
    /// Creates a test identifier from a stable name.
    pub const fn new(name: &'static str) -> Self {
        Self(name)
    }

    /// Returns the stable name.
    pub const fn as_str(self) -> &'static str {
        self.0
    }

    /// Returns the stable name.
    pub const fn name(self) -> &'static str {
        self.0
    }

    /// Kernel: empty executor reports `NoTasks` without idling.
    pub const KERNEL_EMPTY_EXECUTOR: Self = Self::new("kernel.empty_executor");
    /// Kernel: registration, lifecycle, completion, and capacity.
    pub const KERNEL_TASK_LIFECYCLE: Self = Self::new("kernel.task_lifecycle");
    /// Kernel: deterministic round-robin order.
    pub const KERNEL_ROUND_ROBIN: Self = Self::new("kernel.round_robin");
    /// Kernel: interrupt mailbox and notification semantics.
    pub const KERNEL_NOTIFICATIONS: Self = Self::new("kernel.notifications");
    /// Kernel: zero-tick sleep and pending notification across sleep.
    pub const KERNEL_SLEEP_SEMANTICS: Self = Self::new("kernel.sleep_semantics");
    /// Kernel: sleep clamping to `MAX_SLEEP_TICKS`.
    pub const KERNEL_SLEEP_CLAMP: Self = Self::new("kernel.sleep_clamp");
}

impl fmt::Display for SelfTestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// Result returned by one self-test function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestOutcome {
    /// The component behaved as required.
    Passed,
    /// The component did not behave as required.
    Failed {
        /// Structured error code describing the failed requirement.
        code: ErrorCode,
        /// Additional detail (observed value, stage, or address).
        detail: u32,
    },
    /// The test could not run on this target. Skipped tests are never counted
    /// as passed, and skipping a required test prevents `READY`.
    Skipped,
}

impl TestOutcome {
    /// Returns a passing outcome.
    pub const fn pass() -> Self {
        Self::Passed
    }

    /// Returns a failing outcome.
    pub const fn fail(code: ErrorCode, detail: u32) -> Self {
        Self::Failed { code, detail }
    }

    /// Returns `Passed` when `condition` is true, otherwise `Failed`.
    pub const fn check(condition: bool, code: ErrorCode, detail: u32) -> Self {
        if condition {
            Self::Passed
        } else {
            Self::Failed { code, detail }
        }
    }

    /// Returns a skipped outcome.
    pub const fn skip() -> Self {
        Self::Skipped
    }
}

/// Function executed by the self-test runner.
pub type SelfTestFn = fn() -> TestOutcome;

/// One named self-test case.
#[derive(Clone, Copy)]
pub struct SelfTestCase {
    /// Stable test identifier printed in the report.
    pub id: SelfTestId,
    /// Test function.
    pub run: SelfTestFn,
    /// Whether a failure or skip prevents `System Status: READY`.
    pub required: bool,
}

impl SelfTestCase {
    /// Creates a required test case.
    pub const fn new(id: SelfTestId, run: SelfTestFn) -> Self {
        Self {
            id,
            run,
            required: true,
        }
    }

    /// Creates an optional test case. Failures are still reported and still
    /// prevent `READY`; only a skip is tolerated.
    pub const fn optional(id: SelfTestId, run: SelfTestFn) -> Self {
        Self {
            id,
            run,
            required: false,
        }
    }

    /// Returns the stable test name.
    pub const fn name(&self) -> &'static str {
        self.id.as_str()
    }
}

/// Outcome status stored in the report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelfTestStatus {
    /// Passed.
    Passed,
    /// Failed.
    Failed,
    /// Skipped.
    Skipped,
}

/// Backwards-compatible alias for [`SelfTestStatus`].
pub type TestStatus = SelfTestStatus;

/// One recorded self-test result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelfTestResult {
    /// Stable test identifier.
    pub id: SelfTestId,
    /// Outcome status.
    pub status: SelfTestStatus,
    /// Whether the test was required.
    pub required: bool,
    /// Error code for a failure, or [`ErrorCode::None`].
    pub code: ErrorCode,
    /// Failure detail.
    pub detail: u32,
}

impl SelfTestResult {
    /// Returns the stable test name.
    pub const fn name(&self) -> &'static str {
        self.id.as_str()
    }
}

/// Backwards-compatible alias for [`SelfTestResult`].
pub type TestRecord = SelfTestResult;

/// Overall system status derived from a self-test report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemStatus {
    /// Every required test passed and no test failed.
    Ready,
    /// No tests ran, no test passed, or a required test was skipped.
    Degraded,
    /// At least one test failed or the report overflowed.
    Fault,
}

impl SystemStatus {
    /// Returns the status text printed in reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "READY",
            Self::Degraded => "DEGRADED",
            Self::Fault => "FAULT",
        }
    }

    /// Returns `true` only for [`SystemStatus::Ready`].
    pub const fn is_ready(self) -> bool {
        matches!(self, Self::Ready)
    }
}

/// Fixed-capacity collection of self-test results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelfTestReport {
    entries: [Option<SelfTestResult>; MAX_SELFTESTS],
    len: usize,
    overflow: bool,
    passed: u32,
    failed: u32,
    skipped: u32,
    failed_mask: u32,
    required_skipped: bool,
}

impl SelfTestReport {
    /// Creates an empty report.
    pub const fn new() -> Self {
        Self {
            entries: [None; MAX_SELFTESTS],
            len: 0,
            overflow: false,
            passed: 0,
            failed: 0,
            skipped: 0,
            failed_mask: 0,
            required_skipped: false,
        }
    }

    fn push(&mut self, result: SelfTestResult) {
        match result.status {
            SelfTestStatus::Passed => self.passed += 1,
            SelfTestStatus::Failed => self.failed += 1,
            SelfTestStatus::Skipped => {
                self.skipped += 1;
                if result.required {
                    self.required_skipped = true;
                }
            }
        }

        if self.len == MAX_SELFTESTS {
            // A test that cannot be recorded is counted as a failure so a
            // truncated report can never look like a clean pass.
            self.overflow = true;
            self.failed += 1;
            return;
        }

        if result.status == SelfTestStatus::Failed && self.len < 32 {
            self.failed_mask |= 1 << self.len;
        }
        self.entries[self.len] = Some(result);
        self.len += 1;
    }

    /// Records a passing test.
    pub fn record_pass(&mut self, id: SelfTestId, required: bool) {
        self.push(SelfTestResult {
            id,
            status: SelfTestStatus::Passed,
            required,
            code: ErrorCode::None,
            detail: 0,
        });
    }

    /// Records a failing test.
    pub fn record_fail(&mut self, id: SelfTestId, required: bool, code: ErrorCode, detail: u32) {
        self.push(SelfTestResult {
            id,
            status: SelfTestStatus::Failed,
            required,
            code,
            detail,
        });
    }

    /// Records a skipped test.
    pub fn record_skip(&mut self, id: SelfTestId, required: bool) {
        self.push(SelfTestResult {
            id,
            status: SelfTestStatus::Skipped,
            required,
            code: ErrorCode::None,
            detail: 0,
        });
    }

    /// Number of tests that passed.
    pub fn passed(&self) -> u32 {
        self.passed
    }

    /// Number of tests that failed. Includes tests dropped because the report
    /// was full.
    pub fn failed(&self) -> u32 {
        self.failed
    }

    /// Number of tests that were skipped.
    pub fn skipped(&self) -> u32 {
        self.skipped
    }

    /// Bit mask with bit `i` set when recorded test `i` failed.
    pub fn failed_mask(&self) -> u32 {
        self.failed_mask
    }

    /// Whether more results were produced than the report could store.
    pub fn overflowed(&self) -> bool {
        self.overflow
    }

    /// Number of recorded entries (at most [`MAX_SELFTESTS`]).
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether no result has been recorded.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns recorded entry `index`, if any.
    pub fn record(&self, index: usize) -> Option<SelfTestResult> {
        self.entries.get(index).copied().flatten()
    }

    /// Iterates over recorded results in execution order.
    pub fn iter(&self) -> impl Iterator<Item = &SelfTestResult> {
        self.entries.iter().filter_map(|entry| entry.as_ref())
    }

    /// Returns the summary stored in runtime diagnostics.
    pub fn summary(&self) -> SelfTestSummary {
        SelfTestSummary {
            passed: self.passed,
            failed: self.failed,
            skipped: self.skipped,
            failed_mask: self.failed_mask,
        }
    }

    /// Returns the overall system status.
    ///
    /// A failure or report overflow is [`SystemStatus::Fault`]. An empty
    /// report, a report with no passing tests, or a skipped required test is
    /// [`SystemStatus::Degraded`]. Only a non-empty report with no failures,
    /// no overflow, at least one pass, and no skipped required test is
    /// [`SystemStatus::Ready`].
    pub fn status(&self) -> SystemStatus {
        if self.failed > 0 || self.overflow {
            SystemStatus::Fault
        } else if self.is_empty() || self.passed == 0 || self.required_skipped {
            SystemStatus::Degraded
        } else {
            SystemStatus::Ready
        }
    }

    /// Returns whether the system may report `READY`.
    pub fn ready(&self) -> bool {
        self.status().is_ready()
    }
}

impl Default for SelfTestReport {
    fn default() -> Self {
        Self::new()
    }
}

/// Runs self-test cases, builds a report, prints each result, and stores the
/// summary in [`DIAGNOSTICS`].
///
/// The runner owns only its report. Tests receive no executor or scheduler
/// handle from the runner, so a self-test case cannot mutate live application
/// scheduling state through it.
pub struct SelfTestRunner {
    report: SelfTestReport,
}

impl SelfTestRunner {
    /// Creates an empty runner.
    pub const fn new() -> Self {
        Self {
            report: SelfTestReport::new(),
        }
    }

    /// Returns the report accumulated so far.
    pub fn report(&self) -> &SelfTestReport {
        &self.report
    }

    /// Consumes the runner and returns its report.
    pub fn into_report(self) -> SelfTestReport {
        self.report
    }

    /// Runs one case and records/prints its outcome.
    pub fn run_case<W: Write + ?Sized>(&mut self, case: &SelfTestCase, console: &mut W) {
        match (case.run)() {
            TestOutcome::Passed => {
                self.report.record_pass(case.id, case.required);
                let _ = writeln!(console, "[PASS] {}", case.name());
            }
            TestOutcome::Failed { code, detail } => {
                self.report
                    .record_fail(case.id, case.required, code, detail);
                let _ = writeln!(
                    console,
                    "[FAIL] {} ({:?}, code 0x{:04X}, detail 0x{:08X})",
                    case.name(),
                    code,
                    code.as_u16(),
                    detail
                );
            }
            TestOutcome::Skipped => {
                self.report.record_skip(case.id, case.required);
                let _ = writeln!(console, "[SKIP] {}", case.name());
            }
        }
    }

    /// Runs `cases` in order, prints each result and the summary, and updates
    /// [`DIAGNOSTICS`].
    ///
    /// The summary is stored so runtime diagnostics can report it later. Tests
    /// should not assume any output from a failed test beyond the single
    /// `[FAIL]` line produced here.
    pub fn run<I, W>(&mut self, cases: I, console: &mut W) -> SelfTestReport
    where
        I: IntoIterator<Item = SelfTestCase>,
        W: Write + ?Sized,
    {
        self.report = SelfTestReport::new();
        let _ = writeln!(console, "SELF-TESTS");

        for case in cases {
            self.run_case(&case, console);
        }

        if self.report.overflowed() {
            let _ = writeln!(
                console,
                "[FAIL] self-test report capacity exceeded (max {})",
                MAX_SELFTESTS
            );
        }
        let _ = write_summary(&self.report, console);

        DIAGNOSTICS.set_selftest_summary(
            self.report.passed(),
            self.report.failed(),
            self.report.skipped(),
            self.report.failed_mask(),
        );
        self.report
    }
}

impl Default for SelfTestRunner {
    fn default() -> Self {
        Self::new()
    }
}

/// Convenience wrapper around [`SelfTestRunner::run`].
pub fn run<I, W>(cases: I, console: &mut W) -> SelfTestReport
where
    I: IntoIterator<Item = SelfTestCase>,
    W: Write + ?Sized,
{
    let mut runner = SelfTestRunner::new();
    runner.run(cases, console)
}

/// Writes the summary and `System Status` line for `report`.
pub fn write_summary<W: Write + ?Sized>(report: &SelfTestReport, console: &mut W) -> fmt::Result {
    writeln!(console, "Tests Passed : {}", report.passed())?;
    writeln!(console, "Tests Failed : {}", report.failed())?;
    writeln!(console, "Tests Skipped: {}", report.skipped())?;
    writeln!(console, "System Status: {}", report.status().as_str())
}

// ---------------------------------------------------------------------------
// Hardware-independent kernel self-tests
// ---------------------------------------------------------------------------

/// Real kernel self-tests that run on any target, including host and QEMU.
pub const KERNEL_CASES: &[SelfTestCase] = &[
    SelfTestCase::new(SelfTestId::KERNEL_EMPTY_EXECUTOR, kernel_empty_executor),
    SelfTestCase::new(SelfTestId::KERNEL_TASK_LIFECYCLE, kernel_task_lifecycle),
    SelfTestCase::new(SelfTestId::KERNEL_ROUND_ROBIN, kernel_round_robin),
    SelfTestCase::new(SelfTestId::KERNEL_NOTIFICATIONS, kernel_notifications),
    SelfTestCase::new(SelfTestId::KERNEL_SLEEP_SEMANTICS, kernel_sleep_semantics),
    SelfTestCase::new(SelfTestId::KERNEL_SLEEP_CLAMP, kernel_sleep_clamp),
];

use core::cell::Cell;

use crate::executor::{Executor, StepOutcome};
use crate::notification::IrqSignal;
use crate::platform::Platform;
use crate::task::{Task, TaskAction, TaskContext, TaskId, TaskState};
use crate::time::{Clock, Tick, MAX_SLEEP_TICKS};

struct LocalClock {
    now: Cell<Tick>,
}

impl LocalClock {
    const fn new(now: Tick) -> Self {
        Self {
            now: Cell::new(now),
        }
    }

    fn advance(&self, ticks: u32) {
        self.now.set(self.now.get().wrapping_add(ticks));
    }

    fn set(&self, now: Tick) {
        self.now.set(now);
    }
}

impl Clock for LocalClock {
    fn now(&self) -> Tick {
        self.now.get()
    }
}

/// Deterministic platform for kernel self-tests. An idle wait acts like a
/// one-shot timer: if the executor reports a deadline, time jumps to it;
/// otherwise time advances by one tick.
struct LocalPlatform<'a> {
    clock: &'a LocalClock,
    waits: Cell<u32>,
}

impl<'a> LocalPlatform<'a> {
    fn new(clock: &'a LocalClock) -> Self {
        Self {
            clock,
            waits: Cell::new(0),
        }
    }

    fn waits(&self) -> u32 {
        self.waits.get()
    }
}

impl Platform for LocalPlatform<'_> {
    fn critical_section<R, F: FnOnce() -> R>(&self, f: F) -> R {
        f()
    }

    fn wait_for_interrupt(&self, next_deadline: Option<Tick>) {
        self.waits.set(self.waits.get() + 1);
        match next_deadline {
            Some(deadline) => self.clock.set(deadline),
            None => self.clock.advance(1),
        }
    }
}

fn kernel_empty_executor() -> TestOutcome {
    let mut executor = Executor::<2>::new();
    let clock = LocalClock::new(0);
    let platform = LocalPlatform::new(&clock);
    let signals = IrqSignal::<2>::new();

    if executor.step(&platform, &clock, &signals) != StepOutcome::NoTasks {
        return TestOutcome::fail(ErrorCode::SchedulerInvalidState, 0);
    }
    if executor.task_state(TaskId::from_index(0)).is_some() {
        return TestOutcome::fail(ErrorCode::SchedulerInvalidState, 1);
    }
    if platform.waits() != 0 {
        return TestOutcome::fail(ErrorCode::SchedulerInvalidState, 2);
    }
    TestOutcome::Passed
}

struct CountingTask<'a> {
    polls: &'a Cell<u32>,
    complete_on_second: bool,
}

impl Task for CountingTask<'_> {
    fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
        let count = self.polls.get() + 1;
        self.polls.set(count);
        if self.complete_on_second && count >= 2 {
            TaskAction::Complete
        } else {
            TaskAction::Yield
        }
    }
}

fn kernel_task_lifecycle() -> TestOutcome {
    let first_polls = Cell::new(0);
    let second_polls = Cell::new(0);
    let mut first = CountingTask {
        polls: &first_polls,
        complete_on_second: true,
    };
    let mut second = CountingTask {
        polls: &second_polls,
        complete_on_second: true,
    };
    let mut replacement_one = CountingTask {
        polls: &first_polls,
        complete_on_second: false,
    };
    let mut replacement_two = CountingTask {
        polls: &first_polls,
        complete_on_second: false,
    };

    let mut executor = Executor::<2>::new();
    let Ok(first_id) = executor.register(&mut first) else {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 0);
    };
    let Ok(second_id) = executor.register(&mut second) else {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 1);
    };
    if first_id.index() != 0 || second_id.index() != 1 {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 0);
    }
    if executor.register(&mut replacement_one).is_ok() {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 2);
    }
    if executor.task_state(first_id) != Some(TaskState::Ready)
        || executor.task_state(second_id) != Some(TaskState::Ready)
    {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 1);
    }

    let clock = LocalClock::new(0);
    let platform = LocalPlatform::new(&clock);
    let signals = IrqSignal::<2>::new();

    let outcomes = [
        executor.step(&platform, &clock, &signals),
        executor.step(&platform, &clock, &signals),
        executor.step(&platform, &clock, &signals),
        executor.step(&platform, &clock, &signals),
    ];
    let expected = [
        StepOutcome::Ran(first_id),
        StepOutcome::Ran(second_id),
        StepOutcome::Ran(first_id),
        StepOutcome::Ran(second_id),
    ];
    for (index, (actual, expected)) in outcomes.iter().zip(expected.iter()).enumerate() {
        if actual != expected {
            return TestOutcome::fail(ErrorCode::InvalidTaskState, 10 + index as u32);
        }
    }
    if executor.task_state(first_id) != Some(TaskState::Completed) {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 2);
    }
    if executor.step(&platform, &clock, &signals) != StepOutcome::AllComplete {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 3);
    }
    // Completed slots are never reclaimed.
    if executor.register(&mut replacement_two).is_ok() {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 3);
    }
    if first_polls.get() != 2 || second_polls.get() != 2 {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 4);
    }
    TestOutcome::Passed
}

struct OrderLog {
    entries: Cell<[u8; 8]>,
    len: Cell<usize>,
}

impl OrderLog {
    const fn new() -> Self {
        Self {
            entries: Cell::new([0; 8]),
            len: Cell::new(0),
        }
    }

    fn push(&self, value: u8) {
        let index = self.len.get();
        if index < 8 {
            let mut entries = self.entries.get();
            entries[index] = value;
            self.entries.set(entries);
            self.len.set(index + 1);
        }
    }
}

struct OrderTask<'a> {
    id: u8,
    log: &'a OrderLog,
}

impl Task for OrderTask<'_> {
    fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
        self.log.push(self.id);
        TaskAction::Yield
    }
}

fn kernel_round_robin() -> TestOutcome {
    let log = OrderLog::new();
    let mut a = OrderTask { id: 0, log: &log };
    let mut b = OrderTask { id: 1, log: &log };
    let mut c = OrderTask { id: 2, log: &log };
    let mut executor = Executor::<3>::new();
    let Ok(a_id) = executor.register(&mut a) else {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 0);
    };
    let Ok(b_id) = executor.register(&mut b) else {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 1);
    };
    let Ok(c_id) = executor.register(&mut c) else {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 2);
    };

    let clock = LocalClock::new(0);
    let platform = LocalPlatform::new(&clock);
    let signals = IrqSignal::<3>::new();
    let expected_ids = [a_id, b_id, c_id, a_id, b_id, c_id];
    for (index, expected) in expected_ids.iter().enumerate() {
        let outcome = executor.step(&platform, &clock, &signals);
        if outcome != StepOutcome::Ran(*expected) {
            return TestOutcome::fail(ErrorCode::SchedulerInvalidState, index as u32);
        }
    }

    let expected_order = [0u8, 1, 2, 0, 1, 2];
    let entries = log.entries.get();
    if log.len.get() != expected_order.len() || entries[..expected_order.len()] != expected_order {
        return TestOutcome::fail(ErrorCode::SchedulerInvalidState, 10);
    }
    if platform.waits() != 0 {
        return TestOutcome::fail(ErrorCode::SchedulerInvalidState, 11);
    }
    TestOutcome::Passed
}

struct WaitCountingTask<'a> {
    notifications: &'a Cell<u32>,
}

impl Task for WaitCountingTask<'_> {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        if ctx.take_notification() {
            self.notifications.set(self.notifications.get() + 1);
        }
        TaskAction::WaitNotification
    }
}

fn kernel_notifications() -> TestOutcome {
    let notifications = Cell::new(0);
    let mut task = WaitCountingTask {
        notifications: &notifications,
    };
    let mut executor = Executor::<2>::new();
    let Ok(id) = executor.register(&mut task) else {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 0);
    };

    let clock = LocalClock::new(0);
    let platform = LocalPlatform::new(&clock);
    let signals = IrqSignal::<2>::new();

    if executor.step(&platform, &clock, &signals) != StepOutcome::Ran(id)
        || executor.task_state(id) != Some(TaskState::Waiting)
    {
        return TestOutcome::fail(ErrorCode::NotificationNotDelivered, 0);
    }

    // Two mailbox posts coalesce into one delivered notification.
    if !signals.notify(id) || !signals.notify(id) {
        return TestOutcome::fail(ErrorCode::NotificationNotDelivered, 1);
    }
    if executor.step(&platform, &clock, &signals) != StepOutcome::Ran(id)
        || notifications.get() != 1
        || executor.task_state(id) != Some(TaskState::Waiting)
    {
        return TestOutcome::fail(ErrorCode::NotificationNotDelivered, 2);
    }

    // A thread-context notification wakes the waiting task once.
    if !executor.notify(&platform, id) || executor.task_state(id) != Some(TaskState::Ready) {
        return TestOutcome::fail(ErrorCode::NotificationNotDelivered, 3);
    }
    if executor.step(&platform, &clock, &signals) != StepOutcome::Ran(id)
        || notifications.get() != 2
        || executor.task_state(id) != Some(TaskState::Waiting)
    {
        return TestOutcome::fail(ErrorCode::NotificationNotDelivered, 4);
    }
    if executor.notify(&platform, TaskId::from_index(1)) {
        return TestOutcome::fail(ErrorCode::NotificationNotDelivered, 5);
    }
    TestOutcome::Passed
}

struct SleepSemanticsTask<'a> {
    phase: u8,
    wake_tick: &'a Cell<Tick>,
    saw_pending: &'a Cell<bool>,
    took_pending: &'a Cell<bool>,
}

impl Task for SleepSemanticsTask<'_> {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        match self.phase {
            0 => {
                self.phase = 1;
                // Zero-tick sleep must behave as a yield.
                TaskAction::Sleep { ticks: 0 }
            }
            1 => {
                self.phase = 2;
                TaskAction::Yield
            }
            2 => {
                self.phase = 3;
                // The task ignores the pending notification and asks to sleep.
                TaskAction::Sleep { ticks: 5 }
            }
            _ => {
                self.wake_tick.set(ctx.now());
                self.saw_pending.set(ctx.has_notification());
                self.took_pending.set(ctx.take_notification());
                TaskAction::Complete
            }
        }
    }
}

fn kernel_sleep_semantics() -> TestOutcome {
    let wake_tick = Cell::new(0);
    let saw_pending = Cell::new(false);
    let took_pending = Cell::new(false);
    let mut task = SleepSemanticsTask {
        phase: 0,
        wake_tick: &wake_tick,
        saw_pending: &saw_pending,
        took_pending: &took_pending,
    };
    let mut executor = Executor::<1>::new();
    let Ok(id) = executor.register(&mut task) else {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 0);
    };
    let clock = LocalClock::new(0);
    let platform = LocalPlatform::new(&clock);
    let signals = IrqSignal::<1>::new();

    // Sleep { ticks: 0 } -> Ready, not Sleeping.
    if executor.step(&platform, &clock, &signals) != StepOutcome::Ran(id)
        || executor.task_state(id) != Some(TaskState::Ready)
    {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 0);
    }
    // Yield -> Ready.
    if executor.step(&platform, &clock, &signals) != StepOutcome::Ran(id)
        || executor.task_state(id) != Some(TaskState::Ready)
    {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 1);
    }
    // Pending notification must not veto Sleep.
    if !executor.notify(&platform, id) {
        return TestOutcome::fail(ErrorCode::NotificationNotDelivered, 0);
    }
    if executor.step(&platform, &clock, &signals) != StepOutcome::Ran(id)
        || executor.task_state(id) != Some(TaskState::Sleeping)
    {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 2);
    }
    // The idle wait jumps to the deadline and the task runs with the
    // notification still pending.
    if executor.step(&platform, &clock, &signals) != StepOutcome::Ran(id)
        || executor.task_state(id) != Some(TaskState::Completed)
    {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 3);
    }
    if wake_tick.get() != 5 || platform.waits() != 1 {
        return TestOutcome::fail(ErrorCode::TimerTickTimeout, wake_tick.get());
    }
    if !saw_pending.get() || !took_pending.get() {
        return TestOutcome::fail(ErrorCode::NotificationNotDelivered, 1);
    }
    TestOutcome::Passed
}

struct ClampSleepTask<'a> {
    wake_tick: &'a Cell<Tick>,
    slept: bool,
}

impl Task for ClampSleepTask<'_> {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        if self.slept {
            self.wake_tick.set(ctx.now());
            TaskAction::Complete
        } else {
            self.slept = true;
            TaskAction::Sleep { ticks: u32::MAX }
        }
    }
}

fn kernel_sleep_clamp() -> TestOutcome {
    let start = 10;
    let wake_tick = Cell::new(0);
    let mut task = ClampSleepTask {
        wake_tick: &wake_tick,
        slept: false,
    };
    let mut executor = Executor::<1>::new();
    let Ok(id) = executor.register(&mut task) else {
        return TestOutcome::fail(ErrorCode::TaskCapacityFull, 0);
    };
    let clock = LocalClock::new(start);
    let platform = LocalPlatform::new(&clock);
    let signals = IrqSignal::<1>::new();

    if executor.step(&platform, &clock, &signals) != StepOutcome::Ran(id)
        || executor.task_state(id) != Some(TaskState::Sleeping)
    {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 0);
    }
    if executor.step(&platform, &clock, &signals) != StepOutcome::Ran(id)
        || executor.task_state(id) != Some(TaskState::Completed)
    {
        return TestOutcome::fail(ErrorCode::InvalidTaskState, 1);
    }
    let expected = start.wrapping_add(MAX_SLEEP_TICKS);
    if wake_tick.get() != expected || clock.now() != expected {
        return TestOutcome::fail(ErrorCode::TimerTickTimeout, wake_tick.get());
    }
    if platform.waits() != 1 {
        return TestOutcome::fail(ErrorCode::TimerTickTimeout, platform.waits());
    }
    TestOutcome::Passed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass() -> TestOutcome {
        TestOutcome::Passed
    }

    fn fail() -> TestOutcome {
        TestOutcome::fail(ErrorCode::TimerNotRunning, 0x1234)
    }

    fn skip() -> TestOutcome {
        TestOutcome::Skipped
    }

    #[test]
    fn report_tracks_counts_and_ready_state() {
        let mut report = SelfTestReport::new();
        assert!(report.is_empty());
        assert!(!report.ready());
        assert_eq!(report.status(), SystemStatus::Degraded);

        let a = SelfTestId::new("a");
        let b = SelfTestId::new("b");
        let c = SelfTestId::new("c");
        report.record_pass(a, true);
        report.record_pass(b, true);
        assert_eq!(report.passed(), 2);
        assert_eq!(report.failed(), 0);
        assert_eq!(report.skipped(), 0);
        assert!(report.ready());
        assert_eq!(report.status(), SystemStatus::Ready);
        assert_eq!(report.len(), 2);
        assert_eq!(report.record(0).unwrap().name(), "a");
        assert_eq!(report.record(1).unwrap().status, SelfTestStatus::Passed);
        assert!(report.record(2).is_none());
        assert_eq!(report.iter().count(), 2);
        assert_eq!(
            report.summary(),
            SelfTestSummary {
                passed: 2,
                failed: 0,
                skipped: 0,
                failed_mask: 0,
            }
        );

        report.record_fail(c, true, ErrorCode::TimerTickTimeout, 7);
        assert_eq!(report.failed(), 1);
        assert_eq!(report.failed_mask(), 0b100);
        assert!(!report.ready());
        assert_eq!(report.status(), SystemStatus::Fault);
    }

    #[test]
    fn required_skip_degrades_but_optional_skip_does_not() {
        let mut report = SelfTestReport::new();
        report.record_pass(SelfTestId::new("a"), true);
        report.record_skip(SelfTestId::new("optional"), false);
        assert!(report.ready());
        assert_eq!(report.skipped(), 1);
        assert_eq!(report.status(), SystemStatus::Ready);

        report.record_skip(SelfTestId::new("required"), true);
        assert!(!report.ready());
        assert_eq!(report.status(), SystemStatus::Degraded);
    }

    #[test]
    fn report_with_no_passes_is_degraded() {
        let mut report = SelfTestReport::new();
        report.record_skip(SelfTestId::new("optional"), false);
        assert!(!report.ready());
        assert_eq!(report.status(), SystemStatus::Degraded);
    }

    #[test]
    fn report_overflow_is_a_failure_not_a_silent_drop() {
        let mut report = SelfTestReport::new();
        for _ in 0..MAX_SELFTESTS {
            report.record_pass(SelfTestId::new("ok"), true);
        }
        assert!(report.ready());
        assert_eq!(report.passed(), MAX_SELFTESTS as u32);

        report.record_pass(SelfTestId::new("overflow"), true);
        assert!(report.overflowed());
        assert!(!report.ready());
        assert_eq!(report.status(), SystemStatus::Fault);
        assert_eq!(report.len(), MAX_SELFTESTS);
        assert_eq!(report.failed(), 1);
    }

    #[test]
    fn runner_prints_each_result_and_summary() {
        let cases = [
            SelfTestCase::new(SelfTestId::new("case.pass"), pass),
            SelfTestCase::new(SelfTestId::new("case.fail"), fail),
            SelfTestCase::optional(SelfTestId::new("case.skip"), skip),
        ];
        let mut output = String::new();
        let report = run(cases, &mut output);

        assert!(output.contains("SELF-TESTS"));
        assert!(output.contains("[PASS] case.pass"));
        assert!(
            output.contains("[FAIL] case.fail (TimerNotRunning, code 0x0501, detail 0x00001234)")
        );
        assert!(output.contains("[SKIP] case.skip"));
        assert!(output.contains("Tests Passed : 1"));
        assert!(output.contains("Tests Failed : 1"));
        assert!(output.contains("Tests Skipped: 1"));
        assert!(output.contains("System Status: FAULT"));
        assert!(!report.ready());
        assert_eq!(report.status(), SystemStatus::Fault);
        assert_eq!(report.failed_mask(), 0b10);
    }

    #[test]
    fn runner_reports_ready_only_when_all_required_pass() {
        let cases = [
            SelfTestCase::new(SelfTestId::new("a"), pass),
            SelfTestCase::new(SelfTestId::new("b"), pass),
        ];
        let mut output = String::new();
        let mut runner = SelfTestRunner::new();
        let report = runner.run(cases, &mut output);
        assert!(report.ready());
        assert_eq!(report.status(), SystemStatus::Ready);
        assert_eq!(runner.report(), &report);
        assert!(output.contains("Tests Passed : 2"));
        assert!(output.contains("Tests Failed : 0"));
        assert!(output.contains("System Status: READY"));
    }

    #[test]
    fn runner_reports_degraded_for_required_skip() {
        let cases = [
            SelfTestCase::new(SelfTestId::new("pass"), pass),
            SelfTestCase::new(SelfTestId::new("skip"), skip),
        ];
        let mut output = String::new();
        let report = run(cases, &mut output);
        assert!(!report.ready());
        assert_eq!(report.status(), SystemStatus::Degraded);
        assert!(output.contains("Tests Passed : 1"));
        assert!(output.contains("Tests Failed : 0"));
        assert!(output.contains("System Status: DEGRADED"));
    }

    #[test]
    fn runner_reports_degraded_when_no_tests_run() {
        let cases: [SelfTestCase; 0] = [];
        let mut output = String::new();
        let report = run(cases, &mut output);
        assert!(!report.ready());
        assert_eq!(report.status(), SystemStatus::Degraded);
        assert!(output.contains("Tests Passed : 0"));
        assert!(output.contains("Tests Failed : 0"));
        assert!(output.contains("System Status: DEGRADED"));
    }

    #[test]
    fn kernel_cases_pass_on_host() {
        let mut output = String::new();
        let report = run(KERNEL_CASES.iter().copied(), &mut output);
        assert!(report.ready(), "{output}");
        assert_eq!(report.passed(), KERNEL_CASES.len() as u32);
        assert_eq!(report.failed(), 0);
        assert_eq!(report.skipped(), 0);
        assert!(output.contains("Tests Passed : 6"));
        assert!(output.contains("Tests Failed : 0"));
        assert!(output.contains("System Status: READY"));
    }

    #[test]
    fn kernel_cases_are_repeatable_and_non_destructive() {
        let mut first_output = String::new();
        let first = run(KERNEL_CASES.iter().copied(), &mut first_output);
        let mut second_output = String::new();
        let second = run(KERNEL_CASES.iter().copied(), &mut second_output);
        assert_eq!(first.passed(), second.passed());
        assert_eq!(first.failed(), second.failed());
        assert_eq!(first.skipped(), second.skipped());
        assert_eq!(first.status(), second.status());
        assert_eq!(first_output, second_output);
    }
}
