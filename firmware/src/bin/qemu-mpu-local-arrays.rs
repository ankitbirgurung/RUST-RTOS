#![no_std]
#![no_main]

//! Local-array MPU stack-guard regression image for QEMU MPS2 AN386.
//!
//! A single task on a 512-byte-aligned static 4 KiB stack recurses with a
//! local byte array of 8, 16, 32, 64, 128, 192, or 256 bytes at each level.
//! The array is written on every level, so real recursion fills the usable
//! stack and the next prologue/first array write must hit the 512-byte no-access
//! MPU guard instead of skipping below it. The image uses a persistent
//! `.uninit` stage word and resets after each caught overflow to exercise every
//! size up to 256 bytes in one QEMU run. The custom fault reporter verifies the
//! `MemManage` data-access fault, that `MMFAR` lies inside the active guard,
//! the guard geometry, diagnostics, self-tests, and that a sentinel region
//! below the guard is unchanged. After the 256-byte case it prints
//! `QEMU-MPU-LOCAL-ARRAYS RESULT: PASS` and exits 0.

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
const BELOW_WORDS: usize = 128;
const BELOW_SENTINEL: u32 = 0x5A5A_A5A5;
const CFSR_DACCVIOL: u32 = 1 << 1;
const CFSR_MMARVALID: u32 = 1 << 7;

/// Local array sizes tested across resets, ending at the 256-byte maximum.
const SIZES: [usize; 7] = [8, 16, 32, 64, 128, 192, 256];

#[repr(C, align(512))]
struct GuardedStack {
    below: [u32; BELOW_WORDS],
    stack: [u32; STACK_WORDS],
}

static mut GUARDED: GuardedStack = GuardedStack {
    below: [0; BELOW_WORDS],
    stack: [0; STACK_WORDS],
};

/// Persistent stage index in `.uninit`: selects `SIZES[stage]`.
#[link_section = ".uninit"]
static mut STAGE: u32 = 0;

static GUARD_BASE: AtomicU32 = AtomicU32::new(0);
static STAGE_INDEX: AtomicU32 = AtomicU32::new(0);
static ARRAY_SIZE: AtomicU32 = AtomicU32::new(0);

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = preempt::on_tick(now);
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
}

fn read_stage() -> u32 {
    // SAFETY: `STAGE` is a 4-byte-aligned static in `.uninit`; volatile access
    // reads the value left by the previous boot.
    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(STAGE)) }
}

fn write_stage(value: u32) {
    // SAFETY: as above; volatile write records the stage across reset.
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(STAGE), value) }
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(
            console,
            "QEMU-MPU-LOCAL-ARRAYS RESULT: FAIL (stage {})",
            stage
        );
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

fn report_local_array_fault(info: &FaultInfo) {
    let guard_base = GUARD_BASE.load(Ordering::SeqCst);
    let guard = StackGuard::new(guard_base, guard_base + MPU_GUARD_BYTES);
    let mpu_ok = mpu::is_enabled() && mpu::guard_region() == guard;
    let below_ok = below_unchanged();
    let mmfar_in_guard = guard.is_some_and(|guard| guard.contains(info.mmfar));
    let fault_ok = info.fault_code == FaultCode::HardFault
        && info.code == ErrorCode::FaultMemManage
        && info.exception == "MemManage"
        && info.cfsr & CFSR_DACCVIOL != 0
        && info.cfsr & CFSR_MMARVALID != 0
        && mmfar_in_guard;
    let snapshot = DIAGNOSTICS.snapshot();
    let diagnostics_ok = snapshot.last_fault_code == Some(FaultCode::HardFault)
        && snapshot.last_fault == Some(KernelError::new(ErrorCode::FaultMemManage, info.pc));
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let stage = STAGE_INDEX.load(Ordering::SeqCst) as usize;
    let size = ARRAY_SIZE.load(Ordering::SeqCst);
    let pass = fault_ok && mpu_ok && below_ok && diagnostics_ok && selftests_ok;
    let last_stage = stage + 1 >= SIZES.len();

    with_console(|console| {
        let _ = info.write_to(console);
        let _ = writeln!(
            console,
            "Local-array checks: stage={} size={} fault={} mmfar=0x{:08X} mpu={} below_unchanged={} diagnostics={} selftests={}",
            stage, size, fault_ok, info.mmfar, mpu_ok, below_ok, diagnostics_ok, selftests_ok
        );
        if !pass {
            let _ = writeln!(console, "QEMU-MPU-LOCAL-ARRAYS RESULT: FAIL");
        } else if last_stage {
            let _ = writeln!(
                console,
                "Local-array guard: all {} sizes up to {} bytes caught",
                SIZES.len(),
                SIZES[SIZES.len() - 1]
            );
            let _ = writeln!(console, "QEMU-MPU-LOCAL-ARRAYS RESULT: PASS");
        } else {
            let _ = writeln!(
                console,
                "Local-array guard: {} bytes caught; continuing",
                size
            );
        }
    });

    if !pass {
        semihosting::exit(1);
    }
    if !last_stage {
        write_stage((stage + 1) as u32);
        cortex_m_arch::boot::system_reset()
    }
    semihosting::exit(0)
}

/// Recurses with an `N`-byte local array that is written on every level.
///
/// The array is live across the recursive call (`black_box(buf[0])`), so the
/// compiler cannot tail-call or reuse a single frame. Each frame adjustment is
/// far smaller than the 512-byte guard, so real recursion reaches the guard and
/// faults on the prologue or first array write instead of skipping over it.
#[inline(never)]
fn recurse<const N: usize>(depth: u32) -> u32 {
    let mut buf = [0u8; N];
    let mut index = 0usize;
    while index < N {
        buf[index] = (depth as u8).wrapping_add(index as u8);
        index += 1;
    }
    core::hint::black_box(&mut buf);

    let next = recurse::<N>(depth.wrapping_add(1));
    core::hint::black_box(buf[0]);
    core::hint::black_box(next)
}

extern "C" fn task_local_array(stage: u32) -> ! {
    let guard_base = GUARD_BASE.load(Ordering::SeqCst);
    let expected = StackGuard::new(guard_base, guard_base + MPU_GUARD_BYTES);
    if !mpu::is_enabled() || mpu::guard_region() != expected {
        fail(20);
    }
    let result = match stage {
        0 => recurse::<8>(0),
        1 => recurse::<16>(0),
        2 => recurse::<32>(0),
        3 => recurse::<64>(0),
        4 => recurse::<128>(0),
        5 => recurse::<192>(0),
        6 => recurse::<256>(0),
        _ => fail(21),
    };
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

    let mut stage = read_stage();
    if stage as usize >= SIZES.len() {
        // First boot or corrupt `.uninit` RAM: start from the smallest size.
        stage = 0;
        write_stage(stage);
    }
    let size = SIZES[stage as usize];
    let _ = writeln!(
        console,
        "Boot stage     : local-array guard size={} bytes (stage {}/{})",
        size,
        stage + 1,
        SIZES.len()
    );
    fault::set_fault_reporter(report_local_array_fault);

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

    // SAFETY: `GUARDED.stack` is 512-byte aligned because the struct is
    // `repr(C, align(512))` and the preceding `below` array is 512 bytes. The
    // raw address is recorded before the stack is moved into `spawn`.
    let stack_base = unsafe { core::ptr::addr_of_mut!(GUARDED.stack) as *mut u32 } as u32;
    GUARD_BASE.store(stack_base, Ordering::SeqCst);
    STAGE_INDEX.store(stage, Ordering::SeqCst);
    ARRAY_SIZE.store(size as u32, Ordering::SeqCst);

    // SAFETY: `main` runs once; the static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let stack: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(GUARDED)).stack };
    if preempt::spawn(stack, task_local_array, stage, preempt::DEFAULT_PRIORITY).is_err() {
        fail(2);
    }

    let _clock = SysTickClock::new();
    preempt::start()
}
