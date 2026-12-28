#![no_std]
#![no_main]

//! Critical-task watchdog reset test image for QEMU MPS2 AN386.
//!
//! Two preemptive tasks register with the kernel watchdog. The higher-priority
//! keeper task checks in every few ticks and stays healthy. The lower-priority
//! critical task registers a short timeout, checks in once after sleeping, and
//! then stops checking in. On the next tick after its deadline the watchdog
//! must record `FaultCode::WatchdogTimeout` / `ErrorCode::WatchdogTimeout` with
//! that task's ID, report the timeout, and reset the system.
//!
//! The image validates the timeout in a custom reporter, stores a marker in
//! the `.uninit` RAM section (not cleared by the Cortex-M reset startup code or
//! by QEMU's SRAM reset), and returns so the default watchdog path requests a
//! full `SYSRESETREQ` reset. On the second boot the image sees the marker,
//! prints `QEMU-WATCHDOG RESULT: PASS`, and exits 0. If the reporter sees an
//! invalid timeout or the system boots again without the marker, it exits 1.

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m_arch::fault::{self, WatchdogTimeoutInfo};
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::{ErrorCode, FaultCode, KernelError, DIAGNOSTICS};
use kernel::selftest::KERNEL_CASES;
use kernel::task::TaskId;
use kernel::time::has_reached;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;

/// Watchdog timeout for the keeper task; it checks in well within this.
const KEEPER_TIMEOUT_TICKS: u32 = 50;
/// Keeper check-in interval.
const KEEPER_KICK_INTERVAL_TICKS: u32 = 3;
/// Watchdog timeout for the critical task that stops checking in.
const CRITICAL_TIMEOUT_TICKS: u32 = 12;
/// Ticks the critical task sleeps before its one recorded check-in.
const CRITICAL_FIRST_SLEEP_TICKS: u32 = 2;

/// Marker written by the timeout reporter before the system reset.
const MARKER_VALIDATED: u32 = 0x5744_4F47; // "WDOG"
/// Marker written on the second boot before exiting.
const MARKER_DONE: u32 = 0x444F_4E45; // "DONE"

const STACK_WORDS: usize = 1024;

#[repr(align(512))]
struct AlignedStack([u32; STACK_WORDS]);

static mut STACK_KEEPER: AlignedStack = AlignedStack([0; STACK_WORDS]);
static mut STACK_CRITICAL: AlignedStack = AlignedStack([0; STACK_WORDS]);

/// Persistent across a Cortex-M `SYSRESETREQ` reset in `.uninit` RAM.
///
/// `cortex-m-rt`'s reset handler copies `.data` and zeroes `.bss` but does not
/// initialize `.uninit`; QEMU's MPS2 reset keeps SRAM contents. The marker is
/// only a test aid for observing the second boot after the watchdog reset.
#[link_section = ".uninit"]
static mut WATCHDOG_RESET_MARKER: u32 = 0;

static CRITICAL_TASK_ID: AtomicU32 = AtomicU32::new(u32::MAX);
static CRITICAL_KICK_TICK: AtomicU32 = AtomicU32::new(0);

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = preempt::on_tick(now);
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
}

fn read_marker() -> u32 {
    // SAFETY: `WATCHDOG_RESET_MARKER` is a 4-byte-aligned static in `.uninit`;
    // volatile access reads whatever the previous boot left in RAM.
    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(WATCHDOG_RESET_MARKER)) }
}

fn write_marker(value: u32) {
    // SAFETY: as above; volatile write updates the persistent `.uninit` word.
    unsafe {
        core::ptr::write_volatile(core::ptr::addr_of_mut!(WATCHDOG_RESET_MARKER), value);
    }
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-WATCHDOG RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

fn report_timeout(info: &WatchdogTimeoutInfo) {
    let critical_id = CRITICAL_TASK_ID.load(Ordering::SeqCst);
    let kick_tick = CRITICAL_KICK_TICK.load(Ordering::SeqCst);
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let report_ok = info.fault_code == FaultCode::WatchdogTimeout
        && info.code == ErrorCode::WatchdogTimeout
        && info.task_id == critical_id
        && info.timeout_ticks == CRITICAL_TIMEOUT_TICKS
        && info.last_check_in == kick_tick
        && info.deadline == kick_tick.wrapping_add(CRITICAL_TIMEOUT_TICKS)
        && has_reached(info.now, info.deadline)
        && info.now.wrapping_sub(info.deadline) <= 1;
    let diagnostics_ok = snapshot.last_fault_code == Some(FaultCode::WatchdogTimeout)
        && snapshot.last_fault == Some(KernelError::new(ErrorCode::WatchdogTimeout, critical_id));
    let keeper_ok = preempt::watchdog_info(TaskId::from_index(0)).is_some_and(|keeper| {
        keeper.timeout_ticks == KEEPER_TIMEOUT_TICKS
            && keeper.last_check_in > 0
            && !has_reached(info.now, keeper.deadline)
    });
    let pass = report_ok && diagnostics_ok && selftests_ok && keeper_ok;

    with_console(|console| {
        let _ = info.write_to(console);
        let _ = writeln!(
            console,
            "Watchdog checks: report={} diagnostics={} selftests={} keeper={}",
            report_ok, diagnostics_ok, selftests_ok, keeper_ok
        );
        if !pass {
            let _ = writeln!(console, "QEMU-WATCHDOG RESULT: FAIL");
        }
    });

    if pass {
        write_marker(MARKER_VALIDATED);
        // Return so fault::report_watchdog_timeout() requests system_reset().
        // The next boot observes MARKER_VALIDATED and exits 0.
    } else {
        semihosting::exit(1);
    }
}

extern "C" fn keeper_task(_arg: u32) -> ! {
    if preempt::watchdog_register_current(KEEPER_TIMEOUT_TICKS).is_err() {
        fail(1);
    }
    loop {
        let _ = preempt::sleep(KEEPER_KICK_INTERVAL_TICKS);
        if preempt::watchdog_kick_current().is_err() {
            fail(2);
        }
    }
}

extern "C" fn critical_task(_arg: u32) -> ! {
    let Some(id) = preempt::current_task() else {
        fail(3);
    };
    CRITICAL_TASK_ID.store(id.index() as u32, Ordering::SeqCst);
    if preempt::watchdog_register_current(CRITICAL_TIMEOUT_TICKS).is_err() {
        fail(4);
    }
    let _ = preempt::sleep(CRITICAL_FIRST_SLEEP_TICKS);
    if preempt::watchdog_kick_current().is_err() {
        fail(5);
    }
    let Some(info) = preempt::watchdog_info(id) else {
        fail(5);
    };
    CRITICAL_KICK_TICK.store(info.last_check_in, Ordering::SeqCst);
    // Stop checking in; the watchdog must reset the system at the deadline.
    loop {
        let _ = preempt::sleep(1000);
    }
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

    let marker = read_marker();
    if marker == MARKER_VALIDATED {
        write_marker(MARKER_DONE);
        let _ = writeln!(
            console,
            "Boot stage     : watchdog reset observed; second boot"
        );
        let _ = writeln!(console, "QEMU-WATCHDOG RESULT: PASS");
        semihosting::exit(0);
    }
    if marker == MARKER_DONE {
        fail(6);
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

    write_marker(0);
    let _ = writeln!(
        console,
        "Boot stage     : starting watchdog timeout scenario"
    );
    fault::set_watchdog_timeout_reporter(report_timeout);

    // SAFETY: `main` runs once; each static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let keeper_stack: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_KEEPER)).0 };
    // SAFETY: as above, `STACK_CRITICAL` is borrowed once for the critical task.
    let critical_stack: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_CRITICAL)).0 };

    if preempt::spawn(keeper_stack, keeper_task, 0, 2).is_err() {
        fail(7);
    }
    if preempt::spawn(critical_stack, critical_task, 1, 1).is_err() {
        fail(8);
    }

    preempt::start()
}
