#![no_std]
#![no_main]

//! Milestone 4 preemptive yield test image for QEMU MPS2 AN386.
//!
//! Two tasks with static 8-byte-aligned 4 KiB stacks run on PSP and switch
//! through PendSV only when they yield. Each task records its order and probes
//! callee-saved integer and FPU registers across every switch. The last task
//! verifies alternation, register preservation, PSP use, and FP context state.

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};

use cortex_m::register::control;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::selftest::KERNEL_CASES;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer::{self, SysTickClock};
use mps2_an386::uart::with_console;

const ITERATIONS: u32 = 8;
const LOG_CAPACITY: usize = (ITERATIONS * 2) as usize;

#[repr(align(8))]
struct AlignedStack([u32; 1024]);

static mut STACK_A: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_B: AlignedStack = AlignedStack([0; 1024]);

static ORDER: [AtomicU8; LOG_CAPACITY] = [const { AtomicU8::new(0) }; LOG_CAPACITY];
static ORDER_LEN: AtomicU32 = AtomicU32::new(0);
static ERRORS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static DONE_COUNT: AtomicU32 = AtomicU32::new(0);

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    preempt::set_tick(now);
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
}

fn record(id: u8) {
    let index = ORDER_LEN.fetch_add(1, Ordering::SeqCst) as usize;
    if index < ORDER.len() {
        ORDER[index].store(id, Ordering::SeqCst);
    }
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
    let errors_a = ERRORS[0].load(Ordering::SeqCst);
    let errors_b = ERRORS[1].load(Ordering::SeqCst);
    let len = ORDER_LEN.load(Ordering::SeqCst) as usize;
    let mut order_ok = len == LOG_CAPACITY;
    for (index, entry) in ORDER.iter().enumerate().take(LOG_CAPACITY) {
        if entry.load(Ordering::SeqCst) != (index & 1) as u8 {
            order_ok = false;
        }
    }
    let registers_ok = errors_a == 0 && errors_b == 0;
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();

    with_console(|console| {
        let _ = writeln!(
            console,
            "Yield scenario : order_len={} errors_a=0x{:08X} errors_b=0x{:08X}",
            len, errors_a, errors_b
        );
        let _ = writeln!(
            console,
            "Yield checks   : order={} registers={} selftests={}",
            order_ok, registers_ok, selftests_ok
        );
        if order_ok && registers_ok && selftests_ok {
            let _ = writeln!(console, "QEMU-PREEMPT-YIELD RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-PREEMPT-YIELD RESULT: FAIL");
        }
    });

    if order_ok && registers_ok && selftests_ok {
        semihosting::exit(0);
    }
    semihosting::exit(1);
}

extern "C" fn task_a(arg: u32) -> ! {
    let id = arg as u8;
    let mut errors = control_errors();
    for _ in 0..ITERATIONS {
        record(id);
        errors |= qemu_m3::preempt_test::probe_yield();
    }
    ERRORS[arg as usize].store(errors, Ordering::SeqCst);
    if DONE_COUNT.fetch_add(1, Ordering::SeqCst) == 1 {
        finish();
    }
    loop {
        preempt::yield_now();
    }
}

extern "C" fn task_b(arg: u32) -> ! {
    task_a(arg)
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-PREEMPT-YIELD RESULT: FAIL (stage {})", stage);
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
        "Boot stage     : starting preemptive yield scenario"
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

    let _clock = SysTickClock::new();
    preempt::start()
}
