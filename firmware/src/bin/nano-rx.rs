#![no_std]
#![no_main]

//! NANO-RX v1.2 product image for QEMU MPS2 AN386.
//!
//! The image is built as a small core plus optional Cargo features:
//! `shell` (interactive UART shell, demo tasks, and shell commands),
//! `usb-storage` (simulated USB stick and file commands), `robot` (simulated
//! robot control task with safe motor stops and persistent black box), `capi`
//! (the C ABI crate), and `selftests` (boot self-tests).
//! `shell` and `usb-storage` are off by default and never depend on each
//! other; disabled features compile no code, tasks, or static RAM into the
//! image.

#[path = "../product/mod.rs"]
mod product;

use core::fmt::Write;
#[cfg(feature = "robot")]
use cortex_m_arch::fault;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
#[cfg(feature = "selftests")]
use kernel::selftest::KERNEL_CASES;
#[cfg(any(feature = "shell", feature = "selftests"))]
use mps2_an386::interrupt;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;
#[cfg(feature = "shell")]
use mps2_an386::Interrupt;

use core::sync::atomic::{AtomicU32, Ordering};
#[cfg(feature = "shell")]
use cortex_m::peripheral::NVIC;
#[cfg(feature = "selftests")]
use mps2_an386::selftest::CASES as PLATFORM_CASES;

const HEARTBEAT_PRIORITY: preempt::Priority = 2;
const WORKER_PRIORITY: preempt::Priority = 1;
// File work runs at the lowest task priority so the robot control task,
// worker, demo, heartbeat, and shell always preempt it. The shell blocks on
// kernel events while the storage task completes the request.
#[cfg(feature = "usb-storage")]
const USB_STORAGE_PRIORITY: preempt::Priority = preempt::LOWEST_PRIORITY;

const HEARTBEAT_SLEEP_TICKS: u32 = 250;
const WORKER_SLEEP_TICKS: u32 = 40;


#[repr(align(512))]
struct AlignedStack([u32; 1024]);

// FAT operations need far more stack than other tasks. QEMU testing measured a
// storage-task peak of about 5.8 KiB, so reserve 16 KiB (16,384 bytes) with the
// usual 512-byte MPU guard at the low end.
#[cfg(feature = "usb-storage")]
const STORAGE_STACK_WORDS: usize = 4096;
#[cfg(feature = "usb-storage")]
#[repr(align(512))]
struct StorageStack([u32; STORAGE_STACK_WORDS]);

static mut STACK_HEARTBEAT: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_WORKER: AlignedStack = AlignedStack([0; 1024]);
#[cfg(feature = "robot")]
static mut STACK_ROBOT: AlignedStack = AlignedStack([0; 1024]);
#[cfg(feature = "usb-storage")]
static mut STACK_USB_STORAGE: StorageStack = StorageStack([0; STORAGE_STACK_WORDS]);

static HEARTBEAT_COUNT: AtomicU32 = AtomicU32::new(0);
static WORKER_COUNT: AtomicU32 = AtomicU32::new(0);


#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = preempt::on_tick(now);
}

#[cfg(feature = "selftests")]
#[cortex_m_rt::interrupt]
fn TIMER0() {
    // The boot self-test owns Timer0 and clears it through this handler. The
    // product shell itself does not use Timer0.
    mps2_an386::selftest::timer0_isr();
}

#[cfg(feature = "shell")]
#[cortex_m_rt::interrupt]
fn UART0RX() {
    qemu_m3::uart_rx::handle_interrupt();
}


extern "C" fn task_heartbeat(_arg: u32) -> ! {
    loop {
        let _ = preempt::sleep(HEARTBEAT_SLEEP_TICKS);
        HEARTBEAT_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

extern "C" fn task_worker(_arg: u32) -> ! {
    loop {
        WORKER_COUNT.fetch_add(1, Ordering::Relaxed);
        let _ = preempt::sleep(WORKER_SLEEP_TICKS);
    }
}

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "NANO-RX RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

#[entry]
fn main() -> ! {
    let mut core = cortex_m_arch::boot::init();
    #[cfg(feature = "selftests")]
    let mut console = qemu_m3::boot::prepare_product(&mut core.NVIC);
    #[cfg(not(feature = "selftests"))]
    let _ = qemu_m3::boot::prepare_product(&mut core.NVIC);
    #[cfg(feature = "robot")]
    {
        qemu_m3::blackbox_app::init();
        fault::set_safe_state_hook(qemu_m3::blackbox_app::on_safe_state);
    }

    timer::init(&mut core.SYST);
    #[cfg(feature = "selftests")]
    {
        let report = qemu_m3::boot::run_selftests_quiet();
        if !report.ready() {
            qemu_m3::boot::fail_boot(&mut console);
        }
        let _ = writeln!(
            console,
            "Boot self-tests: {} passed, {} failed ({} kernel + {} platform)",
            report.passed(),
            report.failed(),
            KERNEL_CASES.len(),
            PLATFORM_CASES.len()
        );
    }
    DIAGNOSTICS.reset_runtime_counters();
    timer::init(&mut core.SYST);
    core::hint::black_box(&mps2_an386::__INTERRUPTS);

    // Enable the receive interrupt before the scheduler starts so bytes typed
    // during startup wait in the RX queue. `init` also drains any byte that
    // arrived before RX_INTEN was set.
    #[cfg(feature = "shell")]
    {
        qemu_m3::uart_rx::init();
        // SAFETY: this image defines the UART0RX handler and owns the UART0 RX
        // interrupt line; the handler only drains UART0 into the static RX queue.
        unsafe {
            NVIC::unmask(Interrupt::UART0RX);
        }
    }

    #[cfg(feature = "shell")]
    product::shell::spawn_shell();
    // SAFETY: as above, `STACK_HEARTBEAT` is borrowed once for the heartbeat task.
    let stack_heartbeat: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_HEARTBEAT)).0 };
    if preempt::spawn(stack_heartbeat, task_heartbeat, 1, HEARTBEAT_PRIORITY).is_err() {
        fail(2);
    }
    // SAFETY: as above, `STACK_WORKER` is borrowed once for the worker task.
    let stack_worker: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_WORKER)).0 };
    if preempt::spawn(stack_worker, task_worker, 2, WORKER_PRIORITY).is_err() {
        fail(3);
    }
    #[cfg(feature = "shell")]
    product::shell::spawn_demo();
    #[cfg(feature = "robot")]
    {
        // SAFETY: as above, `STACK_ROBOT` is borrowed once for the robot task.
        let stack_robot: &'static mut [u32] =
            unsafe { &mut (*core::ptr::addr_of_mut!(STACK_ROBOT)).0 };
        if preempt::spawn(
            stack_robot,
            qemu_m3::robot_app::robot_task,
            5,
            WORKER_PRIORITY,
        )
        .is_err()
        {
            fail(6);
        }
    }
    #[cfg(feature = "usb-storage")]
    {
        // SAFETY: as above, `STACK_USB_STORAGE` is borrowed once for the
        // dedicated storage task, which is the only context that performs
        // filesystem I/O.
        let stack_usb_storage: &'static mut [u32] =
            unsafe { &mut (*core::ptr::addr_of_mut!(STACK_USB_STORAGE)).0 };
        if preempt::spawn(
            stack_usb_storage,
            qemu_m3::usb_app::usb_storage_task,
            6,
            USB_STORAGE_PRIORITY,
        )
        .is_err()
        {
            fail(7);
        }
    }

    preempt::start()
}

