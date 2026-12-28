#![no_std]
#![no_main]

//! Milestone 4 preemptive message-queue test image.
//!
//! Two tasks share a fixed-capacity (2-message) queue on static 4 KiB stacks:
//! HIGH (priority 2) receives and LOW (priority 0) sends. The scenario checks
//! blocking receive from an empty queue, blocking send to a full queue,
//! waking the highest-priority waiter, and non-blocking sends from the Timer0
//! interrupt handler (both the full-queue error path and waking a blocked
//! receiver). Blocking send/receive from interrupt context must return
//! `QueueError::InterruptContext`.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::peripheral::NVIC;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::selftest::KERNEL_CASES;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::timer0;
use mps2_an386::uart::with_console;
use mps2_an386::Interrupt;

const HIGH_PRIORITY: preempt::Priority = 2;
const LOW_PRIORITY: preempt::Priority = preempt::LOWEST_PRIORITY;

const HIGH_SLEEP_TICKS: u32 = 3;
const LONG_SLEEP_TICKS: u32 = 1_000;
const WATCHDOG_TICKS: u32 = 300;

const ISR_MESSAGE: u32 = 99;
const EXPECTED: [u32; 5] = [10, 20, 30, 40, ISR_MESSAGE];

#[repr(align(128))]
struct AlignedStack([u32; 1024]);

static mut STACK_HIGH: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_LOW: AlignedStack = AlignedStack([0; 1024]);

static QUEUE: preempt::Queue<2> = preempt::Queue::new();

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
static HIGH_DONE: AtomicBool = AtomicBool::new(false);
static LOW_SEND_DONE: AtomicBool = AtomicBool::new(false);
static ISR_ARMED: AtomicBool = AtomicBool::new(false);
static ISR_FULL_OK: AtomicBool = AtomicBool::new(false);
static ISR_WAKE_OK: AtomicBool = AtomicBool::new(false);
static ISR_CONTEXT_OK: AtomicBool = AtomicBool::new(false);
static RECEIVED_LEN: AtomicU32 = AtomicU32::new(0);
static RECEIVED: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

fn record(value: u32) {
    let index = RECEIVED_LEN.fetch_add(1, Ordering::SeqCst) as usize;
    if index < RECEIVED.len() {
        RECEIVED[index].store(value, Ordering::SeqCst);
    }
}

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-PREEMPT-QUEUE RESULT: FAIL (watchdog timeout)"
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
        // Boot self-tests exercise the Timer0/NVIC path before the scenario
        // starts; the platform handler clears the source and records delivery.
        mps2_an386::selftest::timer0_isr();
        return;
    }
    timer0::stop_and_clear();
    if !ISR_ARMED.swap(false, Ordering::SeqCst) {
        return;
    }
    // Blocking queue operations must be rejected in interrupt context.
    let context_ok = QUEUE.send(0) == Err(preempt::QueueError::InterruptContext)
        && QUEUE.receive() == Err(preempt::QueueError::InterruptContext);
    ISR_CONTEXT_OK.store(context_ok, Ordering::SeqCst);
    match QUEUE.send_from_isr(ISR_MESSAGE) {
        Ok(()) => ISR_WAKE_OK.store(true, Ordering::SeqCst),
        Err(preempt::QueueError::Full) => ISR_FULL_OK.store(true, Ordering::SeqCst),
        Err(_) => {}
    }
}

fn finish() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);

    let len = RECEIVED_LEN.load(Ordering::SeqCst) as usize;
    let mut values = [0u32; 5];
    for (index, slot) in values.iter_mut().enumerate() {
        if index < len && index < RECEIVED.len() {
            *slot = RECEIVED[index].load(Ordering::SeqCst);
        }
    }
    let order_ok = len == EXPECTED.len() && values == EXPECTED;
    let isr_ok = ISR_FULL_OK.load(Ordering::SeqCst)
        && ISR_WAKE_OK.load(Ordering::SeqCst)
        && ISR_CONTEXT_OK.load(Ordering::SeqCst);
    let blocking_ok = LOW_SEND_DONE.load(Ordering::SeqCst) && HIGH_DONE.load(Ordering::SeqCst);
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let pass = order_ok && isr_ok && blocking_ok && selftests_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Queue values   : len={} values=({},{},{},{},{})",
            len, values[0], values[1], values[2], values[3], values[4]
        );
        let _ = writeln!(
            console,
            "Queue checks   : order={} isr_full={} isr_wake={} isr_context={} blocking={} selftests={}",
            order_ok,
            ISR_FULL_OK.load(Ordering::SeqCst),
            ISR_WAKE_OK.load(Ordering::SeqCst),
            ISR_CONTEXT_OK.load(Ordering::SeqCst),
            blocking_ok,
            selftests_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-PREEMPT-QUEUE RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-PREEMPT-QUEUE RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

extern "C" fn task_high(_arg: u32) -> ! {
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);
    let mut received = 0usize;
    while received < EXPECTED.len() {
        match QUEUE.receive() {
            Ok(value) => {
                record(value);
                received += 1;
                if received == 1 {
                    // Let LOW fill the queue and block on a full send.
                    let _ = preempt::sleep(HIGH_SLEEP_TICKS);
                }
            }
            Err(_) => finish(),
        }
    }
    HIGH_DONE.store(true, Ordering::SeqCst);
    finish();
}

extern "C" fn task_low(_arg: u32) -> ! {
    // HIGH is already blocked receiving, so this send wakes it and HIGH
    // preempts LOW to receive the message.
    if QUEUE.send(10).is_err() {
        finish();
    }
    // HIGH sleeps for 3 ticks; fill the two-entry queue while it sleeps.
    if QUEUE.send(20).is_err() || QUEUE.send(30).is_err() {
        finish();
    }
    // Queue is full: a non-blocking send from Timer0 must return Full.
    ISR_ARMED.store(true, Ordering::SeqCst);
    NVIC::pend(Interrupt::Timer0);
    // This send blocks LOW until HIGH wakes and dequeues a message.
    let sent = QUEUE.send(40);
    LOW_SEND_DONE.store(sent.is_ok(), Ordering::SeqCst);
    // HIGH is blocked receiving again; the next Timer0 send must enqueue the
    // message and wake HIGH.
    ISR_ARMED.store(true, Ordering::SeqCst);
    NVIC::pend(Interrupt::Timer0);
    loop {
        let _ = preempt::sleep(LONG_SLEEP_TICKS);
    }
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-PREEMPT-QUEUE RESULT: FAIL (stage {})", stage);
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

    timer0::stop_and_clear();
    // SAFETY: the platform self-test masked Timer0 before returning; this
    // scenario now owns the NVIC line and only pends it synchronously from
    // LOW, while the handler clears the timer.
    unsafe {
        NVIC::unmask(Interrupt::Timer0);
    }

    let _ = writeln!(
        console,
        "Boot stage     : starting preemptive message-queue scenario"
    );

    // SAFETY: `main` runs once; each static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_high: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_HIGH)).0 };
    // SAFETY: as above, `STACK_LOW` is borrowed once for LOW.
    let stack_low: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_LOW)).0 };

    if preempt::spawn(stack_low, task_low, 0, LOW_PRIORITY).is_err() {
        fail(1);
    }
    if preempt::spawn(stack_high, task_high, 1, HIGH_PRIORITY).is_err() {
        fail(2);
    }

    preempt::start()
}
