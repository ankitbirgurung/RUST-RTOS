#![no_std]
#![no_main]

//! Milestone 4 preemptive sleep and idle test image for QEMU MPS2 AN386.
//!
//! Two tasks on static 128-byte-aligned 4 KiB stacks sleep for different
//! durations while the built-in idle task runs `WFI` whenever no task is ready.
//! SysTick updates the preemptive runtime's tick and pends `PendSV` every
//! tick, so deadlines wake tasks and the image checks each wake-up time.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::register::control;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::selftest::KERNEL_CASES;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;

const WATCHDOG_TICKS: u32 = 300;
const TOLERANCE: u32 = 3;

#[repr(align(512))]
struct AlignedStack([u32; 1024]);

static mut STACK_A: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_B: AlignedStack = AlignedStack([0; 1024]);

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static DONE_COUNT: AtomicU32 = AtomicU32::new(0);
static ERRORS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
// Slots: 0 = A first sleep, 1 = A second sleep, 2 = B first, 3 = B second.
static WAKE_TICKS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
static DELTAS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-PREEMPT-SLEEP RESULT: FAIL (watchdog timeout)"
        );
    });
    semihosting::exit(1)
}

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    // Records the tick and pends PendSV, which wakes expired sleepers and
    // wakes the idle task from WFI when it is waiting for a deadline.
    let _ = preempt::on_tick(now);
    if !SCENARIO_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    if now >= WATCHDOG_TICKS && DONE_COUNT.load(Ordering::Relaxed) < 2 {
        fail_timeout();
    }
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
}

fn control_errors() -> u32 {
    let mut errors = 0;
    let control = control::read();
    if control.spsel() != control::Spsel::Psp {
        errors |= 1 << 24;
    }
    if control.fpca() != control::Fpca::Active {
        errors |= 1 << 25;
    }
    errors
}

fn finish() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    let errors_a = ERRORS[0].load(Ordering::SeqCst);
    let errors_b = ERRORS[1].load(Ordering::SeqCst);
    let wake = [
        WAKE_TICKS[0].load(Ordering::SeqCst),
        WAKE_TICKS[1].load(Ordering::SeqCst),
        WAKE_TICKS[2].load(Ordering::SeqCst),
        WAKE_TICKS[3].load(Ordering::SeqCst),
    ];
    let deltas = [
        DELTAS[0].load(Ordering::SeqCst),
        DELTAS[1].load(Ordering::SeqCst),
        DELTAS[2].load(Ordering::SeqCst),
        DELTAS[3].load(Ordering::SeqCst),
    ];
    let idle = preempt::idle_switches();
    let timing_ok = errors_a == 0 && errors_b == 0;
    let order_ok = wake[0] < wake[2] && wake[2] < wake[3] && wake[0] < wake[1];
    let idle_ok = idle > 0;
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();

    with_console(|console| {
        let _ = writeln!(
            console,
            "Sleep scenario : deltas=({},{},{},{}) wake=({},{},{},{}) idle={}",
            deltas[0], deltas[1], deltas[2], deltas[3], wake[0], wake[1], wake[2], wake[3], idle
        );
        let _ = writeln!(
            console,
            "Sleep checks   : timing={} order={} idle={} selftests={}",
            timing_ok, order_ok, idle_ok, selftests_ok
        );
        let _ = writeln!(
            console,
            "Sleep errors   : errors_a=0x{:08X} errors_b=0x{:08X}",
            errors_a, errors_b
        );
        if timing_ok && order_ok && idle_ok && selftests_ok {
            let _ = writeln!(console, "QEMU-PREEMPT-SLEEP RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-PREEMPT-SLEEP RESULT: FAIL");
        }
    });

    if timing_ok && order_ok && idle_ok && selftests_ok {
        semihosting::exit(0);
    }
    semihosting::exit(1);
}

fn timed_sleep(requested: u32, slot: usize, errors: &mut u32) {
    // Read the start tick and arm the sleep in one kernel-aware BASEPRI
    // critical section so a SysTick preemption cannot slip between the two and
    // inflate the measured delta. Urgent interrupts remain enabled. PendSV runs
    // as soon as the outer critical section ends.
    let start = cortex_m_arch::interrupt::critical_section(|| {
        let start = preempt::now();
        let _ = preempt::sleep(requested);
        start
    });
    let wake = preempt::now();
    let delta = wake.wrapping_sub(start);
    WAKE_TICKS[slot].store(wake, Ordering::SeqCst);
    DELTAS[slot].store(delta, Ordering::SeqCst);
    if delta < requested || delta > requested.saturating_add(TOLERANCE) {
        *errors |= 1 << (8 + slot);
    }
}

fn run_task(arg: u32, durations: [u32; 2], slots: [usize; 2]) -> ! {
    let id = arg as usize;
    let mut errors = control_errors();
    timed_sleep(durations[0], slots[0], &mut errors);
    timed_sleep(durations[1], slots[1], &mut errors);
    errors |= control_errors();
    ERRORS[id].store(errors, Ordering::SeqCst);
    if DONE_COUNT.fetch_add(1, Ordering::SeqCst) == 1 {
        finish();
    }
    // The first task to finish sleeps instead of spinning so the idle task
    // keeps running while the other task waits for its last deadline.
    loop {
        let _ = preempt::sleep(1_000);
    }
}

extern "C" fn task_a(arg: u32) -> ! {
    // Enable wake checks only after the first task is running on PSP, so no
    // PendSV can be pended before the first task context exists.
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);
    run_task(arg, [5, 3], [0, 1])
}

extern "C" fn task_b(arg: u32) -> ! {
    run_task(arg, [9, 2], [2, 3])
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-PREEMPT-SLEEP RESULT: FAIL (stage {})", stage);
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
        "Boot stage     : starting preemptive sleep scenario"
    );

    // SAFETY: `main` runs once; `STACK_A` is a static stack borrowed exactly
    // once here and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_a: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_A)).0 };
    // SAFETY: as above, `STACK_B` is borrowed once for task B.
    let stack_b: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_B)).0 };

    if preempt::spawn(stack_a, task_a, 0, preempt::DEFAULT_PRIORITY).is_err() {
        fail(1);
    }
    if preempt::spawn(stack_b, task_b, 1, preempt::DEFAULT_PRIORITY).is_err() {
        fail(2);
    }

    preempt::start()
}
