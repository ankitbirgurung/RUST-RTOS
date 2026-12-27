#![no_std]
#![no_main]

//! NANO-RX v0.2.0 product image for QEMU MPS2 AN386.
//!
//! The product boots with a short identification line, runs the required
//! kernel/platform self-tests silently, and starts a small interactive system:
//! a highest-priority shell task, a heartbeat task, a worker task, and a
//! producer/consumer demo. `UART0RX` passes each received byte to a
//! fixed-capacity preemptive queue with `send_from_isr`; the shell task blocks
//! on that queue and edits one command line with no heap. The shell handles
//! `help`, `version`, `uptime`, `tasks`, `errors`, `demo start|stop|status`,
//! `reboot`, and `shutdown`, and stays running until the user shuts it down.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::peripheral::NVIC;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::{AUTHOR, BUILD_ID, DIAGNOSTICS, KERNEL_VERSION, RELEASE_YEAR};
use kernel::selftest::KERNEL_CASES;
use kernel::shell::{parse_command, Command, DemoAction, LineEditor, LineEvent, MAX_LINE_BYTES};
use kernel::task::{TaskId, TaskState};
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;
use mps2_an386::{Interrupt, ARCHITECTURE_NAME, PLATFORM_NAME};

const SHELL_PRIORITY: preempt::Priority = 3;
const HEARTBEAT_PRIORITY: preempt::Priority = 2;
const WORKER_PRIORITY: preempt::Priority = 1;
const DEMO_PRIORITY: preempt::Priority = 2;

const HEARTBEAT_SLEEP_TICKS: u32 = 250;
const WORKER_SLEEP_TICKS: u32 = 40;
const DEMO_IDLE_SLEEP_TICKS: u32 = 20;
const DEMO_CONSUMER_SLEEP_TICKS: u32 = 2;

/// Number of messages the producer/consumer demo queue can hold.
const DEMO_QUEUE_CAPACITY: usize = 8;

#[repr(align(32))]
struct AlignedStack([u32; 1024]);

static mut STACK_SHELL: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_HEARTBEAT: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_WORKER: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_DEMO_PRODUCER: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_DEMO_CONSUMER: AlignedStack = AlignedStack([0; 1024]);

static HEARTBEAT_COUNT: AtomicU32 = AtomicU32::new(0);
static WORKER_COUNT: AtomicU32 = AtomicU32::new(0);

static DEMO_QUEUE: preempt::Queue<DEMO_QUEUE_CAPACITY> = preempt::Queue::new();
static DEMO_LOCK: preempt::Mutex = preempt::Mutex::new();
static DEMO_RUNNING: AtomicBool = AtomicBool::new(false);
static DEMO_PRODUCED: AtomicU32 = AtomicU32::new(0);
static DEMO_CONSUMED: AtomicU32 = AtomicU32::new(0);
static DEMO_CHECKSUM: AtomicU32 = AtomicU32::new(0);

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = preempt::on_tick(now);
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    // The boot self-test owns Timer0 and clears it through this handler. The
    // product shell itself does not use Timer0.
    mps2_an386::selftest::timer0_isr();
}

#[cortex_m_rt::interrupt]
fn UART0RX() {
    qemu_m3::uart_rx::handle_interrupt();
}

fn state_name(state: TaskState) -> &'static str {
    match state {
        TaskState::Ready => "Ready",
        TaskState::Running => "Running",
        TaskState::Sleeping => "Sleeping",
        TaskState::Waiting => "Waiting",
        TaskState::Completed => "Completed",
    }
}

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
            "  tasks    - show task state, priority, CPU usage, and peak stack use"
        );
        let _ = writeln!(
            console,
            "  demo     - demo start|stop|status (producer/consumer queue and mutex)"
        );
        let _ = writeln!(
            console,
            "  errors   - show kernel errors and UART receive loss counters"
        );
        let _ = writeln!(console, "  reboot   - reset the system and boot again");
        let _ = writeln!(
            console,
            "  shutdown - exit QEMU with status 0 through semihosting"
        );
    });
}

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

fn print_uptime() {
    let ticks = preempt::now();
    let ms = kernel::time::ticks_to_ms(ticks);
    with_console(|console| {
        let _ = writeln!(console, "Uptime: {} ticks ({} ms)", ticks, ms);
    });
}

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
        let _ = writeln!(console);
    });
}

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

struct DemoSnapshot {
    running: bool,
    produced: u32,
    consumed: u32,
    checksum: u32,
    queued: u32,
}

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

enum LineAction {
    Continue,
    Reboot,
    Shutdown,
}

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

fn print_prompt() {
    with_console(|console| {
        let _ = write!(console, "nano-rx> ");
    });
}

extern "C" fn task_shell(_arg: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "NANO-RX READY");
    });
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
    let mut console = qemu_m3::boot::prepare_product(&mut core.NVIC);

    timer::init(&mut core.SYST);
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
    DIAGNOSTICS.reset_runtime_counters();
    timer::init(&mut core.SYST);
    core::hint::black_box(&mps2_an386::__INTERRUPTS);

    // Enable the receive interrupt before the scheduler starts so bytes typed
    // during startup wait in the RX queue. `init` also drains any byte that
    // arrived before RX_INTEN was set.
    qemu_m3::uart_rx::init();
    // SAFETY: this image defines the UART0RX handler and owns the UART0 RX
    // interrupt line; the handler only drains UART0 into the static RX queue.
    unsafe {
        NVIC::unmask(Interrupt::UART0RX);
    }

    // SAFETY: `main` runs once; each static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_shell: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_SHELL)).0 };
    // SAFETY: as above, `STACK_HEARTBEAT` is borrowed once for the heartbeat task.
    let stack_heartbeat: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_HEARTBEAT)).0 };
    // SAFETY: as above, `STACK_WORKER` is borrowed once for the worker task.
    let stack_worker: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_WORKER)).0 };
    // SAFETY: as above, `STACK_DEMO_PRODUCER` is borrowed once for the demo producer.
    let stack_demo_producer: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_DEMO_PRODUCER)).0 };
    // SAFETY: as above, `STACK_DEMO_CONSUMER` is borrowed once for the demo consumer.
    let stack_demo_consumer: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_DEMO_CONSUMER)).0 };

    if preempt::spawn(stack_shell, task_shell, 0, SHELL_PRIORITY).is_err() {
        fail(1);
    }
    if preempt::spawn(stack_heartbeat, task_heartbeat, 1, HEARTBEAT_PRIORITY).is_err() {
        fail(2);
    }
    if preempt::spawn(stack_worker, task_worker, 2, WORKER_PRIORITY).is_err() {
        fail(3);
    }
    if preempt::spawn(stack_demo_producer, task_demo_producer, 3, DEMO_PRIORITY).is_err() {
        fail(4);
    }
    if preempt::spawn(stack_demo_consumer, task_demo_consumer, 4, DEMO_PRIORITY).is_err() {
        fail(5);
    }

    preempt::start()
}
