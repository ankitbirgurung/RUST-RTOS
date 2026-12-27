#![no_std]
#![no_main]

//! Milestone 4 preemptive stack-overflow detection test image for QEMU MPS2 AN386.
//!
//! Task A deliberately overwrites the canary word at the low end of its own
//! usable static 4 KiB stack (immediately above the 32-byte MPU guard) and
//! then yields. `PendSV` checks the outgoing stack's canary and saved PSP
//! before switching, so the damage must be reported as
//! `FaultCode::StackOverflow` with task A's ID and the system must halt before
//! task B ever runs. Task B prints a failure and exits nonzero if it is ever
//! scheduled, so this image passes only when the overflow is detected.
//!
//! This image preserves the after-the-fact canary detector: writing the
//! accessible canary word does not touch the no-access guard below it, so the
//! switch-time check (not the MPU guard) must catch it. The separate
//! `qemu-mpu-guard` image exercises the MPU guard fault path.

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m_arch::fault::{self, StackOverflowInfo};
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::{ErrorCode, FaultCode, KernelError, DIAGNOSTICS};
use kernel::selftest::KERNEL_CASES;
use kernel::stack::{StackCheckError, MPU_GUARD_WORDS};
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer::{self, SysTickClock};
use mps2_an386::uart::with_console;

/// Value written over the canary to simulate a stack overflow.
const DAMAGED_CANARY: u32 = 0xDEAD_BEE0;

const STACK_WORDS: usize = 1024;

#[repr(align(32))]
struct AlignedStack([u32; STACK_WORDS]);

static mut STACK_A: AlignedStack = AlignedStack([0; STACK_WORDS]);
static mut STACK_B: AlignedStack = AlignedStack([0; STACK_WORDS]);

static STACK_A_CANARY: AtomicU32 = AtomicU32::new(0);
static EXPECTED_TASK_ID: AtomicU32 = AtomicU32::new(u32::MAX);

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = preempt::on_tick(now);
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-PREEMPT-OVERFLOW RESULT: FAIL (stage {})",
            stage
        );
    });
    semihosting::exit(1)
}

fn report_overflow(info: &StackOverflowInfo) {
    let expected_task_id = EXPECTED_TASK_ID.load(Ordering::SeqCst);
    let bounds_len = info.bounds_high.wrapping_sub(info.bounds_low);
    let sp_in_bounds = info.saved_sp >= info.bounds_low && info.saved_sp < info.bounds_high;
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let report_ok = info.fault_code == FaultCode::StackOverflow
        && info.code == ErrorCode::FaultStackOverflow
        && info.task_id == expected_task_id
        && info.reason == StackCheckError::CanaryCorrupted
        && info.canary == DAMAGED_CANARY
        && info.bounds_high > info.bounds_low
        && bounds_len == ((STACK_WORDS - MPU_GUARD_WORDS) as u32) * 4
        && sp_in_bounds;
    let diagnostics_ok = snapshot.last_fault_code == Some(FaultCode::StackOverflow)
        && snapshot.last_fault
            == Some(KernelError::new(
                ErrorCode::FaultStackOverflow,
                expected_task_id,
            ));
    let pass = report_ok && diagnostics_ok && selftests_ok;

    with_console(|console| {
        let _ = info.write_to(console);
        let _ = writeln!(
            console,
            "Overflow checks: report={} diagnostics={} selftests={}",
            report_ok, diagnostics_ok, selftests_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-PREEMPT-OVERFLOW RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-PREEMPT-OVERFLOW RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1);
}

extern "C" fn task_a(_arg: u32) -> ! {
    let canary_addr = STACK_A_CANARY.load(Ordering::SeqCst) as *mut u32;
    // SAFETY: `canary_addr` is the low word of `STACK_A`'s usable stack (the
    // word immediately above the 32-byte MPU guard), moved into `spawn` for
    // this task. This write is an intentional test of after-the-fact overflow
    // detection: it simulates a task overwriting its own stack canary before
    // the next PendSV switch checks it without touching the MPU guard below.
    unsafe {
        core::ptr::write_volatile(canary_addr, DAMAGED_CANARY);
    }
    loop {
        let _ = preempt::yield_now();
    }
}

extern "C" fn task_b(_arg: u32) -> ! {
    // Reaching task B means the corrupted canary on task A was not detected.
    fail(1)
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
        "Boot stage     : starting preemptive overflow scenario"
    );

    // Override the default reporter so a correctly reported overflow prints the
    // PASS marker and exits 0. Any other fatal path still exits nonzero.
    fault::set_stack_overflow_reporter(report_overflow);

    // Record the canary address (the first usable word after the MPU guard)
    // before moving the stack into `spawn`; task A uses it to damage the
    // canary on purpose.
    // SAFETY: `main` runs once and only creates a raw pointer here; the stack
    // is not borrowed or dereferenced through it until task A runs after
    // `spawn` has moved the stack for `'static`.
    let stack_a_canary = unsafe { core::ptr::addr_of_mut!(STACK_A.0[MPU_GUARD_WORDS]) as *mut u32 };
    STACK_A_CANARY.store(stack_a_canary as u32, Ordering::SeqCst);

    // SAFETY: `main` runs once; `STACK_A` is a static stack borrowed exactly
    // once here and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_a: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_A)).0 };
    // SAFETY: as above, `STACK_B` is borrowed once for task B.
    let stack_b: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_B)).0 };

    let Ok(task_a_id) = preempt::spawn(stack_a, task_a, 0, preempt::DEFAULT_PRIORITY) else {
        fail(2);
    };
    if preempt::spawn(stack_b, task_b, 1, preempt::DEFAULT_PRIORITY).is_err() {
        fail(3);
    }
    EXPECTED_TASK_ID.store(task_a_id.index() as u32, Ordering::SeqCst);

    let _clock = SysTickClock::new();
    preempt::start()
}
