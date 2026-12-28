#![no_std]
#![no_main]

//! Software-timer and task-exit test image for QEMU MPS2 AN386.
//!
//! A high-priority controller task starts one-shot and periodic software
//! timers, sleeps while a low-priority task exits through `preempt::exit()`,
//! and verifies callback counts, stop/restart handle reuse, and that the
//! exited task's scheduler slot is safely reused by a replacement task.
//! The low-priority task first checks that exit is rejected while it owns a
//! mutex, then unlocks and exits cleanly.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::selftest::KERNEL_CASES;
use kernel::task::TaskId;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;

const HIGH_PRIORITY: preempt::Priority = 1;
const LOW_PRIORITY: preempt::Priority = preempt::LOWEST_PRIORITY;
const WATCHDOG_TICKS: u32 = 300;

#[repr(align(512))]
struct AlignedStack([u32; 1024]);

static mut STACK_OLD: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_CONTROLLER: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_REPLACE_A: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_REPLACE_B: AlignedStack = AlignedStack([0; 1024]);

static TIMER_ONE_SHOT: preempt::Timer = preempt::Timer::new();
static TIMER_PERIODIC: preempt::Timer = preempt::Timer::new();
static MUTEX: preempt::Mutex = preempt::Mutex::new();

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
static ONE_SHOT_COUNT: AtomicU32 = AtomicU32::new(0);
static PERIODIC_COUNT: AtomicU32 = AtomicU32::new(0);
static OLD_GUARD_OK: AtomicBool = AtomicBool::new(false);
static OLD_RAN: AtomicBool = AtomicBool::new(false);
static REPLACE_A_RAN: AtomicBool = AtomicBool::new(false);
static REPLACE_B_RAN: AtomicBool = AtomicBool::new(false);

extern "C" fn one_shot_callback(_id: u32) {
    ONE_SHOT_COUNT.fetch_add(1, Ordering::SeqCst);
}

extern "C" fn periodic_callback(_id: u32) {
    PERIODIC_COUNT.fetch_add(1, Ordering::SeqCst);
}

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(console, "QEMU-TIMERS-EXIT RESULT: FAIL (watchdog timeout)");
    });
    semihosting::exit(1)
}

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = preempt::on_tick(now);
    if !SCENARIO_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    if now >= WATCHDOG_TICKS && !FINISHED.load(Ordering::Relaxed) {
        fail_timeout();
    }
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-TIMERS-EXIT RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

extern "C" fn task_old(_arg: u32) -> ! {
    OLD_RAN.store(true, Ordering::SeqCst);
    if MUTEX.lock().is_err() {
        fail(1);
    }
    let guard_ok = preempt::try_exit() == Err(preempt::ExitError::HoldsMutex);
    if MUTEX.unlock().is_err() {
        fail(2);
    }
    OLD_GUARD_OK.store(guard_ok, Ordering::SeqCst);
    preempt::exit()
}

extern "C" fn task_replace_a(_arg: u32) -> ! {
    REPLACE_A_RAN.store(true, Ordering::SeqCst);
    preempt::exit()
}

extern "C" fn task_replace_b(_arg: u32) -> ! {
    REPLACE_B_RAN.store(true, Ordering::SeqCst);
    preempt::exit()
}

fn finish(checks_ok: bool) -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let errors_ok = snapshot.error_count == 0;
    let pass = checks_ok
        && OLD_RAN.load(Ordering::SeqCst)
        && OLD_GUARD_OK.load(Ordering::SeqCst)
        && REPLACE_A_RAN.load(Ordering::SeqCst)
        && REPLACE_B_RAN.load(Ordering::SeqCst)
        && selftests_ok
        && errors_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Timers/exit    : one_shot={} periodic={} old={} guard={} replace_a={} replace_b={} selftests={} errors={}",
            ONE_SHOT_COUNT.load(Ordering::SeqCst),
            PERIODIC_COUNT.load(Ordering::SeqCst),
            OLD_RAN.load(Ordering::SeqCst),
            OLD_GUARD_OK.load(Ordering::SeqCst),
            REPLACE_A_RAN.load(Ordering::SeqCst),
            REPLACE_B_RAN.load(Ordering::SeqCst),
            selftests_ok,
            errors_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-TIMERS-EXIT RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-TIMERS-EXIT RESULT: FAIL");
        }
    });
    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

extern "C" fn task_controller(_arg: u32) -> ! {
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);

    let old_id = TaskId::from_index(0);
    if preempt::task_count() != 2
        || preempt::task_info(old_id).is_none()
        || preempt::task_info(old_id).map(|info| info.state) != Some(kernel::task::TaskState::Ready)
    {
        fail(10);
    }

    // Unbound handles report InvalidTimer/None and reject zero ticks.
    if TIMER_ONE_SHOT.stop() != Err(preempt::TimerError::InvalidTimer)
        || TIMER_ONE_SHOT.info().is_some()
        || TIMER_ONE_SHOT.start_one_shot(0, one_shot_callback)
            != Err(preempt::TimerError::InvalidTicks)
    {
        fail(11);
    }

    let one_id = match TIMER_ONE_SHOT.start_one_shot(2, one_shot_callback) {
        Ok(id) => id,
        Err(_) => fail(12),
    };
    let periodic_id = match TIMER_PERIODIC.start_periodic(2, periodic_callback) {
        Ok(id) => id,
        Err(_) => fail(13),
    };
    if one_id == periodic_id {
        fail(14);
    }
    let one_info = TIMER_ONE_SHOT.info();
    let periodic_info = TIMER_PERIODIC.info();
    if one_info.map(|info| (info.active, info.mode, info.period))
        != Some((true, preempt::TimerMode::OneShot, 2))
        || periodic_info.map(|info| (info.active, info.mode, info.period))
            != Some((true, preempt::TimerMode::Periodic, 2))
    {
        fail(15);
    }

    // Sleep while LOW runs and exits; timers fire from the switch path.
    let _ = preempt::sleep(6);
    if ONE_SHOT_COUNT.load(Ordering::SeqCst) != 1
        || PERIODIC_COUNT.load(Ordering::SeqCst) != 3
        || TIMER_ONE_SHOT.is_active()
        || !TIMER_PERIODIC.is_active()
    {
        fail(16);
    }

    if TIMER_PERIODIC.stop().is_err() || TIMER_PERIODIC.is_active() {
        fail(17);
    }
    let _ = preempt::sleep(3);
    if PERIODIC_COUNT.load(Ordering::SeqCst) != 3 {
        fail(18);
    }

    // LOW exited, so its slot is free and its task_info is gone.
    if preempt::task_count() != 1 || preempt::task_info(old_id).is_some() {
        fail(19);
    }

    // Spawn a replacement; the freed slot must be reused with clean state.
    // SAFETY: `task_controller` runs once and `STACK_REPLACE_A` is borrowed
    // exactly once here for the lifetime of the program.
    let stack_a: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_REPLACE_A)).0 };
    let replace_a = match preempt::spawn(stack_a, task_replace_a, 0, LOW_PRIORITY) {
        Ok(id) => id,
        Err(_) => fail(20),
    };
    if replace_a != old_id || preempt::task_count() != 2 {
        fail(21);
    }
    let info = match preempt::task_info(replace_a) {
        Some(info) => info,
        None => fail(22),
    };
    if info.state != kernel::task::TaskState::Ready
        || info.priority != LOW_PRIORITY
        || info.effective_priority != LOW_PRIORITY
        || info.cpu_ticks != 0
    {
        fail(23);
    }

    let _ = preempt::sleep(1);
    if !REPLACE_A_RAN.load(Ordering::SeqCst)
        || preempt::task_count() != 1
        || preempt::task_info(replace_a).is_some()
    {
        fail(24);
    }

    // A second replacement reuses the same slot again.
    // SAFETY: `task_controller` runs once and `STACK_REPLACE_B` is borrowed
    // exactly once here for the lifetime of the program.
    let stack_b: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_REPLACE_B)).0 };
    let replace_b = match preempt::spawn(stack_b, task_replace_b, 0, LOW_PRIORITY) {
        Ok(id) => id,
        Err(_) => fail(25),
    };
    if replace_b != old_id {
        fail(26);
    }
    let _ = preempt::sleep(1);
    if !REPLACE_B_RAN.load(Ordering::SeqCst)
        || preempt::task_count() != 1
        || preempt::task_info(replace_b).is_some()
    {
        fail(27);
    }

    // Restarting a stopped handle reuses its slot and fires again.
    let restarted = match TIMER_ONE_SHOT.start_one_shot(1, one_shot_callback) {
        Ok(id) => id,
        Err(_) => fail(28),
    };
    if restarted != one_id {
        fail(29);
    }
    let _ = preempt::sleep(2);
    if ONE_SHOT_COUNT.load(Ordering::SeqCst) != 2 {
        fail(30);
    }

    finish(true)
}

#[entry]
fn main() -> ! {
    let mut core = cortex_m_arch::boot::init();
    let mut console = qemu_m3::boot::prepare(&mut core.NVIC);

    timer::init(&mut core.SYST);
    let report = qemu_m3::boot::run_selftests(&mut console);
    if !report.ready() {
        qemu_m3::boot::fail_boot(&mut console);
    }
    let _ = writeln!(
        console,
        "Boot stage     : all required self-tests passed ({} kernel + {} platform)",
        KERNEL_CASES.len(),
        PLATFORM_CASES.len()
    );
    DIAGNOSTICS.reset_runtime_counters();
    timer::init(&mut core.SYST);
    core::hint::black_box(&mps2_an386::__INTERRUPTS);

    let _ = writeln!(console, "Boot stage     : starting timer/exit scenario");

    // SAFETY: `main` runs once; each static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_old: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_OLD)).0 };
    // SAFETY: as above, `STACK_CONTROLLER` is borrowed once for the controller.
    let stack_controller: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_CONTROLLER)).0 };

    if preempt::spawn(stack_old, task_old, 0, LOW_PRIORITY).is_err() {
        fail(1);
    }
    if preempt::spawn(stack_controller, task_controller, 1, HIGH_PRIORITY).is_err() {
        fail(2);
    }

    preempt::start()
}
