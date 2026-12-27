#![no_std]
#![no_main]

//! Event-signal and timeout test image for QEMU MPS2 AN386.
//!
//! A high-priority scenario task verifies event latches, `Any`/`All` waits,
//! `set`/`clear`, timeout cleanup for events/queues/mutexes, and event wake-up
//! from a kernel-aware Timer0 interrupt. A low-priority task holds a mutex
//! while the scenario task's `lock_timeout` expires, allowing the test to
//! check that the timed-out waiter is removed and priority inheritance is
//! undone before the low task unlocks.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::peripheral::NVIC;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::event::{EventError, EventWaitMode};
use kernel::selftest::KERNEL_CASES;
use kernel::task::TaskId;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::timer0;
use mps2_an386::uart::with_console;
use mps2_an386::Interrupt;

const HIGH_PRIORITY: preempt::Priority = 1;
const LOW_PRIORITY: preempt::Priority = preempt::LOWEST_PRIORITY;
const WATCHDOG_TICKS: u32 = 300;
const LONG_SLEEP_TICKS: u32 = 1_000;
const TIMER0_RELOAD: u32 = 250_000;

#[repr(align(32))]
struct AlignedStack([u32; 1024]);

static mut STACK_HIGH: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_LOW: AlignedStack = AlignedStack([0; 1024]);

static EVENT: preempt::Event = preempt::Event::new();
static QUEUE: preempt::Queue<1> = preempt::Queue::new();
static MUTEX: preempt::Mutex = preempt::Mutex::new();
static TIMER: preempt::Timer = preempt::Timer::new();

fn noop_timer_callback(_id: preempt::TimerId) {}

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
static HOLDER_LOCKED: AtomicBool = AtomicBool::new(false);
static HOLDER_DONE: AtomicBool = AtomicBool::new(false);
static ISR_ARMED: AtomicBool = AtomicBool::new(false);
static ISR_CHECKS_OK: AtomicBool = AtomicBool::new(false);
static ISR_COUNT: AtomicU32 = AtomicU32::new(0);

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-EVENTS-TIMEOUTS RESULT: FAIL (watchdog timeout)"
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
    if now >= WATCHDOG_TICKS && !FINISHED.load(Ordering::Relaxed) {
        fail_timeout();
    }
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    if !SCENARIO_ACTIVE.load(Ordering::Relaxed) {
        mps2_an386::selftest::timer0_isr();
        return;
    }
    timer0::stop_and_clear();
    if !ISR_ARMED.swap(false, Ordering::SeqCst) {
        return;
    }
    let context_ok = EVENT.wait(0b0011, EventWaitMode::Any) == Err(EventError::InterruptContext)
        && EVENT.wait_timeout(0b0011, EventWaitMode::Any, 1) == Err(EventError::InterruptContext)
        && QUEUE.receive_timeout(1) == Err(preempt::QueueError::InterruptContext)
        && MUTEX.lock_timeout(1) == Err(preempt::MutexError::InterruptContext)
        && TIMER.start_one_shot(1, noop_timer_callback)
            == Err(preempt::TimerError::InterruptContext)
        && TIMER.stop() == Err(preempt::TimerError::InterruptContext)
        && TIMER.info().is_none()
        && preempt::try_exit() == Err(preempt::ExitError::InterruptContext);
    let set_ok = EVENT.set(0b0011) == Ok(true);
    let clear_ok = EVENT.clear(0b0010) == Ok(0b0001);
    ISR_COUNT.fetch_add(1, Ordering::SeqCst);
    ISR_CHECKS_OK.store(context_ok && set_ok && clear_ok, Ordering::SeqCst);
}

extern "C" fn task_low(_arg: u32) -> ! {
    if MUTEX.lock().is_err() {
        fail_timeout();
    }
    HOLDER_LOCKED.store(true, Ordering::SeqCst);
    let _ = preempt::sleep(12);
    if MUTEX.unlock().is_err() {
        fail_timeout();
    }
    HOLDER_DONE.store(true, Ordering::SeqCst);
    loop {
        let _ = preempt::sleep(LONG_SLEEP_TICKS);
    }
}

fn finish() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let errors_ok = snapshot.error_count == 0;
    let isr_ok = ISR_COUNT.load(Ordering::SeqCst) == 1 && ISR_CHECKS_OK.load(Ordering::SeqCst);
    let done_ok = HOLDER_DONE.load(Ordering::SeqCst);
    let pass = isr_ok && done_ok && selftests_ok && errors_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Events/timeouts: isr={} isr_checks={} holder_done={} selftests={} errors={}",
            ISR_COUNT.load(Ordering::SeqCst),
            ISR_CHECKS_OK.load(Ordering::SeqCst),
            done_ok,
            selftests_ok,
            errors_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-EVENTS-TIMEOUTS RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-EVENTS-TIMEOUTS RESULT: FAIL");
        }
    });
    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-EVENTS-TIMEOUTS RESULT: FAIL (stage {})",
            stage
        );
    });
    semihosting::exit(1)
}

extern "C" fn task_high(_arg: u32) -> ! {
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);

    // Event timeout removes the waiter and leaves no latched bits behind.
    if EVENT.wait_timeout(0b0100, EventWaitMode::All, 3) != Err(EventError::Timeout) {
        fail(1);
    }
    if EVENT.waiter_count() != 0 || EVENT.bits() != 0 {
        fail(2);
    }
    if EVENT.set(0b0100) != Ok(false) || EVENT.bits() != 0b0100 {
        fail(3);
    }
    if EVENT.wait_timeout(0b0100, EventWaitMode::Any, 0) != Ok(0b0100) {
        fail(4);
    }
    if EVENT.clear(0b0100) != Ok(0) || EVENT.bits() != 0 {
        fail(5);
    }
    if EVENT.set(0) != Err(EventError::InvalidMask)
        || EVENT.clear(0) != Err(EventError::InvalidMask)
    {
        fail(6);
    }

    // Queue receive/send timeouts clean up their waiter bits.
    if QUEUE.receive_timeout(3) != Err(preempt::QueueError::Timeout)
        || QUEUE.receive_waiter_count() != 0
    {
        fail(7);
    }
    if QUEUE.send(0x11).is_err() {
        fail(8);
    }
    if QUEUE.send_timeout(0x22, 3) != Err(preempt::QueueError::Timeout)
        || QUEUE.send_waiter_count() != 0
    {
        fail(9);
    }
    if QUEUE.receive_timeout(0) != Ok(0x11) {
        fail(10);
    }

    // Let LOW lock the mutex and start its 12-tick hold.
    let _ = preempt::sleep(2);
    if !HOLDER_LOCKED.load(Ordering::SeqCst) {
        fail(11);
    }
    let start = preempt::now();
    if MUTEX.lock_timeout(4) != Err(preempt::MutexError::Timeout) {
        fail(12);
    }
    let elapsed = preempt::now().wrapping_sub(start);
    if elapsed < 4 {
        fail(13);
    }
    if MUTEX.owner() != Some(TaskId::from_index(0))
        || MUTEX.waiter_count() != 0
        || preempt::task_info(TaskId::from_index(0)).map(|info| info.effective_priority)
            != Some(LOW_PRIORITY)
    {
        fail(14);
    }

    // Kernel-aware Timer0 sets and clears event bits, waking this wait.
    ISR_ARMED.store(true, Ordering::SeqCst);
    timer0::init_periodic(TIMER0_RELOAD);
    match EVENT.wait_timeout(0b0011, EventWaitMode::Any, 50) {
        Ok(0b0001) => {}
        _ => fail(15),
    }
    if EVENT.waiter_count() != 0 {
        fail(16);
    }

    // Wait for LOW to release the mutex, then confirm immediate acquisition.
    let _ = preempt::sleep(20);
    if !HOLDER_DONE.load(Ordering::SeqCst) {
        fail(17);
    }
    if MUTEX.lock_timeout(0).is_err() || MUTEX.unlock().is_err() {
        fail(18);
    }
    finish()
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

    timer0::stop_and_clear();
    // SAFETY: the platform self-test masked Timer0 before returning; this
    // scenario owns the NVIC line and its handler stops the one-shot timer.
    unsafe {
        NVIC::unmask(Interrupt::Timer0);
    }

    let _ = writeln!(console, "Boot stage     : starting event/timeout scenario");

    // SAFETY: `main` runs once; each static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_low: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_LOW)).0 };
    // SAFETY: as above, `STACK_HIGH` is borrowed once for HIGH.
    let stack_high: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_HIGH)).0 };

    if preempt::spawn(stack_low, task_low, 0, LOW_PRIORITY).is_err() {
        fail(1);
    }
    if preempt::spawn(stack_high, task_high, 1, HIGH_PRIORITY).is_err() {
        fail(2);
    }

    preempt::start()
}
