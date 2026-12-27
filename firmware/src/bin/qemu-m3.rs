#![no_std]
#![no_main]

//! Milestone 3 QEMU MPS2 AN386 regression firmware.
//!
//! Boot sequence:
//! 1. `cortex_m_arch::boot::init` sets VTOR and enables configurable fault handlers.
//! 2. UART0, fatal-report hooks, and the NANO-RX boot identification.
//! 3. SysTick 1 ms timebase starts.
//! 4. Kernel and MPS2 platform self-tests run against real components.
//! 5. A failed self-test halts boot with `System Status: FAULT` or `DEGRADED`
//!    and a nonzero QEMU exit status; the scheduler never starts.
//! 6. The cooperative scenario runs scheduling, sleep/wake, notification,
//!    pending-notification-across-sleep, idle, and runtime diagnostics.
//! 7. Final diagnostics are printed and the image exits 0 with
//!    `QEMU-M3 RESULT: PASS`.
//!
//! This image is built for QEMU `mps2-an386` only. It contains no STM32 code.

use core::cell::Cell;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, Ordering};

use cortex_m_rt::{entry, exception};
// The module is referenced by the expansion of `#[cortex_m_rt::interrupt]`.
use cortex_m_arch::CortexMPlatform;
use kernel::diag::{write_diagnostics_report, DIAGNOSTICS};
use kernel::selftest::KERNEL_CASES;
use kernel::{Executor, IrqSignal, StepOutcome, Task, TaskAction, TaskContext, TaskId, TaskState};
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer::{self, SysTickClock};
use mps2_an386::uart::Uart0;

const TASK_CAPACITY: usize = 8;
/// Registration order fixes this ID: 0..=5 are the scenario tasks below.
const NOTIFY_TASK_ID: TaskId = TaskId::from_index(4);
const NOTIFY_PERIOD_TICKS: u32 = 2;
const NOTIFY_TARGET: u32 = 3;
const SLEEP_TICKS: u32 = 5;

static IRQ_SIGNALS: IrqSignal<TASK_CAPACITY> = IrqSignal::new();
/// Gates SysTick notifications until the application tasks are registered, so
/// boot and self-test interrupts cannot leave stale notifications behind.
static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);

/// SysTick vector: advance kernel time and periodically signal the
/// notification task through the interrupt-safe mailbox only.
#[exception]
fn SysTick() {
    let now = timer::on_systick();
    if SCENARIO_ACTIVE.load(Ordering::Relaxed) && now.is_multiple_of(NOTIFY_PERIOD_TICKS) {
        let _ = IRQ_SIGNALS.notify(NOTIFY_TASK_ID);
    }
}

/// CMSDK Timer0 vector (external interrupt 8). The platform self-test uses
/// this line to prove that a real peripheral interrupt reaches the NVIC and
/// that the handler clears the interrupt source; it performs no scheduling.
#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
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

/// Yields for a fixed number of polls and records each poll in `OrderLog`.
struct OrderTask<'a> {
    id: u8,
    polls_left: u8,
    log: &'a OrderLog,
}

impl Task for OrderTask<'_> {
    fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
        self.log.push(self.id);
        self.polls_left = self.polls_left.saturating_sub(1);
        if self.polls_left == 0 {
            TaskAction::Complete
        } else {
            TaskAction::Yield
        }
    }
}

/// Records the tick at which it starts sleeping and the tick at which the
/// scheduler resumes it after `SLEEP_TICKS`.
struct SleepScenarioTask<'a> {
    start: &'a Cell<u32>,
    wake: &'a Cell<u32>,
    slept: bool,
}

impl Task for SleepScenarioTask<'_> {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        if self.slept {
            self.wake.set(ctx.now());
            TaskAction::Complete
        } else {
            self.slept = true;
            self.start.set(ctx.now());
            TaskAction::Sleep { ticks: SLEEP_TICKS }
        }
    }
}

/// Has a pending notification before its first poll. It ignores the
/// notification and sleeps; the notification must be preserved and observed
/// after the full sleep.
struct PendingSleepTask<'a> {
    saw_pending: &'a Cell<bool>,
    took_pending: &'a Cell<bool>,
    slept: bool,
}

impl Task for PendingSleepTask<'_> {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        if self.slept {
            self.saw_pending.set(ctx.has_notification());
            self.took_pending.set(ctx.take_notification());
            TaskAction::Complete
        } else {
            self.slept = true;
            TaskAction::Sleep { ticks: SLEEP_TICKS }
        }
    }
}

/// Waits for SysTick-posted notifications and completes after `NOTIFY_TARGET`
/// deliveries. Each notification is consumed on the poll that observes it.
struct NotifyWaitTask<'a> {
    count: &'a Cell<u32>,
}

impl Task for NotifyWaitTask<'_> {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        if ctx.take_notification() {
            self.count.set(self.count.get() + 1);
        }
        if self.count.get() >= NOTIFY_TARGET {
            TaskAction::Complete
        } else {
            TaskAction::WaitNotification
        }
    }
}

/// Prints one runtime diagnostics snapshot from task context and completes.
struct DiagnosticsTask;

impl Task for DiagnosticsTask {
    fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
        let mut console = Uart0::new();
        let _ = writeln!(
            console,
            "--- runtime diagnostics (from diagnostic task) ---"
        );
        let _ = write_diagnostics_report(&DIAGNOSTICS.snapshot(), &mut console);
        TaskAction::Complete
    }
}

fn register_or_fail<'a, const N: usize>(
    executor: &mut Executor<'a, N>,
    task: &'a mut dyn Task,
    console: &mut Uart0,
) -> TaskId {
    match executor.register(task) {
        Ok(id) => id,
        Err(_) => {
            let _ = writeln!(console, "QEMU-M3 RESULT: FAIL (task registration capacity)");
            semihosting::exit(1);
        }
    }
}

fn fail(console: &mut Uart0, stage: u32) -> ! {
    let _ = writeln!(console, "QEMU-M3 RESULT: FAIL (stage {})", stage);
    semihosting::exit(1)
}

#[entry]
fn main() -> ! {
    let mut core = cortex_m_arch::boot::init();
    let mut console = qemu_m3::boot::prepare(&mut core.NVIC);
    let _ = writeln!(
        console,
        "Boot stage     : architecture and platform initialized"
    );

    // Start the 1 ms timebase before self-tests so `timer.systick` checks the
    // real SysTick interrupt and reload value.
    timer::init(&mut core.SYST);

    let report = qemu_m3::boot::run_selftests(&mut console);
    if !report.ready() {
        qemu_m3::boot::fail_boot(&mut console);
    }
    let _ = writeln!(console, "Boot stage     : all required self-tests passed");
    let _ = writeln!(
        console,
        "Boot stage     : starting cooperative scheduler scenario"
    );

    // Self-tests used scratch executors, which shared the diagnostics block.
    // Clear activity counters but keep the self-test summary and error state.
    DIAGNOSTICS.reset_runtime_counters();

    // Restart the timebase so the scenario begins at tick 0. Notifications
    // were gated off by SCENARIO_ACTIVE, so the mailbox is still empty.
    timer::init(&mut core.SYST);

    // Keep the 32-entry MPS2 external interrupt vector table linked.
    core::hint::black_box(&mps2_an386::__INTERRUPTS);

    let order_log = OrderLog::new();
    let mut order_a = OrderTask {
        id: 0,
        polls_left: 2,
        log: &order_log,
    };
    let mut order_b = OrderTask {
        id: 1,
        polls_left: 2,
        log: &order_log,
    };
    let sleep_start = Cell::new(0);
    let sleep_wake = Cell::new(0);
    let mut sleep_task = SleepScenarioTask {
        start: &sleep_start,
        wake: &sleep_wake,
        slept: false,
    };
    let pending_saw = Cell::new(false);
    let pending_took = Cell::new(false);
    let mut pending_task = PendingSleepTask {
        saw_pending: &pending_saw,
        took_pending: &pending_took,
        slept: false,
    };
    let notify_count = Cell::new(0);
    let mut notify_task = NotifyWaitTask {
        count: &notify_count,
    };
    let mut diag_task = DiagnosticsTask;

    let mut executor = Executor::<TASK_CAPACITY>::new();
    let order_a_id = register_or_fail(&mut executor, &mut order_a, &mut console);
    let order_b_id = register_or_fail(&mut executor, &mut order_b, &mut console);
    let sleep_id = register_or_fail(&mut executor, &mut sleep_task, &mut console);
    let pending_id = register_or_fail(&mut executor, &mut pending_task, &mut console);
    let notify_id = register_or_fail(&mut executor, &mut notify_task, &mut console);
    let diag_id = register_or_fail(&mut executor, &mut diag_task, &mut console);

    if order_a_id != TaskId::from_index(0)
        || order_b_id != TaskId::from_index(1)
        || sleep_id != TaskId::from_index(2)
        || pending_id != TaskId::from_index(3)
        || notify_id != NOTIFY_TASK_ID
        || diag_id != TaskId::from_index(5)
    {
        fail(&mut console, 101);
    }

    let platform = CortexMPlatform::new();
    let clock = SysTickClock::new();

    // Arm a pending notification for PendingSleepTask before its first poll.
    if !executor.notify(&platform, pending_id) {
        fail(&mut console, 102);
    }

    // From here on SysTick posts notifications to the notification task.
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);

    let mut pending_first_seen = false;
    let mut pending_first_state_ok = false;
    let mut kernel_error = false;
    loop {
        match executor.step(&platform, &clock, &IRQ_SIGNALS) {
            StepOutcome::Ran(id) => {
                if id == pending_id && !pending_first_seen {
                    pending_first_seen = true;
                    // After its first poll the task asked to sleep while a
                    // notification was pending. It must be Sleeping, not Ready.
                    pending_first_state_ok =
                        executor.task_state(pending_id) == Some(TaskState::Sleeping);
                }
            }
            StepOutcome::AllComplete => break,
            StepOutcome::NoTasks | StepOutcome::KernelError(_) => {
                kernel_error = true;
                break;
            }
        }
    }
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);

    let snapshot = DIAGNOSTICS.snapshot();
    let order_len = order_log.len.get();
    let order_entries = order_log.entries.get();
    let order_ok = order_len == 4 && order_entries[..4] == [0, 1, 0, 1];
    let sleep_delta = sleep_wake.get().wrapping_sub(sleep_start.get());
    // The deadline is anchored when the action is applied. A SysTick tick
    // between ctx.now() and action application can add one tick.
    let sleep_ok = (SLEEP_TICKS..=SLEEP_TICKS + 1).contains(&sleep_delta);
    let pending_ok =
        pending_first_seen && pending_first_state_ok && pending_saw.get() && pending_took.get();
    let notify_ok = notify_count.get() == NOTIFY_TARGET;
    let tasks_completed = [
        order_a_id, order_b_id, sleep_id, pending_id, notify_id, diag_id,
    ]
    .iter()
    .all(|&id| executor.task_state(id) == Some(TaskState::Completed));
    let activity_ok = snapshot.scheduler_steps > 0
        && snapshot.task_polls > 0
        && snapshot.idle_waits > 0
        && snapshot.timer_ticks >= SLEEP_TICKS
        && snapshot.notifications_delivered > NOTIFY_TARGET
        && snapshot.pending_notifications == 0
        && snapshot.task_count == 6;
    let error_free = !kernel_error
        && snapshot.error_count == 0
        && snapshot.last_error.is_none()
        && snapshot.last_fault_code.is_none()
        && snapshot.last_fault.is_none();
    let selftest_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();

    let failure = if !error_free {
        Some(1)
    } else if !order_ok {
        Some(2)
    } else if !sleep_ok {
        Some(3)
    } else if !pending_ok {
        Some(4)
    } else if !notify_ok {
        Some(5)
    } else if !tasks_completed {
        Some(6)
    } else if !activity_ok {
        Some(7)
    } else if !selftest_ok {
        Some(8)
    } else {
        None
    };

    let _ = writeln!(console, "--- runtime diagnostics (final) ---");
    let _ = write_diagnostics_report(&snapshot, &mut console);
    let _ = write!(console, "Scenario order : [");
    for (index, entry) in order_entries.iter().take(order_len.min(8)).enumerate() {
        if index > 0 {
            let _ = write!(console, ",");
        }
        let _ = write!(console, "{}", entry);
    }
    let _ = writeln!(
        console,
        "] sleep_delta={} ticks, notifications={}, pending_preserved={}",
        sleep_delta,
        notify_count.get(),
        pending_ok
    );
    let _ = writeln!(
        console,
        "Scenario checks: order={} sleep={} pending_sleep={} notifications={} tasks_completed={} activity={} errors_free={} selftests={}",
        order_ok,
        sleep_ok,
        pending_ok,
        notify_ok,
        tasks_completed,
        activity_ok,
        error_free,
        selftest_ok
    );

    match failure {
        None => {
            let _ = writeln!(console, "QEMU-M3 RESULT: PASS");
            semihosting::exit(0);
        }
        Some(stage) => {
            let _ = writeln!(console, "QEMU-M3 RESULT: FAIL (stage {})", stage);
            semihosting::exit(1);
        }
    }
}
