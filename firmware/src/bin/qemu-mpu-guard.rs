#![no_std]
#![no_main]

//! MPU stack-guard test image for QEMU MPS2 AN386.
//!
//! Two tasks run on 512-byte-aligned static 4 KiB stacks. The higher-priority
//! task B runs first, verifies that its own 512-byte guard region is active,
//! and sleeps for 5 ticks so lower-priority task A can run. Task A then runs,
//! verifies that the MPU guard switched to its
//! region, and deliberately stores to the first word of that guard. The MPU
//! must raise `MemManage` with `DACCVIOL` and `MMARVALID` set and `MMFAR` equal
//! to task A's guard base before the write can modify memory. The custom fault
//! reporter validates the fault, the active MPU region, the diagnostics record,
//! and the boot self-tests, prints `QEMU-MPU-GUARD RESULT: PASS`, and exits 0.
//! If the store is allowed, task A prints `FAIL` and exits 1; task B prints
//! `FAIL` if it is ever scheduled again.

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m_arch::fault::{self, FaultInfo};
use cortex_m_arch::mpu;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::{ErrorCode, FaultCode, KernelError, DIAGNOSTICS};
use kernel::selftest::KERNEL_CASES;
use kernel::stack::{StackGuard, MPU_GUARD_BYTES};
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer::{self, SysTickClock};
use mps2_an386::uart::with_console;

const STACK_WORDS: usize = 1024;

#[repr(align(512))]
struct AlignedStack([u32; STACK_WORDS]);

static mut STACK_A: AlignedStack = AlignedStack([0; STACK_WORDS]);
static mut STACK_B: AlignedStack = AlignedStack([0; STACK_WORDS]);

static EXPECTED_GUARD_A: AtomicU32 = AtomicU32::new(0);
static EXPECTED_GUARD_B: AtomicU32 = AtomicU32::new(0);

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
        let _ = writeln!(console, "QEMU-MPU-GUARD RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

fn report_guard_fault(info: &FaultInfo) {
    let guard_a = EXPECTED_GUARD_A.load(Ordering::SeqCst);
    let expected_guard = StackGuard::new(guard_a, guard_a + MPU_GUARD_BYTES);
    let active_guard = mpu::guard_region();
    let mpu_ok = mpu::is_enabled() && active_guard == expected_guard;
    let fault_ok = info.fault_code == FaultCode::HardFault
        && info.code == ErrorCode::FaultMemManage
        && info.exception == "MemManage"
        && info.mmfar == guard_a
        && info.cfsr & (1 << 1) != 0 // DACCVIOL
        && info.cfsr & (1 << 7) != 0; // MMARVALID
    let snapshot = DIAGNOSTICS.snapshot();
    let diagnostics_ok = snapshot.last_fault_code == Some(FaultCode::HardFault)
        && snapshot.last_fault == Some(KernelError::new(ErrorCode::FaultMemManage, info.pc));
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let pass = fault_ok && mpu_ok && diagnostics_ok && selftests_ok;

    with_console(|console| {
        let _ = info.write_to(console);
        let _ = writeln!(
            console,
            "Guard checks   : fault={} mpu={} diagnostics={} selftests={}",
            fault_ok, mpu_ok, diagnostics_ok, selftests_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-MPU-GUARD RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-MPU-GUARD RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

extern "C" fn task_b(_arg: u32) -> ! {
    let guard_b = EXPECTED_GUARD_B.load(Ordering::SeqCst);
    let expected = StackGuard::new(guard_b, guard_b + MPU_GUARD_BYTES);
    if !mpu::is_enabled() || mpu::guard_region() != expected {
        fail(10);
    }
    if preempt::sleep(5).is_err() {
        fail(11);
    }
    // Task A must fault when it writes its guard; reaching here means task A
    // did not fault and did not terminate the scenario.
    fail(12)
}

extern "C" fn task_a(_arg: u32) -> ! {
    let guard_a = EXPECTED_GUARD_A.load(Ordering::SeqCst);
    let expected = StackGuard::new(guard_a, guard_a + MPU_GUARD_BYTES);
    if !mpu::is_enabled() || mpu::guard_region() != expected {
        fail(20);
    }
    // SAFETY: `guard_a` is the 512-byte-aligned base of `STACK_A`, the static
    // stack moved into `spawn` for this task. The store intentionally targets
    // the no-access MPU guard region; it must fault in MemManage before
    // modifying memory. If the MPU does not block it, the task falls through
    // to `fail(21)` and the image exits nonzero.
    unsafe {
        core::ptr::write_volatile(guard_a as *mut u32, 0xDEAD_BEE0);
    }
    fail(21)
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
        "Boot stage     : starting MPU stack-guard scenario"
    );
    fault::set_fault_reporter(report_guard_fault);

    // SAFETY: `main` runs once and only creates raw addresses here; the stacks
    // are not borrowed or dereferenced through them until the tasks run after
    // `spawn` has moved each stack for `'static`.
    let guard_a = unsafe { core::ptr::addr_of_mut!(STACK_A.0) as *mut u32 } as u32;
    let guard_b = unsafe { core::ptr::addr_of_mut!(STACK_B.0) as *mut u32 } as u32;
    EXPECTED_GUARD_A.store(guard_a, Ordering::SeqCst);
    EXPECTED_GUARD_B.store(guard_b, Ordering::SeqCst);

    // SAFETY: `main` runs once; each static stack is borrowed exactly once
    // here and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_a: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_A)).0 };
    let stack_b: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_B)).0 };

    // A is registered first at lower priority, so B runs first and yields
    // before A runs; this checks that PendSV switches the active guard region.
    if preempt::spawn(stack_a, task_a, 0, 1).is_err() {
        fail(2);
    }
    if preempt::spawn(stack_b, task_b, 1, 2).is_err() {
        fail(3);
    }

    let _clock = SysTickClock::new();
    preempt::start()
}
