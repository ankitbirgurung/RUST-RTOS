#![no_std]
#![no_main]

//! NANO-RX v1.2 product image for QEMU MPS2 AN386.
//!
//! The image is built as a small core plus optional Cargo features:
//! `shell` (interactive UART shell, demo tasks, and shell commands),
//! `usb-storage` (simulated USB stick and file commands), `robot` (simulated
//! robot control task with safe motor stops), `blackbox` (persistent robot
//! black box), `capi` (the C ABI crate), and `selftests` (boot self-tests).
//! `shell` and `usb-storage` are off by default and never depend on each
//! other; disabled features compile no code, tasks, or static RAM into the
//! image.

use core::fmt::Write;

#[cfg(feature = "blackbox")]
use cortex_m_arch::fault;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
#[cfg(feature = "shell")]
use kernel::diag::{AUTHOR, BUILD_ID, KERNEL_VERSION, RELEASE_YEAR};
#[cfg(feature = "selftests")]
use kernel::selftest::KERNEL_CASES;
#[cfg(all(feature = "shell", feature = "usb-storage"))]
use kernel::shell::UsbAction;
#[cfg(feature = "shell")]
use kernel::shell::{parse_command, Command, DemoAction, LineEditor, LineEvent, MAX_LINE_BYTES};
#[cfg(feature = "shell")]
use kernel::task::{TaskId, TaskState};
#[cfg(feature = "shell")]
use kernel::timer::MAX_SOFTWARE_TIMERS;
#[cfg(any(feature = "shell", feature = "selftests"))]
use mps2_an386::interrupt;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;
#[cfg(feature = "shell")]
use mps2_an386::Interrupt;
#[cfg(feature = "shell")]
use mps2_an386::{ARCHITECTURE_NAME, PLATFORM_NAME};

#[cfg(feature = "shell")]
use core::sync::atomic::AtomicBool;
use core::sync::atomic::{AtomicU32, Ordering};
#[cfg(feature = "shell")]
use cortex_m::peripheral::NVIC;
#[cfg(feature = "selftests")]
use mps2_an386::selftest::CASES as PLATFORM_CASES;

const HEARTBEAT_PRIORITY: preempt::Priority = 2;
const WORKER_PRIORITY: preempt::Priority = 1;
#[cfg(feature = "shell")]
const SHELL_PRIORITY: preempt::Priority = 3;
#[cfg(feature = "shell")]
const DEMO_PRIORITY: preempt::Priority = 2;
// File work runs at the lowest task priority so the robot control task,
// worker, demo, heartbeat, and shell always preempt it. The shell blocks on
// kernel events while the storage task completes the request.
#[cfg(feature = "usb-storage")]
const USB_STORAGE_PRIORITY: preempt::Priority = preempt::LOWEST_PRIORITY;

const HEARTBEAT_SLEEP_TICKS: u32 = 250;
const WORKER_SLEEP_TICKS: u32 = 40;
#[cfg(feature = "shell")]
const DEMO_IDLE_SLEEP_TICKS: u32 = 20;
#[cfg(feature = "shell")]
const DEMO_CONSUMER_SLEEP_TICKS: u32 = 2;

/// Number of messages the producer/consumer demo queue can hold.
#[cfg(feature = "shell")]
const DEMO_QUEUE_CAPACITY: usize = 8;

#[repr(align(512))]
struct AlignedStack([u32; 1024]);

#[cfg(feature = "shell")]
static mut STACK_SHELL: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_HEARTBEAT: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_WORKER: AlignedStack = AlignedStack([0; 1024]);
#[cfg(feature = "shell")]
static mut STACK_DEMO_PRODUCER: AlignedStack = AlignedStack([0; 1024]);
#[cfg(feature = "shell")]
static mut STACK_DEMO_CONSUMER: AlignedStack = AlignedStack([0; 1024]);
#[cfg(feature = "robot")]
static mut STACK_ROBOT: AlignedStack = AlignedStack([0; 1024]);
#[cfg(feature = "usb-storage")]
static mut STACK_USB_STORAGE: AlignedStack = AlignedStack([0; 1024]);

static HEARTBEAT_COUNT: AtomicU32 = AtomicU32::new(0);
static WORKER_COUNT: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "shell")]
static DEMO_QUEUE: preempt::Queue<DEMO_QUEUE_CAPACITY> = preempt::Queue::new();
#[cfg(feature = "shell")]
static DEMO_LOCK: preempt::Mutex = preempt::Mutex::new();
#[cfg(feature = "shell")]
static DEMO_RUNNING: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "shell")]
static DEMO_PRODUCED: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "shell")]
static DEMO_CONSUMED: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "shell")]
static DEMO_CHECKSUM: AtomicU32 = AtomicU32::new(0);

/// Event group manipulated by the shell `event` commands.
#[cfg(feature = "shell")]
static SHELL_EVENT: preempt::Event = preempt::Event::new();
/// Software timer driven by the shell `timer` commands.
#[cfg(feature = "shell")]
static SHELL_TIMER: preempt::Timer = preempt::Timer::new();
#[cfg(feature = "shell")]
static SHELL_TIMER_CALLS: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "shell")]
extern "C" fn shell_timer_callback(_timer_id: u32) {
    SHELL_TIMER_CALLS.fetch_add(1, Ordering::Relaxed);
}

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

#[cfg(feature = "shell")]
fn state_name(state: TaskState) -> &'static str {
    match state {
        TaskState::Ready => "Ready",
        TaskState::Running => "Running",
        TaskState::Sleeping => "Sleeping",
        TaskState::Waiting => "Waiting",
        TaskState::Completed => "Completed",
    }
}

#[cfg(feature = "shell")]
fn print_help() {
    with_console(|console| {
        let _ = writeln!(console, "Commands:");
        let _ = writeln!(console, "  help     - show this command list");
        let _ = writeln!(
            console,
            "  version  - show product, kernel, and build information"
        );
        let _ = writeln!(
            console,
            "  uptime   - show kernel uptime in ticks and milliseconds"
        );
        let _ = writeln!(
            console,
            "  tasks    - show task state, priority, CPU usage, stack peaks, and idle switches"
        );
        let _ = writeln!(
            console,
            "  demo     - demo start|stop|status (producer/consumer queue and mutex)"
        );
        let _ = writeln!(
            console,
            "  events   - event [set <mask>|clear <mask>|wait <mask> <ticks>|status]"
        );
        let _ = writeln!(
            console,
            "  timers   - timer [start <ticks> [periodic]|stop] or list timer slots"
        );
        let _ = writeln!(
            console,
            "  watchdog - show entries or register <ticks>|kick|unregister"
        );
        let _ = writeln!(
            console,
            "  errors   - show kernel errors and UART receive loss counters"
        );
        if cfg!(feature = "blackbox") {
            let _ = writeln!(
                console,
                "  blackbox - dump, clear, or demo the persistent robot black box"
            );
        }
        if cfg!(feature = "usb-storage") {
            let _ = writeln!(
                console,
                "  usb      - usb insert|eject|status (simulated stick)"
            );
            let _ = writeln!(
                console,
                "  files    - ls [path]|cat <path>|write <path> <text>|cp <src> <dst>|rm <path>|mkdir <path>"
            );
        }
        let _ = writeln!(console, "  reboot   - reset the system and boot again");
        let _ = writeln!(
            console,
            "  shutdown - exit QEMU with status 0 through semihosting"
        );
    });
}

#[cfg(feature = "shell")]
fn print_version() {
    with_console(|console| {
        let _ = writeln!(console, "NANO-RX {}", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(console, "Kernel  : {}", KERNEL_VERSION);
        let _ = writeln!(console, "Release : {}", RELEASE_YEAR);
        let _ = writeln!(console, "Author  : {}", AUTHOR);
        let _ = writeln!(console, "Arch    : {}", ARCHITECTURE_NAME);
        let _ = writeln!(console, "Platform: {}", PLATFORM_NAME);
        let _ = writeln!(console, "Build   : {}", BUILD_ID);
    });
}

#[cfg(feature = "shell")]
fn print_uptime() {
    let ticks = preempt::now();
    let ms = kernel::time::ticks_to_ms(ticks);
    with_console(|console| {
        let _ = writeln!(console, "Uptime: {} ticks ({} ms)", ticks, ms);
    });
}

#[cfg(feature = "shell")]
fn write_cpu_usage<W: Write + ?Sized>(
    console: &mut W,
    ticks: u32,
    total: u32,
) -> core::fmt::Result {
    let tenths = if total == 0 {
        0
    } else {
        ((u64::from(ticks) * 1000) / u64::from(total)) as u32
    };
    write!(
        console,
        "cpu={} ticks ({}.{}%)",
        ticks,
        tenths / 10,
        tenths % 10
    )
}

#[cfg(feature = "shell")]
fn print_tasks() {
    let count = preempt::task_count();
    let idle_cpu = preempt::idle_cpu_ticks();
    let mut total_cpu = idle_cpu;
    for index in 0..count {
        let id = TaskId::from_index(index);
        if let Some(info) = preempt::task_info(id) {
            total_cpu = total_cpu.wrapping_add(info.cpu_ticks);
        }
    }

    with_console(|console| {
        let _ = writeln!(console, "Tasks: {}", count);
    });
    for index in 0..count {
        let id = TaskId::from_index(index);
        let Some(info) = preempt::task_info(id) else {
            continue;
        };
        with_console(|console| {
            let _ = write!(
                console,
                "  id={} state={} priority={} ",
                info.id.index(),
                state_name(info.state),
                info.priority
            );
            let _ = write_cpu_usage(console, info.cpu_ticks, total_cpu);
            let _ = writeln!(
                console,
                " stack={}/{} words ({} / {} bytes)",
                info.stack_used_words,
                info.stack_total_words,
                info.stack_used_bytes(),
                info.stack_total_bytes()
            );
        });
    }
    with_console(|console| {
        let _ = write!(console, "  idle    state=Idle ");
        let _ = write_cpu_usage(console, idle_cpu, total_cpu);
        let _ = writeln!(console, " switches={}", preempt::idle_switches());
    });
}

#[cfg(feature = "shell")]
fn print_errors() {
    let snapshot = DIAGNOSTICS.snapshot();
    let dropped = qemu_m3::uart_rx::dropped_bytes();
    let overrun = qemu_m3::uart_rx::overrun_bytes();
    let queued = qemu_m3::uart_rx::queued_bytes();
    with_console(|console| {
        let _ = writeln!(console, "Kernel errors: count={}", snapshot.error_count);
        match snapshot.last_error {
            Some(error) => {
                let _ = writeln!(console, "  last error: {}", error);
            }
            None => {
                let _ = writeln!(console, "  last error: none");
            }
        }
        match snapshot.last_fault_code {
            Some(code) => {
                let _ = writeln!(
                    console,
                    "  last fault: {:?} (code 0x{:04X})",
                    code,
                    code.as_u16()
                );
            }
            None => {
                let _ = writeln!(console, "  last fault: none");
            }
        }
        let _ = writeln!(
            console,
            "UART RX: dropped={} overrun={} queued={}",
            dropped, overrun, queued
        );
    });
}

#[cfg(all(feature = "shell", feature = "blackbox"))]
fn print_blackbox() {
    let mut dumped = false;
    let locked = qemu_m3::blackbox_app::with_blackbox(|blackbox| {
        with_console(|console| {
            dumped = blackbox.write_dump(console).is_ok();
        });
    });
    if locked.is_none() {
        with_console(|console| {
            let _ = writeln!(console, "blackbox: busy");
        });
    } else if !dumped {
        with_console(|console| {
            let _ = writeln!(console, "blackbox: dump failed");
        });
    }
}

#[cfg(all(feature = "shell", feature = "blackbox"))]
fn handle_blackbox_clear() {
    if qemu_m3::blackbox_app::clear() {
        with_console(|console| {
            let _ = writeln!(console, "Blackbox cleared: records=0 frozen=0");
        });
    } else {
        with_console(|console| {
            let _ = writeln!(console, "blackbox: busy");
        });
    }
}

#[cfg(all(feature = "shell", feature = "blackbox"))]
fn handle_blackbox_demo() {
    if !cfg!(feature = "robot") {
        with_console(|console| {
            let _ = writeln!(
                console,
                "Blackbox demo: robot feature is disabled in this build"
            );
        });
        return;
    }
    #[cfg(feature = "robot")]
    if qemu_m3::blackbox_app::request_demo() {
        with_console(|console| {
            let _ = writeln!(
                console,
                "Blackbox demo: injecting sensor failure while driving, then crashing and rebooting..."
            );
        });
    } else {
        with_console(|console| {
            let _ = writeln!(
                console,
                "Blackbox demo: recorder is already frozen; run blackbox clear or start a fresh QEMU run"
            );
        });
    }
}

#[cfg(feature = "shell")]
struct DemoSnapshot {
    running: bool,
    produced: u32,
    consumed: u32,
    checksum: u32,
    queued: u32,
}

#[cfg(feature = "shell")]
fn demo_snapshot() -> DemoSnapshot {
    let running = DEMO_RUNNING.load(Ordering::Acquire);
    let queued = DEMO_QUEUE.len();
    let (produced, consumed, checksum) = if DEMO_LOCK.lock().is_ok() {
        let values = (
            DEMO_PRODUCED.load(Ordering::Relaxed),
            DEMO_CONSUMED.load(Ordering::Relaxed),
            DEMO_CHECKSUM.load(Ordering::Relaxed),
        );
        let _ = DEMO_LOCK.unlock();
        values
    } else {
        (0, 0, 0)
    };
    DemoSnapshot {
        running,
        produced,
        consumed,
        checksum,
        queued,
    }
}

#[cfg(feature = "shell")]
fn print_demo_status() {
    let snapshot = demo_snapshot();
    with_console(|console| {
        let _ = writeln!(
            console,
            "Demo: {}",
            if snapshot.running {
                "running"
            } else {
                "stopped"
            }
        );
        let _ = writeln!(
            console,
            "  queue: {}/{} messages",
            snapshot.queued, DEMO_QUEUE_CAPACITY
        );
        let _ = writeln!(console, "  produced: {}", snapshot.produced);
        let _ = writeln!(console, "  consumed: {}", snapshot.consumed);
        let _ = writeln!(console, "  checksum: 0x{:08X}", snapshot.checksum);
    });
}

#[cfg(feature = "shell")]
fn handle_demo(action: DemoAction) {
    match action {
        DemoAction::Start => {
            if DEMO_RUNNING.swap(true, Ordering::AcqRel) {
                with_console(|console| {
                    let _ = writeln!(console, "Demo is already running");
                });
            } else {
                with_console(|console| {
                    let _ = writeln!(
                        console,
                        "Demo started (producer/consumer, queue cap {}, mutex-protected counters)",
                        DEMO_QUEUE_CAPACITY
                    );
                });
            }
        }
        DemoAction::Stop => {
            if DEMO_RUNNING.swap(false, Ordering::AcqRel) {
                with_console(|console| {
                    let _ = writeln!(console, "Demo stopped");
                });
            } else {
                with_console(|console| {
                    let _ = writeln!(console, "Demo is not running");
                });
            }
        }
        DemoAction::Status => print_demo_status(),
    }
}

#[cfg(feature = "shell")]
fn print_events() {
    let bits = SHELL_EVENT.bits();
    let waiters = SHELL_EVENT.waiter_count();
    with_console(|console| {
        let _ = writeln!(console, "Event: bits=0x{:08X} waiters={}", bits, waiters);
    });
}

#[cfg(feature = "shell")]
fn handle_event_set(mask: u32) {
    match SHELL_EVENT.set(mask) {
        Ok(woke) => with_console(|console| {
            let _ = writeln!(
                console,
                "Event set: bits=0x{:08X} woke={}",
                SHELL_EVENT.bits(),
                u8::from(woke)
            );
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "Event set failed: {:?}", error);
        }),
    }
}

#[cfg(feature = "shell")]
fn handle_event_clear(mask: u32) {
    match SHELL_EVENT.clear(mask) {
        Ok(bits) => with_console(|console| {
            let _ = writeln!(console, "Event clear: bits=0x{:08X}", bits);
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "Event clear failed: {:?}", error);
        }),
    }
}

#[cfg(feature = "shell")]
fn handle_event_wait(mask: u32, ticks: u32) {
    match SHELL_EVENT.wait_timeout(mask, preempt::EventWaitMode::Any, ticks) {
        Ok(bits) => with_console(|console| {
            let _ = writeln!(
                console,
                "Event wait: satisfied bits=0x{:08X} after <= {} ticks",
                bits, ticks
            );
        }),
        Err(preempt::EventError::Timeout) => with_console(|console| {
            let _ = writeln!(console, "Event wait: timeout after {} ticks", ticks);
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "Event wait failed: {:?}", error);
        }),
    }
}

#[cfg(feature = "shell")]
fn print_timers() {
    let calls = SHELL_TIMER_CALLS.load(Ordering::Relaxed);
    with_console(|console| {
        let _ = writeln!(console, "Timer: calls={}", calls);
    });
    for index in 0..MAX_SOFTWARE_TIMERS {
        let Some(info) = preempt::timer_info_by_id(preempt::TimerId::from_index(index)) else {
            continue;
        };
        let mode = match info.mode {
            preempt::TimerMode::OneShot => "one-shot",
            preempt::TimerMode::Periodic => "periodic",
        };
        with_console(|console| {
            let _ = writeln!(
                console,
                "  id={} state={} mode={} period={} deadline={}",
                info.id.index(),
                if info.active { "active" } else { "inactive" },
                mode,
                info.period,
                info.deadline
            );
        });
    }
}

#[cfg(feature = "shell")]
fn handle_timer_start(ticks: u32, periodic: bool) {
    let result = if periodic {
        SHELL_TIMER.start_periodic(ticks, shell_timer_callback)
    } else {
        SHELL_TIMER.start_one_shot(ticks, shell_timer_callback)
    };
    match result {
        Ok(id) => with_console(|console| {
            let _ = writeln!(
                console,
                "Timer started: id={} ticks={} mode={}",
                id.index(),
                ticks,
                if periodic { "periodic" } else { "one-shot" }
            );
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "Timer start failed: {:?}", error);
        }),
    }
}

#[cfg(feature = "shell")]
fn handle_timer_stop() {
    match SHELL_TIMER.stop() {
        Ok(()) => with_console(|console| {
            let _ = writeln!(console, "Timer stopped");
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "Timer stop failed: {:?}", error);
        }),
    }
}

#[cfg(feature = "shell")]
fn print_watchdogs() {
    let count = preempt::watchdog_count();
    with_console(|console| {
        let _ = writeln!(console, "Watchdogs: {}", count);
    });
    let task_count = preempt::task_count();
    for index in 0..task_count {
        let id = TaskId::from_index(index);
        let Some(info) = preempt::watchdog_info(id) else {
            continue;
        };
        with_console(|console| {
            let _ = writeln!(
                console,
                "  id={} timeout={} last_check_in={} deadline={}",
                info.task_id.index(),
                info.timeout_ticks,
                info.last_check_in,
                info.deadline
            );
        });
    }
}

#[cfg(feature = "shell")]
fn handle_watchdog_register(ticks: u32) {
    match preempt::watchdog_register_current(ticks) {
        Ok(()) => with_console(|console| {
            let _ = writeln!(console, "Watchdog registered: timeout={} ticks", ticks);
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "Watchdog register failed: {:?}", error);
        }),
    }
}

#[cfg(feature = "shell")]
fn handle_watchdog_kick() {
    match preempt::watchdog_kick_current() {
        Ok(()) => with_console(|console| {
            let _ = writeln!(console, "Watchdog kicked");
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "Watchdog kick failed: {:?}", error);
        }),
    }
}

#[cfg(feature = "shell")]
fn handle_watchdog_unregister() {
    let Some(id) = preempt::current_task() else {
        with_console(|console| {
            let _ = writeln!(console, "Watchdog unregister failed: NoRunningTask");
        });
        return;
    };
    match preempt::watchdog_unregister(id) {
        Ok(()) => with_console(|console| {
            let _ = writeln!(console, "Watchdog unregistered");
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "Watchdog unregister failed: {:?}", error);
        }),
    }
}

#[cfg(all(feature = "shell", feature = "usb-storage"))]
fn handle_usb(action: UsbAction) {
    match action {
        UsbAction::Insert => match qemu_m3::usb_app::insert() {
            Ok(()) => with_console(|console| {
                let _ = writeln!(console, "USB inserted: mounted");
            }),
            Err(error) => with_console(|console| {
                let _ = writeln!(console, "usb insert failed: {:?}", error);
            }),
        },
        UsbAction::Eject => match qemu_m3::usb_app::eject() {
            Ok(()) => with_console(|console| {
                let _ = writeln!(console, "USB ejected");
            }),
            Err(error) => with_console(|console| {
                let _ = writeln!(console, "usb eject failed: {:?}", error);
            }),
        },
        UsbAction::Status => match qemu_m3::usb_app::status() {
            Ok(status) => with_console(|console| {
                if status.mounted {
                    let _ = writeln!(
                        console,
                        "USB status: mounted cluster={} total={} bytes free={} bytes",
                        status.cluster_size, status.total_bytes, status.free_bytes
                    );
                } else {
                    let _ = writeln!(console, "USB status: ejected");
                }
            }),
            Err(error) => with_console(|console| {
                let _ = writeln!(console, "usb status failed: {:?}", error);
            }),
        },
    }
}

#[cfg(all(feature = "shell", feature = "usb-storage"))]
fn handle_file_list(path: &str) {
    let display = if path.is_empty() { "/" } else { path };
    with_console(|console| {
        let _ = writeln!(console, "USB ls {}:", display);
    });
    let result = qemu_m3::usb_app::list(path, |name, is_dir, size| {
        with_console(|console| {
            if is_dir {
                let _ = writeln!(console, "  {}/", name);
            } else {
                let _ = writeln!(console, "  {} {} bytes", name, size);
            }
        });
    });
    match result {
        Ok(report) => {
            if report.total > report.listed {
                with_console(|console| {
                    let _ = writeln!(
                        console,
                        "  ... {} more entries not shown",
                        report.total - report.listed
                    );
                });
            }
        }
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "ls failed: {:?}", error);
        }),
    }
}

#[cfg(all(feature = "shell", feature = "usb-storage"))]
fn handle_file_read(path: &str) {
    let mut last_byte = None;
    let result = qemu_m3::usb_app::read(path, |chunk| {
        if let Some(&byte) = chunk.last() {
            last_byte = Some(byte);
        }
        with_console(|console| {
            for &byte in chunk {
                console.put_byte(byte);
            }
        });
    });
    match result {
        Ok(total) => with_console(|console| {
            if last_byte != Some(b'\n') {
                let _ = writeln!(console);
            }
            let _ = writeln!(console, "cat: read {} bytes", total);
        }),
        Err(error) => with_console(|console| {
            if last_byte.is_some() && last_byte != Some(b'\n') {
                let _ = writeln!(console);
            }
            let _ = writeln!(console, "cat failed: {:?}", error);
        }),
    }
}

#[cfg(all(feature = "shell", feature = "usb-storage"))]
fn handle_file_write(path: &str, data: &[u8]) {
    match qemu_m3::usb_app::write(path, data) {
        Ok(bytes) => with_console(|console| {
            let _ = writeln!(console, "Wrote {} bytes to {}", bytes, path);
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "write failed: {:?}", error);
        }),
    }
}

#[cfg(all(feature = "shell", feature = "usb-storage"))]
fn handle_file_copy(source: &str, destination: &str) {
    match qemu_m3::usb_app::copy(source, destination) {
        Ok(bytes) => with_console(|console| {
            let _ = writeln!(
                console,
                "Copied {} bytes: {} -> {}",
                bytes, source, destination
            );
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "cp failed: {:?}", error);
        }),
    }
}

#[cfg(all(feature = "shell", feature = "usb-storage"))]
fn handle_file_remove(path: &str) {
    match qemu_m3::usb_app::remove(path) {
        Ok(()) => with_console(|console| {
            let _ = writeln!(console, "Removed {}", path);
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "rm failed: {:?}", error);
        }),
    }
}

#[cfg(all(feature = "shell", feature = "usb-storage"))]
fn handle_file_mkdir(path: &str) {
    match qemu_m3::usb_app::mkdir(path) {
        Ok(()) => with_console(|console| {
            let _ = writeln!(console, "Created directory {}", path);
        }),
        Err(error) => with_console(|console| {
            let _ = writeln!(console, "mkdir failed: {:?}", error);
        }),
    }
}

#[cfg(feature = "shell")]
enum LineAction {
    Continue,
    Reboot,
    Shutdown,
}

#[cfg(feature = "shell")]
fn handle_line(line: &[u8]) -> LineAction {
    match parse_command(line) {
        Command::Empty => LineAction::Continue,
        Command::Help => {
            print_help();
            LineAction::Continue
        }
        Command::Version => {
            print_version();
            LineAction::Continue
        }
        Command::Uptime => {
            print_uptime();
            LineAction::Continue
        }
        Command::Tasks => {
            print_tasks();
            LineAction::Continue
        }
        Command::Errors => {
            print_errors();
            LineAction::Continue
        }
        Command::Demo(action) => {
            handle_demo(action);
            LineAction::Continue
        }
        Command::DemoUsage => {
            with_console(|console| {
                let _ = writeln!(console, "usage: demo start|stop|status");
            });
            LineAction::Continue
        }
        Command::Events => {
            print_events();
            LineAction::Continue
        }
        Command::EventSet(mask) => {
            handle_event_set(mask);
            LineAction::Continue
        }
        Command::EventClear(mask) => {
            handle_event_clear(mask);
            LineAction::Continue
        }
        Command::EventWait { mask, ticks } => {
            handle_event_wait(mask, ticks);
            LineAction::Continue
        }
        Command::EventUsage => {
            with_console(|console| {
                let _ = writeln!(
                    console,
                    "usage: event set <mask>|clear <mask>|wait <mask> <ticks>|status"
                );
            });
            LineAction::Continue
        }
        Command::Timers => {
            print_timers();
            LineAction::Continue
        }
        Command::TimerStart { ticks, periodic } => {
            handle_timer_start(ticks, periodic);
            LineAction::Continue
        }
        Command::TimerStop => {
            handle_timer_stop();
            LineAction::Continue
        }
        Command::TimerUsage => {
            with_console(|console| {
                let _ = writeln!(console, "usage: timer start <ticks> [periodic]|stop");
            });
            LineAction::Continue
        }
        Command::Watchdog => {
            print_watchdogs();
            LineAction::Continue
        }
        Command::WatchdogRegister(ticks) => {
            handle_watchdog_register(ticks);
            LineAction::Continue
        }
        Command::WatchdogKick => {
            handle_watchdog_kick();
            LineAction::Continue
        }
        Command::WatchdogUnregister => {
            handle_watchdog_unregister();
            LineAction::Continue
        }
        Command::BlackboxDump => {
            #[cfg(feature = "blackbox")]
            print_blackbox();
            #[cfg(not(feature = "blackbox"))]
            with_console(|console| {
                let _ = writeln!(console, "blackbox: feature disabled");
            });
            LineAction::Continue
        }
        Command::BlackboxClear => {
            #[cfg(feature = "blackbox")]
            handle_blackbox_clear();
            #[cfg(not(feature = "blackbox"))]
            with_console(|console| {
                let _ = writeln!(console, "blackbox: feature disabled");
            });
            LineAction::Continue
        }
        Command::BlackboxDemo => {
            #[cfg(feature = "blackbox")]
            handle_blackbox_demo();
            #[cfg(not(feature = "blackbox"))]
            with_console(|console| {
                let _ = writeln!(console, "blackbox: feature disabled");
            });
            LineAction::Continue
        }
        #[cfg(feature = "usb-storage")]
        Command::Usb(action) => {
            handle_usb(action);
            LineAction::Continue
        }
        #[cfg(feature = "usb-storage")]
        Command::UsbUsage => {
            with_console(|console| {
                let _ = writeln!(console, "usage: usb insert|eject|status");
            });
            LineAction::Continue
        }
        #[cfg(feature = "usb-storage")]
        Command::FileList(path) => {
            handle_file_list(path);
            LineAction::Continue
        }
        #[cfg(feature = "usb-storage")]
        Command::FileRead(path) => {
            handle_file_read(path);
            LineAction::Continue
        }
        #[cfg(feature = "usb-storage")]
        Command::FileWrite { path, data } => {
            handle_file_write(path, data);
            LineAction::Continue
        }
        #[cfg(feature = "usb-storage")]
        Command::FileCopy {
            source,
            destination,
        } => {
            handle_file_copy(source, destination);
            LineAction::Continue
        }
        #[cfg(feature = "usb-storage")]
        Command::FileRemove(path) => {
            handle_file_remove(path);
            LineAction::Continue
        }
        #[cfg(feature = "usb-storage")]
        Command::FileMkdir(path) => {
            handle_file_mkdir(path);
            LineAction::Continue
        }
        Command::Reboot => {
            with_console(|console| {
                let _ = writeln!(console, "Rebooting...");
            });
            LineAction::Reboot
        }
        Command::Shutdown => {
            with_console(|console| {
                let _ = writeln!(console, "Shutting down...");
            });
            LineAction::Shutdown
        }
        Command::Unknown(name) => {
            with_console(|console| {
                let _ = write!(console, "unknown command: ");
                for &byte in name {
                    console.put_byte(byte);
                }
                let _ = writeln!(console);
            });
            LineAction::Continue
        }
    }
}

#[cfg(feature = "shell")]
fn print_prompt() {
    with_console(|console| {
        let _ = write!(console, "nano-rx> ");
    });
}

#[cfg(feature = "shell")]
extern "C" fn task_shell(_arg: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "NANO-RX READY");
    });
    #[cfg(all(feature = "blackbox", feature = "robot"))]
    if qemu_m3::blackbox_app::take_demo_dump_request() {
        with_console(|console| {
            let _ = writeln!(console, "BLACKBOX DEMO DUMP BEGIN");
        });
        print_blackbox();
        with_console(|console| {
            let _ = writeln!(console, "BLACKBOX DEMO DUMP END");
        });
    }
    print_prompt();

    let mut editor = LineEditor::new();
    loop {
        let Ok(byte) = qemu_m3::uart_rx::receive_byte() else {
            continue;
        };
        match editor.feed(byte) {
            LineEvent::Ignored => {}
            LineEvent::Echo(byte) => {
                with_console(|console| console.put_byte(byte));
            }
            LineEvent::Backspace => {
                with_console(|console| {
                    console.write_byte(0x08);
                    console.write_byte(b' ');
                    console.write_byte(0x08);
                });
            }
            LineEvent::End { too_long } => {
                with_console(|console| console.put_byte(b'\n'));
                if too_long || editor.is_too_long() {
                    with_console(|console| {
                        let _ = writeln!(
                            console,
                            "error: line too long (max {} bytes)",
                            MAX_LINE_BYTES
                        );
                    });
                    editor.reset();
                    print_prompt();
                } else {
                    let action = handle_line(editor.line());
                    editor.reset();
                    match action {
                        LineAction::Continue => print_prompt(),
                        LineAction::Reboot => cortex_m_arch::boot::system_reset(),
                        LineAction::Shutdown => semihosting::exit(0),
                    }
                }
            }
        }
    }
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

#[cfg(feature = "shell")]
extern "C" fn task_demo_producer(_arg: u32) -> ! {
    let mut sequence = 0u32;
    loop {
        if !DEMO_RUNNING.load(Ordering::Acquire) {
            let _ = preempt::sleep(DEMO_IDLE_SLEEP_TICKS);
            continue;
        }

        sequence = sequence.wrapping_add(1);
        if DEMO_QUEUE.send(sequence).is_err() {
            let _ = preempt::sleep(1);
            continue;
        }

        if DEMO_LOCK.lock().is_ok() {
            DEMO_PRODUCED.fetch_add(1, Ordering::Relaxed);
            let _ = DEMO_LOCK.unlock();
        }
    }
}

#[cfg(feature = "shell")]
extern "C" fn task_demo_consumer(_arg: u32) -> ! {
    loop {
        let Ok(value) = DEMO_QUEUE.receive() else {
            continue;
        };

        if DEMO_LOCK.lock().is_ok() {
            DEMO_CONSUMED.fetch_add(1, Ordering::Relaxed);
            let sum = DEMO_CHECKSUM.load(Ordering::Relaxed).wrapping_add(value);
            DEMO_CHECKSUM.store(sum, Ordering::Relaxed);
            let _ = DEMO_LOCK.unlock();
        }

        // Pace the consumer so the queue fills and blocks the producer,
        // exercising both blocking paths without saturating the CPU.
        let _ = preempt::sleep(DEMO_CONSUMER_SLEEP_TICKS);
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
    #[cfg(feature = "blackbox")]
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
    {
        // SAFETY: `main` runs once; each static stack is borrowed exactly once
        // here and moved into `preempt::spawn`, which owns it for `'static`.
        let stack_shell: &'static mut [u32] =
            unsafe { &mut (*core::ptr::addr_of_mut!(STACK_SHELL)).0 };
        if preempt::spawn(stack_shell, task_shell, 0, SHELL_PRIORITY).is_err() {
            fail(1);
        }
    }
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
    {
        // SAFETY: as above, `STACK_DEMO_PRODUCER` is borrowed once.
        let stack_demo_producer: &'static mut [u32] =
            unsafe { &mut (*core::ptr::addr_of_mut!(STACK_DEMO_PRODUCER)).0 };
        // SAFETY: as above, `STACK_DEMO_CONSUMER` is borrowed once.
        let stack_demo_consumer: &'static mut [u32] =
            unsafe { &mut (*core::ptr::addr_of_mut!(STACK_DEMO_CONSUMER)).0 };
        if preempt::spawn(stack_demo_producer, task_demo_producer, 3, DEMO_PRIORITY).is_err() {
            fail(4);
        }
        if preempt::spawn(stack_demo_consumer, task_demo_consumer, 4, DEMO_PRIORITY).is_err() {
            fail(5);
        }
    }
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
