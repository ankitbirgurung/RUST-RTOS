#![no_std]
#![no_main]

//! Milestone 5 interactive UART shell image for QEMU MPS2 AN386.
//!
//! `UART0RX` passes each received byte to a fixed-capacity preemptive queue
//! with `send_from_isr`. The highest-priority shell task blocks on that queue,
//! edits one command line with no heap, and handles `help`, `uptime`, `tasks`,
//! and `errors`. Two lower-priority demo tasks sleep in a loop so `tasks`
//! reports live state, priority, and fill-pattern peak stack use. The shell
//! runs until QEMU is stopped; there is no exit command.

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m::peripheral::NVIC;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::selftest::KERNEL_CASES;
use kernel::shell::{parse_command, Command, LineEditor, LineEvent, MAX_LINE_BYTES};
use kernel::task::{TaskId, TaskState};
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;
use mps2_an386::Interrupt;

const SHELL_PRIORITY: preempt::Priority = 3;
const HEARTBEAT_PRIORITY: preempt::Priority = 2;
const WORKER_PRIORITY: preempt::Priority = 1;

const HEARTBEAT_SLEEP_TICKS: u32 = 250;
const WORKER_SLEEP_TICKS: u32 = 40;

#[repr(align(8))]
struct AlignedStack([u32; 1024]);

static mut STACK_SHELL: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_HEARTBEAT: AlignedStack = AlignedStack([0; 1024]);
static mut STACK_WORKER: AlignedStack = AlignedStack([0; 1024]);

static HEARTBEAT_COUNT: AtomicU32 = AtomicU32::new(0);
static WORKER_COUNT: AtomicU32 = AtomicU32::new(0);

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    preempt::on_tick(now);
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    // The boot self-test owns Timer0 and clears it through this handler. The
    // shell itself does not use Timer0.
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
        let _ = writeln!(console, "  help    - show this command list");
        let _ = writeln!(
            console,
            "  uptime  - show kernel uptime in ticks and milliseconds"
        );
        let _ = writeln!(
            console,
            "  tasks   - show task ID, state, priority, and peak stack use"
        );
        let _ = writeln!(
            console,
            "  errors  - show kernel errors and UART receive loss counters"
        );
    });
}

fn print_uptime() {
    let ticks = preempt::now();
    let ms = kernel::time::ticks_to_ms(ticks);
    with_console(|console| {
        let _ = writeln!(console, "Uptime: {} ticks ({} ms)", ticks, ms);
    });
}

fn print_tasks() {
    let count = preempt::task_count();
    with_console(|console| {
        let _ = writeln!(console, "Tasks: {}", count);
    });
    for index in 0..count {
        let id = TaskId::from_index(index);
        let Some(info) = preempt::task_info(id) else {
            continue;
        };
        with_console(|console| {
            let _ = writeln!(
                console,
                "  id={} state={} priority={} stack={}/{} words ({} / {} bytes)",
                info.id.index(),
                state_name(info.state),
                info.priority,
                info.stack_used_words,
                info.stack_total_words,
                info.stack_used_bytes(),
                info.stack_total_bytes()
            );
        });
    }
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

fn handle_line(line: &[u8]) {
    match parse_command(line) {
        Command::Empty => {}
        Command::Help => print_help(),
        Command::Uptime => print_uptime(),
        Command::Tasks => print_tasks(),
        Command::Errors => print_errors(),
        Command::Unknown(name) => {
            with_console(|console| {
                let _ = write!(console, "unknown command: ");
                for &byte in name {
                    console.put_byte(byte);
                }
                let _ = writeln!(console);
            });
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
        let _ = writeln!(console, "QEMU-SHELL READY");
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
                } else {
                    handle_line(editor.line());
                }
                editor.reset();
                print_prompt();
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

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-SHELL RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

#[entry]
fn main() -> ! {
    let mut core = cortex_m_arch::boot::init();
    let mut console = qemu_m3::boot::prepare();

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

    // Enable the receive interrupt before the scheduler starts so bytes typed
    // during startup wait in the RX queue. `init` also drains any byte that
    // arrived before RX_INTEN was set.
    qemu_m3::uart_rx::init();
    // SAFETY: this image defines the UART0RX handler and owns the UART0 RX
    // interrupt line; the handler only drains UART0 into the static RX queue.
    unsafe {
        NVIC::unmask(Interrupt::UART0RX);
    }

    let _ = writeln!(console, "Boot stage     : starting interactive UART shell");

    // SAFETY: `main` runs once; each static stack is borrowed exactly once here
    // and moved into `preempt::spawn`, which owns it for `'static`.
    let stack_shell: &'static mut [u32] = unsafe { &mut (*core::ptr::addr_of_mut!(STACK_SHELL)).0 };
    // SAFETY: as above, `STACK_HEARTBEAT` is borrowed once for the heartbeat task.
    let stack_heartbeat: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_HEARTBEAT)).0 };
    // SAFETY: as above, `STACK_WORKER` is borrowed once for the worker task.
    let stack_worker: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_WORKER)).0 };

    if preempt::spawn(stack_shell, task_shell, 0, SHELL_PRIORITY).is_err() {
        fail(1);
    }
    if preempt::spawn(stack_heartbeat, task_heartbeat, 1, HEARTBEAT_PRIORITY).is_err() {
        fail(2);
    }
    if preempt::spawn(stack_worker, task_worker, 2, WORKER_PRIORITY).is_err() {
        fail(3);
    }

    preempt::start()
}
