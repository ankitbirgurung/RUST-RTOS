#![no_std]
#![no_main]

//! Real-recursion MPU stack-guard test image for QEMU MPS2 AN386.
//!
//! One task runs on a 512-byte-aligned static stack whose 512-byte MPU guard
//! is preceded by a sentinel region below the stack. The task recurses with a
//! small stack frame until its stack pointer is close to the top of the guard,
//! then waits for SysTick. The hardware exception frame cannot fit between the
//! stack pointer and the guard, so exception stacking must fail with
//! `MemManage`/`MSTKERR` without reading the missing stacked frame and without
//! writing below the guard. The custom fault reporter verifies the MemManage
//! `MSTKERR` report, the active guard, diagnostics, self-tests, and that every
//! sentinel word below the stack is unchanged before printing
//! `QEMU-MPU-RECURSION RESULT: PASS` and exiting 0.

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m_arch::fault::{self, FaultInfo};
use cortex_m_arch::mpu;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::{ErrorCode, FaultCode, KernelError, DIAGNOSTICS};
use kernel::selftest::KERNEL_CASES;
use kernel::stack::{StackGuard, MPU_GUARD_BYTES, MPU_GUARD_WORDS};
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer::{self, SysTickClock};
use mps2_an386::uart::with_console;

const STACK_WORDS: usize = 1024;
const BELOW_WORDS: usize = 128;
const BELOW_SENTINEL: u32 = 0xA5A5_5A5A;
const CFSR_MSTKERR: u32 = 1 << 4;

/// How close to the guard the recursion stops before parking near it.
///
/// The compiled recursive frame is smaller than this window, so real recursion
/// always lands with the stack pointer above the guard and within this many
/// bytes of it. The task then places the stack pointer 16 bytes above the guard
/// (a small final adjustment, not a jump over the guard) and waits for SysTick.
/// The hardware exception frame (32 bytes for the basic frame) therefore
/// overlaps the guard when SysTick arrives.
const STOP_WINDOW_BYTES: u32 = 64;
const PARK_OFFSET_BYTES: u32 = 16;

#[repr(C, align(512))]
struct GuardedStack {
    below: [u32; BELOW_WORDS],
    stack: [u32; STACK_WORDS],
}

static mut GUARDED: GuardedStack = GuardedStack {
    below: [0; BELOW_WORDS],
    stack: [0; STACK_WORDS],
};

static GUARD_BASE: AtomicU32 = AtomicU32::new(0);
static GUARD_HIGH: AtomicU32 = AtomicU32::new(0);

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
        let _ = writeln!(console, "QEMU-MPU-RECURSION RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

fn below_unchanged() -> bool {
    // SAFETY: `GUARDED.below` is a static sentinel region below the task stack.
    // The fault reporter only reads it with volatile loads and does not borrow
    // it as a Rust slice, so the task's former raw-pointer ownership cannot
    // alias a live reference here.
    let below = unsafe { core::ptr::addr_of!(GUARDED.below) as *const u32 };
    for index in 0..BELOW_WORDS {
        // SAFETY: `index` is in bounds of the static array and the volatile read
        // observes whatever the overflow may have written below the guard.
        let word = unsafe { core::ptr::read_volatile(below.add(index)) };
        if word != BELOW_SENTINEL {
            return false;
        }
    }
    true
}

fn report_recursion_fault(info: &FaultInfo) {
    let guard_base = GUARD_BASE.load(Ordering::SeqCst);
    let expected_guard = StackGuard::new(guard_base, guard_base + MPU_GUARD_BYTES);
    let mpu_ok = mpu::is_enabled() && mpu::guard_region() == expected_guard;
    let below_ok = below_unchanged();
    let mstkerr = info.cfsr & CFSR_MSTKERR != 0;
    let fault_ok = info.fault_code == FaultCode::HardFault
        && info.code == ErrorCode::FaultMemManage
        && info.exception == "MemManage"
        && mstkerr
        && info.pc == 0;
    let snapshot = DIAGNOSTICS.snapshot();
    let diagnostics_ok = snapshot.last_fault_code == Some(FaultCode::HardFault)
        && snapshot.last_fault == Some(KernelError::new(ErrorCode::FaultMemManage, 0));
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let pass = fault_ok && mpu_ok && below_ok && diagnostics_ok && selftests_ok;

    with_console(|console| {
        let _ = info.write_to(console);
        let _ = writeln!(
            console,
            "Recursion checks: fault={} mstkerr={} mpu={} below_unchanged={} diagnostics={} selftests={}",
            fault_ok, mstkerr, mpu_ok, below_ok, diagnostics_ok, selftests_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-MPU-RECURSION RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-MPU-RECURSION RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

fn current_psp() -> u32 {
    let sp: u32;
    // SAFETY: reading PSP has no side effects and does not modify the stack.
    unsafe {
        core::arch::asm!("mrs {}, psp", out(reg) sp, options(nomem, nostack, preserves_flags));
    }
    sp
}

/// Places the task stack pointer 16 bytes above the guard and waits for an
/// interrupt without touching any locals, so the next SysTick exception frame
/// overlaps the guard and fails exception stacking with `MSTKERR`.
fn park_near_guard(guard_high: u32) -> ! {
    let target = guard_high + PARK_OFFSET_BYTES;
    // SAFETY: this function never returns and has no live locals after the
    // `mov sp`; `target` is 8-byte aligned, above the guard, and within the
    // task's usable stack. `wfi` waits for SysTick with interrupts enabled.
    unsafe {
        core::arch::asm!(
            "mov sp, {target}",
            "2:",
            "wfi",
            "b 2b",
            target = in(reg) target,
            options(nostack, noreturn, preserves_flags)
        );
    }
}

#[inline(never)]
fn recurse(depth: u32) -> u32 {
    // A small local frame forces real recursive stack growth without a large
    // single adjustment that could skip over the guard.
    let mut pad = [0u32; 8];
    for (index, slot) in pad.iter_mut().enumerate() {
        *slot = depth.wrapping_add(index as u32);
    }
    core::hint::black_box(&mut pad);

    let sp = current_psp();
    let guard_high = GUARD_HIGH.load(Ordering::Relaxed);
    if sp > guard_high && sp - guard_high <= STOP_WINDOW_BYTES {
        // The recursive stack has reached the bottom of the usable stack.
        // Park 16 bytes above the guard so the next SysTick exception frame
        // overlaps the guard and fails stacking with MSTKERR; with a 512-byte
        // guard no frame byte can reach memory below the guard.
        park_near_guard(guard_high);
    }
    if sp <= guard_high {
        fail(10);
    }

    let next = recurse(depth.wrapping_add(1));
    core::hint::black_box(pad[0]);
    core::hint::black_box(next)
}

extern "C" fn task_recurse(_arg: u32) -> ! {
    let guard_base = GUARD_BASE.load(Ordering::SeqCst);
    let expected = StackGuard::new(guard_base, guard_base + MPU_GUARD_BYTES);
    if !mpu::is_enabled() || mpu::guard_region() != expected {
        fail(20);
    }
    let result = recurse(0);
    fail(30u32.wrapping_add(result))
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

    let _ = writeln!(console, "Boot stage     : starting MPU recursion scenario");
    fault::set_fault_reporter(report_recursion_fault);

    // Fill the region immediately below the stack with a known sentinel before
    // moving the stack into the scheduler.
    // SAFETY: `GUARDED.below` is static and is not borrowed elsewhere; each
    // index is in bounds and the volatile writes initialize the sentinel.
    let below = unsafe { core::ptr::addr_of_mut!(GUARDED.below) as *mut u32 };
    for index in 0..BELOW_WORDS {
        // SAFETY: as above.
        unsafe {
            core::ptr::write_volatile(below.add(index), BELOW_SENTINEL);
        }
    }

    // SAFETY: `GUARDED.stack` is a 512-byte-aligned static array because the
    // struct is `repr(C, align(512))` and `BELOW_WORDS * 4` is 512 bytes. The
    // raw address is used only to record the expected guard and stop window
    // before the stack is moved into `spawn`.
    let stack_base = unsafe { core::ptr::addr_of_mut!(GUARDED.stack) as *mut u32 } as u32;
    GUARD_BASE.store(stack_base, Ordering::SeqCst);
    GUARD_HIGH.store(stack_base + (MPU_GUARD_WORDS as u32) * 4, Ordering::SeqCst);

    // SAFETY: `main` runs once; the static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let stack: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(GUARDED)).stack };
    if preempt::spawn(stack, task_recurse, 0, preempt::DEFAULT_PRIORITY).is_err() {
        fail(2);
    }

    let _clock = SysTickClock::new();
    preempt::start()
}
