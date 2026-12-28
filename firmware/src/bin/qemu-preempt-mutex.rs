#![no_std]
#![no_main]

//! Milestone 4 preemptive mutex and priority-inheritance test image.
//!
//! Four tasks run on static 4 KiB stacks with fixed priorities: HIGH (3),
//! NOISE (2), MID (1), and LOW (0). In the first phase LOW acquires a mutex and
//! holds it while HIGH sleeps. MID wakes first and spins as a ready
//! medium-priority task, then HIGH wakes and blocks on the mutex. Priority
//! inheritance must raise LOW to HIGH's priority so LOW (not MID) runs,
//! finishes its critical section, and hands the mutex to HIGH; the medium task
//! must not delay HIGH while LOW holds the lock.
//!
//! In the second phase LOW holds an outer mutex, MID holds an inner mutex and
//! blocks on the outer one, HIGH blocks on the inner one, and NOISE spins as a
//! ready task between LOW and MID. HIGH's priority must propagate through MID
//! to LOW so LOW outranks NOISE, hands the outer mutex to MID, and MID then
//! hands the inner mutex to HIGH.
//!
//! The image also checks recursive locking rejection, nested locking success,
//! non-owner unlock, and that lock/unlock from the SysTick interrupt return
//! `MutexError::InterruptContext`.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::mutex::MutexError;
use kernel::selftest::KERNEL_CASES;
use kernel::task::{TaskId, TaskState};
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;

const HIGH_PRIORITY: preempt::Priority = 3;
const NOISE_PRIORITY: preempt::Priority = 2;
const MID_PRIORITY: preempt::Priority = 1;
const LOW_PRIORITY: preempt::Priority = preempt::LOWEST_PRIORITY;

const HIGH_SLEEP_TICKS: u32 = 4;
const MID_SLEEP_TICKS: u32 = 2;
const LONG_SLEEP_TICKS: u32 = 1_000;
const WATCHDOG_TICKS: u32 = 300;
const EVENT_CAPACITY: usize = 16;

const EVENT_HIGH_START: u8 = 0;
const EVENT_MID_START: u8 = 1;
const EVENT_LOW_LOCK: u8 = 2;
const EVENT_MID_RESUMED: u8 = 3;
const EVENT_HIGH_LOCKED: u8 = 4;
const EVENT_HIGH_UNLOCKED: u8 = 5;
const EVENT_MID_LOCKED: u8 = 6;
const EVENT_MID_UNLOCKED: u8 = 7;
const EVENT_LOW_UNLOCKED: u8 = 8;

#[repr(align(128))]
struct AlignedStack([u32; 1024]);

static mut STACK_HIGH: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_NOISE: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_MID: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_LOW: AlignedStack = AlignedStack([0; 1024]);

static MUTEX: preempt::Mutex = preempt::Mutex::new();
static OTHER_MUTEX: preempt::Mutex = preempt::Mutex::new();
static OUTER_MUTEX: preempt::Mutex = preempt::Mutex::new();
static INNER_MUTEX: preempt::Mutex = preempt::Mutex::new();

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
static HIGH_DONE: AtomicBool = AtomicBool::new(false);
static MID_DONE: AtomicBool = AtomicBool::new(false);
static LOW_ERRORS_OK: AtomicBool = AtomicBool::new(false);
static MID_OWNER_CHECK_OK: AtomicBool = AtomicBool::new(false);
static ISR_CONTEXT_CHECK_OK: AtomicBool = AtomicBool::new(false);
static ISR_CHECKED: AtomicBool = AtomicBool::new(false);
static PHASE1_DONE: AtomicBool = AtomicBool::new(false);
static LOW_HAS_OUTER: AtomicBool = AtomicBool::new(false);
static MID_HAS_INNER: AtomicBool = AtomicBool::new(false);
static NOISE_READY: AtomicBool = AtomicBool::new(false);
static CHAIN_PRIORITY_OK: AtomicBool = AtomicBool::new(false);
static HIGH_ABOUT_WAIT_INNER: AtomicBool = AtomicBool::new(false);
static MID_GOT_OUTER: AtomicBool = AtomicBool::new(false);
static HIGH_GOT_INNER: AtomicBool = AtomicBool::new(false);
static MID_RELEASED_OUTER: AtomicBool = AtomicBool::new(false);
static MID_RELEASED_INNER: AtomicBool = AtomicBool::new(false);
static HIGH_RELEASED_INNER: AtomicBool = AtomicBool::new(false);
static LOW_RELEASED_OUTER: AtomicBool = AtomicBool::new(false);
static NOISE_DONE: AtomicBool = AtomicBool::new(false);
static LOW_LOOPS: AtomicU32 = AtomicU32::new(0);
static MID_LOOPS: AtomicU32 = AtomicU32::new(0);
static NOISE_LOOPS: AtomicU32 = AtomicU32::new(0);
static EVENTS: [AtomicU32; EVENT_CAPACITY] = [const { AtomicU32::new(0) }; EVENT_CAPACITY];
static EVENT_LEN: AtomicU32 = AtomicU32::new(0);

fn record(event: u8) {
    let index = EVENT_LEN.fetch_add(1, Ordering::SeqCst) as usize;
    if index < EVENTS.len() {
        EVENTS[index].store(u32::from(event), Ordering::SeqCst);
    }
}

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-PREEMPT-MUTEX RESULT: FAIL (watchdog timeout)"
        );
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
    // Exercise mutex use from interrupt context once: both operations must
    // return InterruptContext without changing mutex state.
    if !ISR_CHECKED.swap(true, Ordering::SeqCst) {
        let lock_err = MUTEX.lock() == Err(MutexError::InterruptContext);
        let unlock_err = MUTEX.unlock() == Err(MutexError::InterruptContext);
        ISR_CONTEXT_CHECK_OK.store(lock_err && unlock_err, Ordering::SeqCst);
    }
    if now >= WATCHDOG_TICKS && !FINISHED.load(Ordering::Relaxed) {
        fail_timeout();
    }
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
}

fn finish() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);

    let len = EVENT_LEN.load(Ordering::SeqCst) as usize;
    let mut events = [0xFFu8; 9];
    for (index, slot) in events.iter_mut().enumerate() {
        if index < len && index < EVENTS.len() {
            *slot = EVENTS[index].load(Ordering::SeqCst) as u8;
        }
    }
    let expected = [
        EVENT_HIGH_START,
        EVENT_MID_START,
        EVENT_LOW_LOCK,
        EVENT_MID_RESUMED,
        EVENT_HIGH_LOCKED,
        EVENT_HIGH_UNLOCKED,
        EVENT_MID_LOCKED,
        EVENT_MID_UNLOCKED,
        EVENT_LOW_UNLOCKED,
    ];
    let order_ok = len == expected.len() && events == expected;
    let low_loops = LOW_LOOPS.load(Ordering::SeqCst);
    let mid_loops = MID_LOOPS.load(Ordering::SeqCst);
    let noise_loops = NOISE_LOOPS.load(Ordering::SeqCst);
    let nested_completion_ok = PHASE1_DONE.load(Ordering::SeqCst)
        && LOW_HAS_OUTER.load(Ordering::SeqCst)
        && MID_HAS_INNER.load(Ordering::SeqCst)
        && CHAIN_PRIORITY_OK.load(Ordering::SeqCst)
        && MID_GOT_OUTER.load(Ordering::SeqCst)
        && HIGH_GOT_INNER.load(Ordering::SeqCst)
        && MID_RELEASED_OUTER.load(Ordering::SeqCst)
        && MID_RELEASED_INNER.load(Ordering::SeqCst)
        && HIGH_RELEASED_INNER.load(Ordering::SeqCst)
        && LOW_RELEASED_OUTER.load(Ordering::SeqCst)
        && NOISE_DONE.load(Ordering::SeqCst);
    let errors_ok = LOW_ERRORS_OK.load(Ordering::SeqCst)
        && MID_OWNER_CHECK_OK.load(Ordering::SeqCst)
        && ISR_CONTEXT_CHECK_OK.load(Ordering::SeqCst);
    let completion_ok =
        HIGH_DONE.load(Ordering::SeqCst) && MID_DONE.load(Ordering::SeqCst) && nested_completion_ok;
    let inheritance_ok = low_loops > 0 && mid_loops > 0 && noise_loops > 0;
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let pass = order_ok && errors_ok && completion_ok && inheritance_ok && selftests_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Mutex events   : len={} order=({},{},{},{},{},{},{},{},{})",
            len,
            events[0],
            events[1],
            events[2],
            events[3],
            events[4],
            events[5],
            events[6],
            events[7],
            events[8]
        );
        let _ = writeln!(
            console,
            "Mutex checks   : order={} errors={} completion={} inheritance={} low_loops={} mid_loops={} noise_loops={} nested={} selftests={}",
            order_ok,
            errors_ok,
            completion_ok,
            inheritance_ok,
            low_loops,
            mid_loops,
            noise_loops,
            nested_completion_ok,
            selftests_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-PREEMPT-MUTEX RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-PREEMPT-MUTEX RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1);
}

extern "C" fn task_high(_arg: u32) -> ! {
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);
    record(EVENT_HIGH_START);
    let _ = preempt::sleep(HIGH_SLEEP_TICKS);
    if MUTEX.lock().is_err() {
        finish();
    }
    record(EVENT_HIGH_LOCKED);
    let _ = MUTEX.unlock();
    record(EVENT_HIGH_UNLOCKED);
    HIGH_DONE.store(true, Ordering::SeqCst);

    while !PHASE1_DONE.load(Ordering::SeqCst) {
        let _ = preempt::sleep(1);
    }
    while !(MID_HAS_INNER.load(Ordering::SeqCst) && NOISE_READY.load(Ordering::SeqCst)) {
        let _ = preempt::sleep(1);
    }
    HIGH_ABOUT_WAIT_INNER.store(true, Ordering::SeqCst);
    if INNER_MUTEX.lock().is_err() {
        finish();
    }
    HIGH_GOT_INNER.store(true, Ordering::SeqCst);
    if INNER_MUTEX.unlock().is_err() {
        finish();
    }
    HIGH_RELEASED_INNER.store(true, Ordering::SeqCst);
    loop {
        let _ = preempt::sleep(LONG_SLEEP_TICKS);
    }
}

extern "C" fn task_mid(_arg: u32) -> ! {
    record(EVENT_MID_START);
    let _ = preempt::sleep(MID_SLEEP_TICKS);
    record(EVENT_MID_RESUMED);
    // Stay ready and runnable as a medium-priority task until HIGH has
    // completed its lock/unlock. With priority inheritance LOW runs instead;
    // without it this loop would starve LOW and HIGH until the watchdog.
    while !HIGH_DONE.load(Ordering::SeqCst) {
        MID_LOOPS.fetch_add(1, Ordering::Relaxed);
    }
    // HIGH has unlocked, so MID is not the owner.
    MID_OWNER_CHECK_OK.store(
        MUTEX.unlock() == Err(MutexError::NotOwner),
        Ordering::SeqCst,
    );
    if MUTEX.lock().is_err() {
        finish();
    }
    record(EVENT_MID_LOCKED);
    let _ = MUTEX.unlock();
    record(EVENT_MID_UNLOCKED);
    MID_DONE.store(true, Ordering::SeqCst);

    while !PHASE1_DONE.load(Ordering::SeqCst) {
        let _ = preempt::sleep(1);
    }
    while !LOW_HAS_OUTER.load(Ordering::SeqCst) {
        let _ = preempt::sleep(1);
    }
    if INNER_MUTEX.lock().is_err() {
        finish();
    }
    MID_HAS_INNER.store(true, Ordering::SeqCst);
    if OUTER_MUTEX.lock().is_err() {
        finish();
    }
    MID_GOT_OUTER.store(true, Ordering::SeqCst);
    if OUTER_MUTEX.unlock().is_err() {
        finish();
    }
    MID_RELEASED_OUTER.store(true, Ordering::SeqCst);
    if INNER_MUTEX.unlock().is_err() {
        finish();
    }
    MID_RELEASED_INNER.store(true, Ordering::SeqCst);
    loop {
        let _ = preempt::sleep(LONG_SLEEP_TICKS);
    }
}

extern "C" fn task_low(_arg: u32) -> ! {
    if MUTEX.lock().is_err() {
        finish();
    }
    record(EVENT_LOW_LOCK);
    let recursive_ok = MUTEX.lock() == Err(MutexError::RecursiveLock);
    let nested_ok = OTHER_MUTEX.lock() == Ok(());
    let nested_unlock_ok = nested_ok && OTHER_MUTEX.unlock() == Ok(());
    LOW_ERRORS_OK.store(
        recursive_ok && nested_ok && nested_unlock_ok,
        Ordering::SeqCst,
    );
    // Hold the mutex while HIGH is still sleeping; once HIGH blocks, the
    // scheduler boosts LOW and resumes it here to release the lock.
    while MUTEX.waiter_count() == 0 {
        LOW_LOOPS.fetch_add(1, Ordering::Relaxed);
    }
    let _ = MUTEX.unlock();
    record(EVENT_LOW_UNLOCKED);
    while !(HIGH_DONE.load(Ordering::SeqCst) && MID_DONE.load(Ordering::SeqCst)) {
        let _ = preempt::sleep(1);
    }
    PHASE1_DONE.store(true, Ordering::SeqCst);

    if OUTER_MUTEX.lock().is_err() {
        finish();
    }
    LOW_HAS_OUTER.store(true, Ordering::SeqCst);
    while !(HIGH_ABOUT_WAIT_INNER.load(Ordering::SeqCst) && INNER_MUTEX.waiter_count() > 0) {
        core::hint::spin_loop();
    }
    let priority_ok = match (
        preempt::task_info(TaskId::from_index(0)),
        preempt::task_info(TaskId::from_index(1)),
        preempt::task_info(TaskId::from_index(2)),
        preempt::task_info(TaskId::from_index(3)),
    ) {
        (Some(low), Some(mid), Some(noise), Some(high)) => {
            low.state == TaskState::Running
                && low.effective_priority == HIGH_PRIORITY
                && mid.state == TaskState::Waiting
                && mid.effective_priority == HIGH_PRIORITY
                && high.state == TaskState::Waiting
                && high.effective_priority == HIGH_PRIORITY
                && noise.state == TaskState::Ready
                && noise.effective_priority == NOISE_PRIORITY
        }
        _ => false,
    };
    CHAIN_PRIORITY_OK.store(priority_ok, Ordering::SeqCst);
    if OUTER_MUTEX.unlock().is_err() {
        finish();
    }
    LOW_RELEASED_OUTER.store(true, Ordering::SeqCst);
    while !(MID_RELEASED_OUTER.load(Ordering::SeqCst)
        && MID_RELEASED_INNER.load(Ordering::SeqCst)
        && HIGH_RELEASED_INNER.load(Ordering::SeqCst)
        && NOISE_DONE.load(Ordering::SeqCst))
    {
        let _ = preempt::sleep(1);
    }
    finish();
}

extern "C" fn task_noise(_arg: u32) -> ! {
    while !PHASE1_DONE.load(Ordering::SeqCst) {
        let _ = preempt::sleep(1);
    }
    while OUTER_MUTEX.waiter_count() == 0 {
        let _ = preempt::sleep(1);
    }
    NOISE_LOOPS.fetch_add(1, Ordering::Relaxed);
    NOISE_READY.store(true, Ordering::SeqCst);
    // Stay ready at priority 2 while the nested ownership chain forms. With
    // transitive inheritance LOW is boosted to HIGH's priority 3 and runs
    // ahead of this loop; without it the chain stalls until the watchdog.
    while !HIGH_GOT_INNER.load(Ordering::SeqCst) {
        NOISE_LOOPS.fetch_add(1, Ordering::Relaxed);
    }
    NOISE_DONE.store(true, Ordering::SeqCst);
    loop {
        let _ = preempt::sleep(LONG_SLEEP_TICKS);
    }
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-PREEMPT-MUTEX RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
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

    let _ = writeln!(
        console,
        "Boot stage     : starting preemptive mutex priority-inheritance scenario"
    );

    // SAFETY: `main` runs once; each static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_high: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_HIGH)).0 };
    // SAFETY: as above, `STACK_NOISE` is borrowed once for NOISE.
    let stack_noise: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_NOISE)).0 };
    // SAFETY: as above, `STACK_MID` is borrowed once for MID.
    let stack_mid: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_MID)).0 };
    // SAFETY: as above, `STACK_LOW` is borrowed once for LOW.
    let stack_low: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_LOW)).0 };

    if preempt::spawn(stack_low, task_low, 0, LOW_PRIORITY).is_err() {
        fail(1);
    }
    if preempt::spawn(stack_mid, task_mid, 1, MID_PRIORITY).is_err() {
        fail(2);
    }
    if preempt::spawn(stack_noise, task_noise, 2, NOISE_PRIORITY).is_err() {
        fail(3);
    }
    if preempt::spawn(stack_high, task_high, 3, HIGH_PRIORITY).is_err() {
        fail(4);
    }

    preempt::start()
}
