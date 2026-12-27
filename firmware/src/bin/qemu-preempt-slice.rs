#![no_std]
#![no_main]

//! Milestone 4 preemptive time-slicing test image for QEMU MPS2 AN386.
//!
//! Two tasks with static 8-byte-aligned 4 KiB stacks never yield. SysTick
//! pends PendSV every 5 ms, and PendSV switches tasks through `Schedule`.
//! Each task keeps known values in `r4`..`r11` and `s16`..`s31` while spinning,
//! and verifies progress and register preservation after the run.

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

const SLICE_TICKS: u32 = 5;
const WATCHDOG_TICKS: u32 = 300;
const PROBES: u32 = 4;
const SPIN_ITERATIONS: u32 = 3_000_000;

#[repr(align(8))]
struct AlignedStack([u32; 1024]);

static mut STACK_A: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_B: AlignedStack = AlignedStack([0; 1024]);

static SLICING_ACTIVE: AtomicBool = AtomicBool::new(false);
static SLICE_REQUESTS: AtomicU32 = AtomicU32::new(0);
static PROGRESS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static ERRORS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static DONE_COUNT: AtomicU32 = AtomicU32::new(0);

fn fail_timeout() -> ! {
    SLICING_ACTIVE.store(false, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-PREEMPT-SLICE RESULT: FAIL (watchdog timeout)"
        );
    });
    semihosting::exit(1)
}

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    preempt::set_tick(now);
    if !SLICING_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    if now.is_multiple_of(SLICE_TICKS) {
        SLICE_REQUESTS.fetch_add(1, Ordering::Relaxed);
        preempt::request_switch();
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
    SLICING_ACTIVE.store(false, Ordering::SeqCst);
    let progress_a = PROGRESS[0].load(Ordering::SeqCst);
    let progress_b = PROGRESS[1].load(Ordering::SeqCst);
    let errors_a = ERRORS[0].load(Ordering::SeqCst);
    let errors_b = ERRORS[1].load(Ordering::SeqCst);
    let slices = SLICE_REQUESTS.load(Ordering::SeqCst);
    let ticks = timer::now();
    let progress_ok = progress_a == PROBES && progress_b == PROBES;
    let registers_ok = errors_a == 0 && errors_b == 0;
    let slicing_ok = slices > 0 && ticks >= SLICE_TICKS;
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();

    with_console(|console| {
        let _ = writeln!(
            console,
            "Slice scenario : progress_a={} progress_b={} slices={} ticks={}",
            progress_a, progress_b, slices, ticks
        );
        let _ = writeln!(
            console,
            "Slice checks   : progress={} registers={} slicing={} selftests={}",
            progress_ok, registers_ok, slicing_ok, selftests_ok
        );
        let _ = writeln!(
            console,
            "Slice errors   : errors_a=0x{:08X} errors_b=0x{:08X}",
            errors_a, errors_b
        );
        if progress_ok && registers_ok && slicing_ok && selftests_ok {
            let _ = writeln!(console, "QEMU-PREEMPT-SLICE RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-PREEMPT-SLICE RESULT: FAIL");
        }
    });

    if progress_ok && registers_ok && slicing_ok && selftests_ok {
        semihosting::exit(0);
    }
    semihosting::exit(1);
}

extern "C" fn task_a(arg: u32) -> ! {
    let id = arg as usize;
    // Enable time slicing only once a task is running on PSP, so SysTick can
    // never pend PendSV before the first task context exists.
    SLICING_ACTIVE.store(true, Ordering::SeqCst);
    let mut errors = control_errors();
    for _ in 0..PROBES {
        PROGRESS[id].fetch_add(1, Ordering::SeqCst);
        errors |= qemu_m3::preempt_test::probe_spin(SPIN_ITERATIONS);
    }
    errors |= control_errors();
    ERRORS[id].store(errors, Ordering::SeqCst);
    if DONE_COUNT.fetch_add(1, Ordering::SeqCst) == 1 {
        finish();
    }
    loop {
        core::hint::spin_loop();
    }
}

extern "C" fn task_b(arg: u32) -> ! {
    task_a(arg)
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-PREEMPT-SLICE RESULT: FAIL (stage {})", stage);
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
        "Boot stage     : starting preemptive time-slice scenario"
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
