#![no_std]
#![no_main]

//! Milestone 4 preemptive ISR-sleep test image.
//!
//! HIGH (priority 2) blocks receiving from an empty queue. LOW (priority 0)
//! pends Timer0 and records `sleep(50)` inside one critical section. The
//! Timer0 handler sends a message with `send_from_isr`, which wakes HIGH.
//! Because `send_from_isr` must only pend PendSV and must not overwrite the
//! pending `Sleep` action, LOW must stay asleep for at least 50 ticks while
//! HIGH receives the message and then blocks again. The image fails if the
//! interrupt's send loses LOW's sleep.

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

const SLEEP_TICKS: u32 = 50;
const WATCHDOG_TICKS: u32 = 300;

const ISR_MESSAGE: u32 = 0x5A;

#[repr(align(128))]
struct AlignedStack([u32; 1024]);

static mut STACK_HIGH: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_LOW: AlignedStack = AlignedStack([0; 1024]);

static QUEUE: preempt::Queue<1> = preempt::Queue::new();

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
static ISR_ARMED: AtomicBool = AtomicBool::new(false);
static ISR_SENT: AtomicBool = AtomicBool::new(false);
static HIGH_RECEIVED: AtomicBool = AtomicBool::new(false);
static LOW_START_TICK: AtomicU32 = AtomicU32::new(0);
static LOW_WAKE_TICK: AtomicU32 = AtomicU32::new(0);

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-PREEMPT-ISR-SLEEP RESULT: FAIL (watchdog timeout)"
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
    if QUEUE.send_from_isr(ISR_MESSAGE).is_ok() {
        ISR_SENT.store(true, Ordering::SeqCst);
    }
}

fn finish() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);

    let start = LOW_START_TICK.load(Ordering::SeqCst);
    let wake = LOW_WAKE_TICK.load(Ordering::SeqCst);
    let delta = wake.wrapping_sub(start);
    let slept_ok = delta >= SLEEP_TICKS;
    let isr_ok = ISR_SENT.load(Ordering::SeqCst) && HIGH_RECEIVED.load(Ordering::SeqCst);
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let pass = slept_ok && isr_ok && selftests_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Isr sleep      : start={} wake={} delta={} requested={}",
            start, wake, delta, SLEEP_TICKS
        );
        let _ = writeln!(
            console,
            "Isr sleep checks: isr={} high_received={} slept={} selftests={}",
            ISR_SENT.load(Ordering::SeqCst),
            HIGH_RECEIVED.load(Ordering::SeqCst),
            slept_ok,
            selftests_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-PREEMPT-ISR-SLEEP RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-PREEMPT-ISR-SLEEP RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

extern "C" fn task_high(_arg: u32) -> ! {
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);
    match QUEUE.receive() {
        Ok(ISR_MESSAGE) => {
            HIGH_RECEIVED.store(true, Ordering::SeqCst);
        }
        _ => finish(),
    }
    // Block again so LOW can resume when its 50-tick sleep expires.
    let _ = QUEUE.receive();
    finish()
}

extern "C" fn task_low(_arg: u32) -> ! {
    // HIGH is already blocked receiving on the empty queue. Pending Timer0
    // and recording sleep in one kernel-aware BASEPRI critical section
    // guarantees the kernel-aware Timer0 interrupt cannot run before the Sleep
    // action has been recorded; urgent interrupts remain enabled.
    let start = cortex_m_arch::interrupt::critical_section(|| {
        let start = preempt::now();
        ISR_ARMED.store(true, Ordering::SeqCst);
        NVIC::pend(Interrupt::Timer0);
        let _ = preempt::sleep(SLEEP_TICKS);
        start
    });
    let wake = preempt::now();
    LOW_START_TICK.store(start, Ordering::SeqCst);
    LOW_WAKE_TICK.store(wake, Ordering::SeqCst);
    finish()
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-PREEMPT-ISR-SLEEP RESULT: FAIL (stage {})",
            stage
        );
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
        "Boot stage     : starting preemptive ISR-sleep scenario"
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
