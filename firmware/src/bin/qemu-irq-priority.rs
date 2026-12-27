#![no_std]
#![no_main]

//! Interrupt priority-level test image for QEMU MPS2 AN386.
//!
//! Timer1 is configured at the urgent priority (`0x40`) and Timer0 at the
//! kernel-aware priority (`0x80`). A task enters the preemptive kernel's
//! `BASEPRI` critical section, pends both timer interrupts, and verifies that:
//!
//! - Timer1 runs while `BASEPRI` is still `0x80`, records that it is in urgent
//!   context, and sees that Timer0 has not run yet. Every kernel call it makes
//!   returns the corresponding urgent-context error (or a neutral read-only
//!   value) without touching scheduler state.
//! - Timer0 remains pending for the whole critical section and runs only after
//!   the critical section ends, with `BASEPRI` restored to `0`, in kernel-aware
//!   context. It can use the non-blocking `send_from_isr` queue API while
//!   blocking kernel calls return `InterruptContext`.
//!
//! The task then receives the message sent by Timer0 and reports PASS only if
//! every ordering, priority, masking, context, and self-test check passed.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::peripheral::NVIC;
use cortex_m::register::basepri;
use cortex_m_arch::interrupt as arch_interrupt;
use cortex_m_arch::interrupt::BASEPRI_THRESHOLD;
use cortex_m_arch::preempt;
use cortex_m_arch::waker::AsyncWakerData;
use cortex_m_rt::{entry, exception};
use kernel::async_exec::WakeSet;
use kernel::diag::DIAGNOSTICS;
use kernel::event::{EventError, EventWaitMode};
use kernel::selftest::KERNEL_CASES;
use kernel::task::TaskId;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::timer0;
use mps2_an386::timer1;
use mps2_an386::uart::with_console;
use mps2_an386::Interrupt;

const WATCHDOG_TICKS: u32 = 300;
const KERNEL_MESSAGE: u32 = 0x55;

#[repr(align(32))]
struct AlignedStack([u32; 1024]);

static mut STACK_MAIN: AlignedStack = AlignedStack([0; 1024]);
static mut URGENT_SPAWN_STACK: AlignedStack = AlignedStack([0; 1024]);

static QUEUE: preempt::Queue<1> = preempt::Queue::new();
static MUTEX: preempt::Mutex = preempt::Mutex::new();
static URGENT_WAKE_SET: WakeSet = WakeSet::new();
static URGENT_WAKER: AsyncWakerData = AsyncWakerData::new(&URGENT_WAKE_SET, 0);
static EVENT: preempt::Event = preempt::Event::new();
static TIMER: preempt::Timer = preempt::Timer::new();

fn noop_timer_callback(_id: preempt::TimerId) {}

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
static URGENT_COUNT: AtomicU32 = AtomicU32::new(0);
static KERNEL_COUNT: AtomicU32 = AtomicU32::new(0);
static URGENT_BASE_PRIORITY: AtomicU32 = AtomicU32::new(0);
static KERNEL_BASE_PRIORITY: AtomicU32 = AtomicU32::new(0);
static URGENT_SAW_KERNEL: AtomicBool = AtomicBool::new(false);
static KERNEL_SAW_URGENT: AtomicBool = AtomicBool::new(false);
static URGENT_CHECKS_OK: AtomicBool = AtomicBool::new(false);
static KERNEL_CHECKS_OK: AtomicBool = AtomicBool::new(false);

extern "C" fn urgent_spawn_entry(_arg: u32) -> ! {
    loop {
        cortex_m::asm::wfi();
    }
}

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(console, "QEMU-IRQ-PRIORITY RESULT: FAIL (watchdog timeout)");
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

    let context_ok = preempt::in_interrupt() && !preempt::in_urgent_interrupt();
    let priority_ok = basepri::read() == 0;
    let saw_urgent = URGENT_COUNT.load(Ordering::SeqCst) == 1;
    if saw_urgent {
        KERNEL_SAW_URGENT.store(true, Ordering::SeqCst);
    }
    // Blocking kernel calls are rejected in kernel-aware context.
    let blocking_ok = QUEUE.send(0) == Err(preempt::QueueError::InterruptContext)
        && QUEUE.receive() == Err(preempt::QueueError::InterruptContext)
        && MUTEX.lock() == Err(preempt::MutexError::InterruptContext)
        && TIMER.start_one_shot(1, noop_timer_callback)
            == Err(preempt::TimerError::InterruptContext)
        && TIMER.stop() == Err(preempt::TimerError::InterruptContext)
        && TIMER.info().is_none()
        && preempt::try_exit() == Err(preempt::ExitError::InterruptContext);
    let send_ok = QUEUE.send_from_isr(KERNEL_MESSAGE).is_ok();
    let count_ok = preempt::task_count() == 1;

    KERNEL_BASE_PRIORITY.store(u32::from(basepri::read()), Ordering::SeqCst);
    KERNEL_COUNT.fetch_add(1, Ordering::SeqCst);
    KERNEL_CHECKS_OK.store(
        context_ok && priority_ok && saw_urgent && blocking_ok && send_ok && count_ok,
        Ordering::SeqCst,
    );
}

#[cortex_m_rt::interrupt]
fn TIMER1() {
    if !SCENARIO_ACTIVE.load(Ordering::Relaxed) {
        timer1::stop_and_clear();
        return;
    }
    timer1::stop_and_clear();

    let priority = basepri::read();
    URGENT_BASE_PRIORITY.store(u32::from(priority), Ordering::SeqCst);

    let context_ok = preempt::in_interrupt()
        && preempt::in_urgent_interrupt()
        && arch_interrupt::in_urgent_interrupt();
    let priority_ok = priority == BASEPRI_THRESHOLD;
    let saw_kernel = KERNEL_COUNT.load(Ordering::SeqCst) != 0;
    if saw_kernel {
        URGENT_SAW_KERNEL.store(true, Ordering::SeqCst);
    }

    // Every kernel entry point that can fail must reject urgent context before
    // touching the runtime.
    let queue_ok = QUEUE.send(0) == Err(preempt::QueueError::UrgentContext)
        && QUEUE.receive() == Err(preempt::QueueError::UrgentContext)
        && QUEUE.send_from_isr(0) == Err(preempt::QueueError::UrgentContext)
        && QUEUE.try_send(0) == Err(preempt::QueueError::UrgentContext);
    let mutex_ok = MUTEX.lock() == Err(preempt::MutexError::UrgentContext)
        && MUTEX.unlock() == Err(preempt::MutexError::UrgentContext);
    // An async waker must reject an urgent wake completely: no WakeSet bit is
    // set and the async wake channel is not touched.
    URGENT_WAKER.waker().wake();
    let async_ok = !URGENT_WAKE_SET.has_pending()
        && preempt::signal_async_wake() == Err(preempt::QueueError::UrgentContext);
    let event_ok = EVENT.set(1) == Err(EventError::UrgentContext)
        && EVENT.clear(1) == Err(EventError::UrgentContext)
        && EVENT.wait(1, EventWaitMode::Any) == Err(EventError::UrgentContext)
        && EVENT.wait_timeout(1, EventWaitMode::Any, 1) == Err(EventError::UrgentContext)
        && EVENT.bits() == 0
        && EVENT.waiter_count() == 0;
    let timer_ok = TIMER.start_one_shot(1, noop_timer_callback)
        == Err(preempt::TimerError::UrgentContext)
        && TIMER.start_periodic(1, noop_timer_callback) == Err(preempt::TimerError::UrgentContext)
        && TIMER.stop() == Err(preempt::TimerError::UrgentContext)
        && TIMER.info().is_none()
        && !TIMER.is_active();
    let exit_ok = preempt::try_exit() == Err(preempt::ExitError::UrgentContext);
    let task_ok = preempt::sleep(1) == Err(preempt::TaskContextError::UrgentContext)
        && preempt::yield_now() == Err(preempt::TaskContextError::UrgentContext)
        && preempt::on_tick(1) == Err(preempt::TaskContextError::UrgentContext)
        && preempt::reset_tick() == Err(preempt::TaskContextError::UrgentContext)
        && preempt::try_start() == Err(preempt::StartError::UrgentContext);
    // SAFETY: the urgent handler runs only once during this scenario, so this
    // static stack is borrowed exactly once. `spawn` rejects urgent context
    // before reading or writing the stack slice.
    let spawn_ok = {
        let stack: &'static mut [u32] =
            unsafe { &mut (*core::ptr::addr_of_mut!(URGENT_SPAWN_STACK)).0 };
        preempt::spawn(stack, urgent_spawn_entry, 0, 0) == Err(preempt::SpawnError::UrgentContext)
    };
    // Read-only accessors return neutral values without borrowing the runtime.
    let read_only_ok = preempt::task_count() == 0
        && preempt::task_info(TaskId::from_index(0)).is_none()
        && preempt::idle_switches() == 0
        && preempt::idle_cpu_ticks() == 0;

    URGENT_COUNT.fetch_add(1, Ordering::SeqCst);
    URGENT_CHECKS_OK.store(
        context_ok
            && priority_ok
            && !saw_kernel
            && queue_ok
            && mutex_ok
            && async_ok
            && event_ok
            && timer_ok
            && exit_ok
            && task_ok
            && spawn_ok
            && read_only_ok,
        Ordering::SeqCst,
    );
}

fn finish(passed: bool, urgent_inside: bool, kernel_inside: bool) -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);

    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let errors_ok = snapshot.error_count == 0;
    let urgent_count = URGENT_COUNT.load(Ordering::SeqCst);
    let kernel_count = KERNEL_COUNT.load(Ordering::SeqCst);
    let urgent_priority = URGENT_BASE_PRIORITY.load(Ordering::SeqCst);
    let kernel_priority = KERNEL_BASE_PRIORITY.load(Ordering::SeqCst);
    let urgent_ok = URGENT_CHECKS_OK.load(Ordering::SeqCst);
    let kernel_ok = KERNEL_CHECKS_OK.load(Ordering::SeqCst);
    let order_ok =
        !URGENT_SAW_KERNEL.load(Ordering::SeqCst) && KERNEL_SAW_URGENT.load(Ordering::SeqCst);
    let masking_ok = urgent_inside
        && !kernel_inside
        && urgent_priority == u32::from(BASEPRI_THRESHOLD)
        && kernel_priority == 0;
    // Only receive when Timer0 reported a successful send; receiving from an
    // empty queue would block and hide the failure behind the watchdog.
    let queue_ok = if kernel_ok && kernel_count == 1 {
        QUEUE.receive() == Ok(KERNEL_MESSAGE)
    } else {
        false
    };
    let pass = passed
        && selftests_ok
        && errors_ok
        && urgent_count == 1
        && kernel_count == 1
        && urgent_ok
        && kernel_ok
        && order_ok
        && masking_ok
        && queue_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Irq priority   : urgent={} kernel={} urgent_basepri=0x{:02X} kernel_basepri=0x{:02X}",
            urgent_count, kernel_count, urgent_priority, kernel_priority
        );
        let _ = writeln!(
            console,
            "Irq checks     : urgent_ran_in_cs={} kernel_waited={} order={} urgent_ctx={} kernel_ctx={} queue={} selftests={}",
            urgent_inside,
            !kernel_inside,
            order_ok,
            urgent_ok,
            kernel_ok,
            queue_ok,
            selftests_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-IRQ-PRIORITY RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-IRQ-PRIORITY RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

extern "C" fn task_main(_arg: u32) -> ! {
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);

    let mut urgent_inside = false;
    let mut kernel_inside = false;

    // Hold the same BASEPRI critical section used by the preemptive kernel.
    // Urgent Timer1 must run inside it; kernel-aware Timer0 must stay pending
    // until the section ends.
    arch_interrupt::critical_section(|| {
        NVIC::pend(Interrupt::Timer1);
        NVIC::pend(Interrupt::Timer0);

        let mut spins = 0u32;
        while URGENT_COUNT.load(Ordering::SeqCst) == 0 && spins < 1_000_000 {
            spins += 1;
            cortex_m::asm::nop();
        }
        urgent_inside = URGENT_COUNT.load(Ordering::SeqCst) == 1;
        kernel_inside = KERNEL_COUNT.load(Ordering::SeqCst) != 0;
    });

    let mut spins = 0u32;
    while KERNEL_COUNT.load(Ordering::SeqCst) == 0 && spins < 1_000_000 {
        spins += 1;
        cortex_m::asm::nop();
    }

    let passed = !preempt::in_interrupt() && !preempt::in_urgent_interrupt();
    finish(passed, urgent_inside, kernel_inside)
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-IRQ-PRIORITY RESULT: FAIL (stage {})", stage);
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
    timer1::stop_and_clear();
    NVIC::unpend(Interrupt::Timer0);
    NVIC::unpend(Interrupt::Timer1);
    // SAFETY: the platform self-test masked Timer0 and no earlier code enabled
    // Timer1; this scenario owns both NVIC lines and pends them synchronously
    // from task context, while the handlers clear the timer sources.
    unsafe {
        NVIC::unmask(Interrupt::Timer0);
        NVIC::unmask(Interrupt::Timer1);
    }

    let _ = writeln!(
        console,
        "Boot stage     : starting interrupt priority scenario"
    );

    // SAFETY: `main` runs once; `STACK_MAIN` is a static stack borrowed exactly
    // once here and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_main: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_MAIN)).0 };
    if preempt::spawn(stack_main, task_main, 0, preempt::DEFAULT_PRIORITY).is_err() {
        fail(1);
    }

    preempt::start()
}
