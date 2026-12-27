#![no_std]
#![no_main]

//! Milestone 4 preemptive fixed-priority test image for QEMU MPS2 AN386.
//!
//! Four tasks on static 8-byte-aligned 4 KiB stacks have fixed priorities:
//! HIGH (2), MID_A (1), MID_B (1), and LOW (0). HIGH is spawned last but must
//! run first. While HIGH sleeps, the equal-priority mids must alternate
//! round-robin before LOW runs. LOW then busy-loops without yielding while
//! HIGH sleeps until a deadline; SysTick pends `PendSV` every tick, and when
//! HIGH wakes it must preempt LOW at the next tick. Idle must stay below every
//! task, including LOW at priority 0: idle must not run while LOW is ready, and
//! must run only when all four tasks sleep.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::selftest::KERNEL_CASES;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;

const HIGH_PRIORITY: preempt::Priority = 2;
const MID_PRIORITY: preempt::Priority = 1;
const LOW_PRIORITY: preempt::Priority = preempt::LOWEST_PRIORITY;

const HIGH_SLEEP_TICKS: u32 = 4;
const HIGH_SLEEP2_TICKS: u32 = 5;
const LOW_SLEEP_TICKS: u32 = 3;
const LONG_SLEEP_TICKS: u32 = 100;
const TOLERANCE: u32 = 3;
const WATCHDOG_TICKS: u32 = 300;

const EVENT_HIGH: u8 = 0;
const EVENT_MID_A: u8 = 1;
const EVENT_MID_B: u8 = 2;
const EVENT_LOW: u8 = 3;

const EVENT_CAPACITY: usize = 16;

#[repr(align(8))]
struct AlignedStack([u32; 1024]);

static mut STACK_HIGH: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_MID_A: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_MID_B: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_LOW: AlignedStack = AlignedStack([0; 1024]);

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
static TICK_PREEMPT: AtomicBool = AtomicBool::new(false);
static RELEASE_LOW: AtomicBool = AtomicBool::new(false);
static EVENTS: [AtomicU32; EVENT_CAPACITY] = [const { AtomicU32::new(0) }; EVENT_CAPACITY];
static EVENT_LEN: AtomicU32 = AtomicU32::new(0);
static LOW_LOOPS: AtomicU32 = AtomicU32::new(0);
static WAKE_DELTA: AtomicU32 = AtomicU32::new(0);
static IDLE_BEFORE_HIGH_WAKE: AtomicU32 = AtomicU32::new(u32::MAX);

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
            "QEMU-PREEMPT-PRIORITY RESULT: FAIL (watchdog timeout)"
        );
    });
    semihosting::exit(1)
}

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    preempt::set_tick(now);
    if !SCENARIO_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    // Tick-driven switches start once LOW begins busy-looping, so the earlier
    // explicit-yield phase among the equal-priority mids is not perturbed by a
    // tick. Each tick then wakes expired sleepers and selects the highest
    // priority ready task.
    if TICK_PREEMPT.load(Ordering::Relaxed) {
        preempt::request_switch();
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
    let mut events = [0xFFu8; 10];
    for (index, slot) in events.iter_mut().enumerate() {
        if index < len && index < EVENTS.len() {
            *slot = EVENTS[index].load(Ordering::SeqCst) as u8;
        }
    }
    let expected = [
        EVENT_HIGH,
        EVENT_MID_A,
        EVENT_MID_B,
        EVENT_MID_A,
        EVENT_MID_B,
        EVENT_LOW,
        EVENT_HIGH,
        EVENT_LOW,
        EVENT_LOW,
        EVENT_HIGH,
    ];
    let order_ok = len == expected.len() && events == expected;
    let wake_delta = WAKE_DELTA.load(Ordering::SeqCst);
    let timing_ok =
        wake_delta >= HIGH_SLEEP_TICKS && wake_delta <= HIGH_SLEEP_TICKS.saturating_add(TOLERANCE);
    let low_loops = LOW_LOOPS.load(Ordering::SeqCst);
    let idle_before = IDLE_BEFORE_HIGH_WAKE.load(Ordering::SeqCst);
    let idle_after = preempt::idle_switches();
    let priority_ok = idle_before == 0 && low_loops > 0;
    let idle_ok = idle_after > 0;
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let pass = order_ok && timing_ok && priority_ok && idle_ok && selftests_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Priority events: len={} order=({},{},{},{},{},{},{},{},{},{})",
            len,
            events[0],
            events[1],
            events[2],
            events[3],
            events[4],
            events[5],
            events[6],
            events[7],
            events[8],
            events[9]
        );
        let _ = writeln!(
            console,
            "Priority timing: wake_delta={} low_loops={} idle_before={} idle_after={}",
            wake_delta, low_loops, idle_before, idle_after
        );
        let _ = writeln!(
            console,
            "Priority checks: order={} timing={} priority={} idle={} selftests={}",
            order_ok, timing_ok, priority_ok, idle_ok, selftests_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-PREEMPT-PRIORITY RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-PREEMPT-PRIORITY RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1);
}

extern "C" fn task_high(_arg: u32) -> ! {
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);
    record(EVENT_HIGH);
    // Anchor the start tick and the sleep deadline together so the measured
    // wake delta is not inflated by a SysTick between the two calls.
    let start = cortex_m::interrupt::free(|_| {
        let start = preempt::now();
        preempt::sleep(HIGH_SLEEP_TICKS);
        start
    });
    let wake = preempt::now();
    WAKE_DELTA.store(wake.wrapping_sub(start), Ordering::SeqCst);
    // LOW busy-loops without yielding, so idle must not have run while LOW was
    // ready at priority 0.
    IDLE_BEFORE_HIGH_WAKE.store(preempt::idle_switches(), Ordering::SeqCst);
    record(EVENT_HIGH);
    // Let LOW leave its busy loop and sleep so every task sleeps and idle runs.
    RELEASE_LOW.store(true, Ordering::SeqCst);
    preempt::sleep(HIGH_SLEEP2_TICKS);
    record(EVENT_HIGH);
    finish()
}

extern "C" fn task_mid_a(_arg: u32) -> ! {
    record(EVENT_MID_A);
    preempt::yield_now();
    record(EVENT_MID_A);
    loop {
        preempt::sleep(LONG_SLEEP_TICKS);
    }
}

extern "C" fn task_mid_b(_arg: u32) -> ! {
    record(EVENT_MID_B);
    preempt::yield_now();
    record(EVENT_MID_B);
    loop {
        preempt::sleep(LONG_SLEEP_TICKS);
    }
}

extern "C" fn task_low(_arg: u32) -> ! {
    record(EVENT_LOW);
    TICK_PREEMPT.store(true, Ordering::SeqCst);
    while !RELEASE_LOW.load(Ordering::SeqCst) {
        LOW_LOOPS.fetch_add(1, Ordering::Relaxed);
    }
    record(EVENT_LOW);
    preempt::sleep(LOW_SLEEP_TICKS);
    record(EVENT_LOW);
    loop {
        preempt::sleep(LONG_SLEEP_TICKS);
    }
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-PREEMPT-PRIORITY RESULT: FAIL (stage {})",
            stage
        );
    });
    semihosting::exit(1)
}

#[entry]
fn main() -> ! {
    let mut core = cortex_m_arch::boot::init();
    let mut console = qemu_m3::boot::prepare();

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
    preempt::set_tick(timer::now());
    core::hint::black_box(&mps2_an386::__INTERRUPTS);

    let _ = writeln!(
        console,
        "Boot stage     : starting preemptive priority scenario"
    );

    // SAFETY: `main` runs once; each static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_high: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_HIGH)).0 };
    // SAFETY: as above, `STACK_MID_A` is borrowed once for MID_A.
    let stack_mid_a: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_MID_A)).0 };
    // SAFETY: as above, `STACK_MID_B` is borrowed once for MID_B.
    let stack_mid_b: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_MID_B)).0 };
    // SAFETY: as above, `STACK_LOW` is borrowed once for LOW.
    let stack_low: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_LOW)).0 };

    // Spawn in ascending priority order so the first task selected is HIGH,
    // registered last, rather than the first registered task.
    if preempt::spawn(stack_mid_a, task_mid_a, 0, MID_PRIORITY).is_err() {
        fail(1);
    }
    if preempt::spawn(stack_mid_b, task_mid_b, 1, MID_PRIORITY).is_err() {
        fail(2);
    }
    if preempt::spawn(stack_low, task_low, 2, LOW_PRIORITY).is_err() {
        fail(3);
    }
    if preempt::spawn(stack_high, task_high, 3, HIGH_PRIORITY).is_err() {
        fail(4);
    }

    preempt::start()
}
