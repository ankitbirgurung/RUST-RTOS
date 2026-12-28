#![no_std]
#![no_main]

//! Stage 2 no-heap Rust async executor test image for QEMU MPS2 AN386.
//!
//! One preemptive task owns a fixed-capacity [`AsyncExecutor`] and two pinned
//! `async` futures. Each future waits for a Timer0 interrupt event. While both
//! futures are pending, the executor task blocks in `wait_async_wake()` instead
//! of spinning, so the built-in idle task runs `WFI`. The Timer0 handler stops
//! the timer, sets the event, and wakes the task through its static
//! [`AsyncWakerData`], which marks the wake bit and signals the preemptive
//! runtime. The image requires each future to be polled exactly twice (initial
//! poll plus the interrupt wake) and requires the idle task to have run while
//! the executor waited.

use core::fmt::Write;
use core::future::Future;
use core::pin::Pin;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use core::task::{Context, Poll};

use cortex_m::peripheral::NVIC;
use cortex_m_arch::preempt;
use cortex_m_arch::waker::AsyncWakerData;
use cortex_m_rt::{entry, exception};
use kernel::async_exec::{AsyncExecutor, PollOutcome, WakeSet};
use kernel::diag::DIAGNOSTICS;
use kernel::selftest::KERNEL_CASES;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::timer0;
use mps2_an386::uart::with_console;
use mps2_an386::Interrupt;

const WATCHDOG_TICKS: u32 = 300;
// 250_000 cycles at 25 MHz is 10 ms, leaving plenty of time for the executor
// task to block into the idle WFI path before the interrupt arrives.
const TIMER0_RELOAD: u32 = 250_000;

#[repr(align(128))]
struct AlignedStack([u32; 1024]);

static mut STACK_EXEC: AlignedStack = AlignedStack([0; 1024]);

static WAKE_SET: WakeSet = WakeSet::new();
static WAKER0: AsyncWakerData = AsyncWakerData::new(&WAKE_SET, 0);
static WAKER1: AsyncWakerData = AsyncWakerData::new(&WAKE_SET, 1);

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
static EVENT_READY: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
static POLLS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static ISR_COUNT: AtomicU32 = AtomicU32::new(0);
static WAITS: AtomicU32 = AtomicU32::new(0);

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(console, "QEMU-ASYNC-EXEC RESULT: FAIL (watchdog timeout)");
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
    let count = ISR_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
    match count {
        1 => {
            EVENT_READY[0].store(true, Ordering::Release);
            WAKER0.waker().wake();
        }
        2 => {
            EVENT_READY[1].store(true, Ordering::Release);
            WAKER1.waker().wake();
        }
        _ => {}
    }
}

/// Future that becomes ready when its interrupt event flag is set.
struct InterruptEvent {
    index: usize,
}

impl Future for InterruptEvent {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        let index = self.index;
        POLLS[index].fetch_add(1, Ordering::SeqCst);
        if EVENT_READY[index].load(Ordering::Acquire) {
            EVENT_READY[index].store(false, Ordering::Release);
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

async fn wait_event(index: usize) {
    InterruptEvent { index }.await;
}

fn finish() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    timer0::stop_and_clear();

    let polls0 = POLLS[0].load(Ordering::SeqCst);
    let polls1 = POLLS[1].load(Ordering::SeqCst);
    let waits = WAITS.load(Ordering::SeqCst);
    let isr_count = ISR_COUNT.load(Ordering::SeqCst);
    let idle = preempt::idle_switches();
    let events_consumed =
        !EVENT_READY[0].load(Ordering::SeqCst) && !EVENT_READY[1].load(Ordering::SeqCst);
    let polls_ok = polls0 == 2 && polls1 == 2;
    let wait_ok = waits == 2;
    let idle_ok = idle > 0;
    let isr_ok = isr_count == 2;
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let errors_ok = snapshot.error_count == 0;
    let pass =
        polls_ok && wait_ok && idle_ok && isr_ok && events_consumed && selftests_ok && errors_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Async exec     : polls=({},{}) waits={} isr={} idle={}",
            polls0, polls1, waits, isr_count, idle
        );
        let _ = writeln!(
            console,
            "Async checks   : polls={} waits={} isr={} idle={} events={} errors={} selftests={}",
            polls_ok, wait_ok, isr_ok, idle_ok, events_consumed, errors_ok, selftests_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-ASYNC-EXEC RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-ASYNC-EXEC RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-ASYNC-EXEC RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

extern "C" fn task_executor(_arg: u32) -> ! {
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);

    let mut executor = AsyncExecutor::<2>::new();
    let mut future0 = core::pin::pin!(wait_event(0));
    let mut future1 = core::pin::pin!(wait_event(1));
    if executor.register(future0.as_mut(), WAKER0.waker()).is_err() {
        fail(1);
    }
    if executor.register(future1.as_mut(), WAKER1.waker()).is_err() {
        fail(2);
    }

    loop {
        match executor.poll_ready(&WAKE_SET) {
            PollOutcome::Complete => break,
            PollOutcome::Pending => {
                let phase = WAITS.load(Ordering::SeqCst);
                if phase >= 2 {
                    fail(3);
                }
                WAITS.fetch_add(1, Ordering::SeqCst);
                timer0::init_periodic(TIMER0_RELOAD);
                if preempt::wait_async_wake().is_err() {
                    fail(4);
                }
            }
        }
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
    // scenario owns the NVIC line and its handler stops the timer after each
    // one-shot interrupt.
    unsafe {
        NVIC::unmask(Interrupt::Timer0);
    }

    let _ = writeln!(console, "Boot stage     : starting async executor scenario");

    // SAFETY: `main` runs once; `STACK_EXEC` is a static stack borrowed exactly
    // once here and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_exec: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_EXEC)).0 };
    if preempt::spawn(stack_exec, task_executor, 0, preempt::DEFAULT_PRIORITY).is_err() {
        fail(5);
    }

    preempt::start()
}
