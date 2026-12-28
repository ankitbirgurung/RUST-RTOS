#![no_std]
#![no_main]

//! Motor safe-state regression image for QEMU MPS2 AN386.
//!
//! The image verifies that motor outputs are off at boot and after an
//! emergency stop, command timeout, CPU fault, panic, watchdog expiry, and
//! system reset. A persistent `.uninit` stage word carries the scenario across
//! `SYSRESETREQ` resets:
//!
//! 0. Boot state, emergency stop, and command timeout; trigger a UsageFault.
//! 1. Verify the reset marker and boot-safe output, then trigger a panic.
//! 2. Verify the reset marker and boot-safe output, then let a critical-task
//!    watchdog expire.
//! 3. Verify the final reset marker and boot-safe output, then print
//!    `QEMU-SAFE-STATE RESULT: PASS` and exit 0.

use core::fmt::Write;
use core::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use cortex_m_arch::fault::{self, FaultInfo, WatchdogTimeoutInfo};
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::safety::{SafeState, SafeStateReason};
use kernel::selftest::KERNEL_CASES;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;

const STAGE_BOOT: u32 = 0;
const STAGE_FAULT_TRIGGERED: u32 = 1;
const STAGE_PANIC_TRIGGERED: u32 = 2;
const STAGE_PANIC_RESET_DONE: u32 = 3;
const STAGE_WATCHDOG_RESET_DONE: u32 = 4;
const STAGE_WATCHDOG_TRIGGERED: u32 = 5;

const STACK_WORDS: usize = 1024;

#[repr(align(512))]
struct AlignedStack([u32; STACK_WORDS]);

static mut STACK_WATCHDOG: AlignedStack = AlignedStack([0; STACK_WORDS]);

/// Persistent scenario stage in `.uninit` RAM (not initialized on reset).
#[link_section = ".uninit"]
static mut STAGE: u32 = STAGE_BOOT;
/// Persistent last safe-state reason observed by the installed hook.
#[link_section = ".uninit"]
static mut LAST_REASON: u32 = 0xFF;

/// Mirrors the active safe-state reason for the simulated motor driver.
static SAFE_REASON: AtomicU32 = AtomicU32::new(SafeStateReason::Boot.as_u8() as u32);
/// Simulated motor output; must be zero whenever a safe state is active.
static MOTOR_OUTPUT: AtomicI32 = AtomicI32::new(0);

fn read_stage() -> u32 {
    // SAFETY: `STAGE` is a 4-byte-aligned static in `.uninit`; volatile access
    // reads whatever the previous boot left in RAM.
    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(STAGE)) }
}

fn write_stage(value: u32) {
    // SAFETY: as above; volatile write updates the persistent stage word.
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(STAGE), value) }
}

fn read_last_reason() -> u32 {
    // SAFETY: `LAST_REASON` is a 4-byte-aligned static in `.uninit`.
    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(LAST_REASON)) }
}

fn write_last_reason(reason: SafeStateReason) {
    // SAFETY: as above; volatile write records the hook's last reason.
    unsafe {
        core::ptr::write_volatile(
            core::ptr::addr_of_mut!(LAST_REASON),
            u32::from(reason.as_u8()),
        );
    }
}

fn on_safe_state(reason: SafeStateReason) {
    SAFE_REASON.store(u32::from(reason.as_u8()), Ordering::SeqCst);
    MOTOR_OUTPUT.store(0, Ordering::SeqCst);
    write_last_reason(reason);
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-SAFE-STATE RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

fn expect_boot_safe(stage: u32) {
    if SAFE_REASON.load(Ordering::SeqCst) != u32::from(SafeStateReason::Boot.as_u8())
        || MOTOR_OUTPUT.load(Ordering::SeqCst) != 0
    {
        fail(stage);
    }
}

fn report_fault(info: &FaultInfo) {
    let stage = read_stage();
    let safe_ok = SAFE_REASON.load(Ordering::SeqCst) == u32::from(SafeStateReason::Fault.as_u8())
        && MOTOR_OUTPUT.load(Ordering::SeqCst) == 0;
    let stage_ok = stage == STAGE_FAULT_TRIGGERED;
    with_console(|console| {
        let _ = info.write_to(console);
        let _ = writeln!(
            console,
            "Safe-state fault: safe={} stage={} reason={} output={}",
            safe_ok,
            stage_ok,
            SAFE_REASON.load(Ordering::SeqCst),
            MOTOR_OUTPUT.load(Ordering::SeqCst)
        );
    });
    if !safe_ok || !stage_ok {
        fail(10);
    }
    write_stage(STAGE_PANIC_TRIGGERED);
    cortex_m_arch::boot::system_reset()
}

fn report_panic(_info: &core::panic::PanicInfo<'_>) {
    let stage = read_stage();
    let safe_ok = SAFE_REASON.load(Ordering::SeqCst) == u32::from(SafeStateReason::Panic.as_u8())
        && MOTOR_OUTPUT.load(Ordering::SeqCst) == 0;
    let stage_ok = stage == STAGE_PANIC_TRIGGERED;
    with_console(|console| {
        let _ = writeln!(
            console,
            "Safe-state panic: safe={} stage={} reason={} output={}",
            safe_ok,
            stage_ok,
            SAFE_REASON.load(Ordering::SeqCst),
            MOTOR_OUTPUT.load(Ordering::SeqCst)
        );
    });
    if !safe_ok || !stage_ok {
        fail(11);
    }
    write_stage(STAGE_PANIC_RESET_DONE);
    cortex_m_arch::boot::system_reset()
}

fn report_watchdog(info: &WatchdogTimeoutInfo) {
    let stage = read_stage();
    let safe_ok = SAFE_REASON.load(Ordering::SeqCst)
        == u32::from(SafeStateReason::WatchdogExpiry.as_u8())
        && MOTOR_OUTPUT.load(Ordering::SeqCst) == 0;
    let stage_ok = stage == STAGE_WATCHDOG_TRIGGERED;
    with_console(|console| {
        let _ = info.write_to(console);
        let _ = writeln!(
            console,
            "Safe-state watchdog: safe={} stage={} reason={} output={}",
            safe_ok,
            stage_ok,
            SAFE_REASON.load(Ordering::SeqCst),
            MOTOR_OUTPUT.load(Ordering::SeqCst)
        );
    });
    if !safe_ok || !stage_ok {
        fail(12);
    }
    write_stage(STAGE_WATCHDOG_RESET_DONE);
    // Returning lets report_watchdog_timeout() request SYSRESETREQ; the
    // reset path calls the safe-state hook with Reset before resetting.
}

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = preempt::on_tick(now);
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
}

extern "C" fn watchdog_task(_arg: u32) -> ! {
    if preempt::watchdog_register_current(5).is_err() {
        fail(20);
    }
    loop {
        let _ = preempt::sleep(1000);
    }
}

#[entry]
fn main() -> ! {
    let mut core = cortex_m_arch::boot::init();
    let mut console = qemu_m3::boot::prepare(&mut core.NVIC);
    fault::set_safe_state_hook(on_safe_state);
    fault::set_fault_reporter(report_fault);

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

    let stage = read_stage();
    match stage {
        STAGE_BOOT => {
            expect_boot_safe(1);
            let mut safety = SafeState::new(10);
            if !safety.is_safe() || safety.reason() != Some(SafeStateReason::Boot) {
                fail(2);
            }
            MOTOR_OUTPUT.store(700, Ordering::SeqCst);
            safety.emergency_stop();
            if safety.apply(700, 0) != 0 {
                fail(3);
            }
            MOTOR_OUTPUT.store(0, Ordering::SeqCst);
            if !safety.clear_operator_latch() || !safety.arm(1) {
                fail(4);
            }
            MOTOR_OUTPUT.store(i32::from(safety.apply(400, 1)), Ordering::SeqCst);
            if MOTOR_OUTPUT.load(Ordering::SeqCst) != 400 {
                fail(5);
            }
            if safety.apply(400, 11) != 0
                || safety.reason() != Some(SafeStateReason::CommandTimeout)
            {
                fail(6);
            }
            MOTOR_OUTPUT.store(0, Ordering::SeqCst);
            with_console(|console| {
                let _ = writeln!(
                    console,
                    "Safe-state boot/estop/timeout: pass boot=true estop=true timeout=true"
                );
            });
            write_stage(STAGE_FAULT_TRIGGERED);
            MOTOR_OUTPUT.store(900, Ordering::SeqCst);
            // Trigger a real UsageFault; the fault path must call the safe-state
            // hook before reporting.
            // SAFETY: `udf #0` deliberately raises UsageFault; the custom fault
            // reporter validates the safe-state hook and resets the system.
            unsafe {
                core::arch::asm!("udf #0", options(noreturn));
            }
        }
        STAGE_PANIC_TRIGGERED => {
            if read_last_reason() != u32::from(SafeStateReason::Reset.as_u8()) {
                fail(30);
            }
            expect_boot_safe(31);
            fault::set_panic_reporter(report_panic);
            write_stage(STAGE_PANIC_TRIGGERED);
            MOTOR_OUTPUT.store(901, Ordering::SeqCst);
            panic!("safe-state panic probe");
        }
        STAGE_PANIC_RESET_DONE => {
            if read_last_reason() != u32::from(SafeStateReason::Reset.as_u8()) {
                fail(40);
            }
            expect_boot_safe(41);
            fault::set_watchdog_timeout_reporter(report_watchdog);
            write_stage(STAGE_WATCHDOG_TRIGGERED);
            MOTOR_OUTPUT.store(902, Ordering::SeqCst);
            // SAFETY: `main` runs once; the static stack is borrowed exactly
            // once and moved into `preempt::spawn` for `'static`.
            let stack: &'static mut [u32] =
                unsafe { &mut (*core::ptr::addr_of_mut!(STACK_WATCHDOG)).0 };
            if preempt::spawn(stack, watchdog_task, 0, preempt::DEFAULT_PRIORITY).is_err() {
                fail(42);
            }
            preempt::start()
        }
        STAGE_WATCHDOG_RESET_DONE => {
            if read_last_reason() != u32::from(SafeStateReason::Reset.as_u8()) {
                fail(50);
            }
            expect_boot_safe(51);
            let snapshot = DIAGNOSTICS.snapshot();
            let selftests_ok = snapshot.selftest_failed == 0
                && snapshot.selftest_skipped == 0
                && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
            let errors_ok = snapshot.error_count == 0;
            with_console(|console| {
                let _ = writeln!(
                    console,
                    "Safe-state reset: last_reason={} boot_reason={} output={} selftests={} errors={}",
                    read_last_reason(),
                    SAFE_REASON.load(Ordering::SeqCst),
                    MOTOR_OUTPUT.load(Ordering::SeqCst),
                    selftests_ok,
                    errors_ok
                );
                if selftests_ok && errors_ok {
                    let _ = writeln!(console, "QEMU-SAFE-STATE RESULT: PASS");
                } else {
                    let _ = writeln!(console, "QEMU-SAFE-STATE RESULT: FAIL");
                }
            });
            if selftests_ok && errors_ok {
                semihosting::exit(0);
            }
            semihosting::exit(1);
        }
        _ => fail(60),
    }
}
