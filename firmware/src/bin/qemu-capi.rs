#![no_std]
#![no_main]

//! C ABI regression image for QEMU MPS2 AN386.
//!
//! Boot self-tests, SysTick, Timer0/NVIC setup, and the final PASS/FAIL report
//! stay in Rust. All scenario logic is written in C (`firmware/csrc/
//! qemu_capi_demo.c`) and uses every function in `include/nano_rx.h` (ABI
//! version 4): five C tasks are created through `nano_rx_task_create` (two on
//! 1024-word stacks, one on the minimum 112-word stack with 80 usable words,
//! one short-lived task that exits through `nano_rx_task_exit`, and one mutex
//! holder), run by `nano_rx_start`, and exercise pre-start yield/sleep
//! rejection, sleep, yield, mutex lock/unlock/timeout, blocking and bounded
//! queue send/receive, event init/set/clear/wait/wait_timeout, one-shot and
//! periodic software timers with stop/is_active, watchdog
//! register/kick/unregister/info, pointer/stack validation,
//! `nano_rx_queue_send_from_isr` and event set/clear from the kernel-aware
//! Timer0 interrupt, and urgent-context rejection from the urgent Timer1
//! interrupt.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, Ordering};

use cortex_m::peripheral::NVIC;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::selftest::KERNEL_CASES;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::timer0;
use mps2_an386::timer1;
use mps2_an386::uart::with_console;
use mps2_an386::Interrupt;

const WATCHDOG_TICKS: u32 = 300;

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);

extern "C" {
    /// C demo entry point: initializes objects, creates the C tasks, and
    /// calls `nano_rx_start`. It never returns.
    fn qemu_capi_demo_run() -> !;
    /// C Timer0 hook invoked from the Rust interrupt handler while the demo
    /// is active. It uses `nano_rx_queue_send_from_isr` and checks interrupt
    /// context rejection.
    fn qemu_capi_timer0_isr();
    /// C Timer1 hook invoked from the urgent Rust interrupt handler while the
    /// demo is active. It checks urgent-context rejection for every C ABI
    /// kernel call except `nano_rx_abi_version`.
    fn qemu_capi_timer1_isr();
}

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(console, "QEMU-CAPI RESULT: FAIL (watchdog timeout)");
    });
    semihosting::exit(1)
}

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = preempt::on_tick(now);
    if SCENARIO_ACTIVE.load(Ordering::Relaxed)
        && now >= WATCHDOG_TICKS
        && !FINISHED.load(Ordering::Relaxed)
    {
        fail_timeout();
    }
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    if !SCENARIO_ACTIVE.load(Ordering::Relaxed) {
        // Boot self-tests exercise the Timer0/NVIC path before the C demo
        // starts; the platform handler clears the source and records delivery.
        mps2_an386::selftest::timer0_isr();
        return;
    }
    timer0::stop_and_clear();
    // SAFETY: `qemu_capi_timer0_isr` is defined by the C demo object linked
    // into this image. It only calls the C ABI (including the interrupt-safe
    // queue send) and writes volatile scenario flags; it does not panic or
    // re-enter the Rust handler.
    unsafe {
        qemu_capi_timer0_isr();
    }
}

#[cortex_m_rt::interrupt]
fn TIMER1() {
    if !SCENARIO_ACTIVE.load(Ordering::Relaxed) {
        timer1::stop_and_clear();
        return;
    }
    timer1::stop_and_clear();
    // SAFETY: `qemu_capi_timer1_isr` is defined by the C demo object linked
    // into this image. It runs at urgent priority and only calls the C ABI
    // (checking that kernel calls return the urgent-context error) and writes
    // volatile scenario flags; it does not panic or re-enter the Rust handler.
    unsafe {
        qemu_capi_timer1_isr();
    }
}

/// Pends Timer0 from C tasks so the C ABI interrupt path runs synchronously.
#[no_mangle]
pub extern "C" fn qemu_capi_pend_timer0() {
    NVIC::pend(Interrupt::Timer0);
}

/// Pends Timer1 from C tasks so the urgent C ABI interrupt path runs.
#[no_mangle]
pub extern "C" fn qemu_capi_pend_timer1() {
    NVIC::pend(Interrupt::Timer1);
}

/// Reports the final result from the C demo and exits QEMU with status 0/1.
#[no_mangle]
pub extern "C" fn qemu_capi_finish(pass: u32) -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);

    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let errors_ok = snapshot.error_count == 0;
    let passed = pass != 0 && selftests_ok && errors_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "C ABI checks   : caller_pass={} selftests={} kernel_errors={}",
            pass != 0,
            selftests_ok,
            snapshot.error_count
        );
        if passed {
            let _ = writeln!(console, "QEMU-CAPI RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-CAPI RESULT: FAIL");
        }
    });

    if passed {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

/// Reports a failed setup/check stage from C and exits QEMU with status 1.
#[no_mangle]
pub extern "C" fn qemu_capi_fail(stage: u32) -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(console, "QEMU-CAPI RESULT: FAIL (stage 0x{:X})", stage);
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

    // Call one capi symbol from Rust so the capi rlib is always linked before
    // the C archive that references the remaining ABI functions.
    let abi_version = nano_rx_capi::nano_rx_abi_version();
    if abi_version != nano_rx_capi::ABI_VERSION {
        with_console(|console| {
            let _ = writeln!(
                console,
                "QEMU-CAPI RESULT: FAIL (Rust ABI version mismatch: {})",
                abi_version
            );
        });
        semihosting::exit(1);
    }

    timer0::stop_and_clear();
    timer1::stop_and_clear();
    NVIC::unpend(Interrupt::Timer0);
    NVIC::unpend(Interrupt::Timer1);
    // SAFETY: the platform self-test masked Timer0 before returning and no
    // earlier code enabled Timer1; the C demo now owns both NVIC lines and only
    // pends them synchronously from its tasks, while the Rust handlers clear
    // the timer sources and call the C hooks.
    unsafe {
        NVIC::unmask(Interrupt::Timer0);
        NVIC::unmask(Interrupt::Timer1);
    }

    let _ = writeln!(
        console,
        "Boot stage     : starting C ABI scenario (ABI version {})",
        abi_version
    );
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);

    // SAFETY: `qemu_capi_demo_run` is defined by the C demo object linked into
    // this image. It initializes the C-owned ABI objects, checks pre-start
    // yield/sleep rejection, creates three C tasks on static aligned stacks
    // (one on the 112-word minimum (80 usable words)), and calls `nano_rx_start`; it never returns.
    unsafe {
        qemu_capi_demo_run();
    }
}
