# NANO-RX

NANO-RX is a minimal `#![no_std]` Rust RTOS. This repository contains **one
firmware target** (the QEMU MPS2 AN386 in [`firmware/`](firmware/)) built as
eleven images:

> **The firmware images to run are:**
>
> ```text
> target\firmware\qemu-shell.elf              interactive UART shell (help, uptime, tasks, errors)
> target\firmware\qemu-preempt-priority.elf   fixed-priority preemption test
> target\firmware\qemu-preempt-mutex.elf      blocking mutex with priority inheritance
> target\firmware\qemu-preempt-queue.elf      blocking queue and ISR-safe send test
> target\firmware\qemu-preempt-isr-sleep.elf  ISR queue send preserves a recorded sleep
> target\firmware\qemu-preempt-sleep.elf      preemptive sleep, wake times, idle WFI
> target\firmware\qemu-preempt-slice.elf      SysTick time slicing (1 ms slices)
> target\firmware\qemu-preempt-yield.elf      PendSV switching on task yield
> target\firmware\qemu-preempt-overflow.elf   stack-overflow canary detection
> target\firmware\qemu-capi.elf               C ABI tasks (C11) using every nano_rx_* function
> target\firmware\qemu-m3.elf                 cooperative executor compatibility scenario
> ```
>
> Build them with `tools/build.ps1` and run them with `qemu-system-arm`. The
> `.bin` files next to them are only for size and structural verification;
> QEMU loads the `.elf` files directly.

The **preemptive scheduler is NANO-RX's main API**: static tasks with fixed
priorities, `PendSV` context switching, tick-based sleep, a blocking mutex with
priority inheritance, and a fixed-size message queue with an interrupt-safe
send. On top of it, `qemu-shell` adds an interrupt-driven UART0 receive driver,
a no-heap line editor and shell task, and read-only task/stack diagnostics. The
C ABI stage adds a separate [`capi`](capi/) crate and public
[`include/nano_rx.h`](include/nano_rx.h) header so tasks and interrupt hooks can
be written in C on top of the same preemptive runtime; `qemu-capi` exercises
every C ABI function from C tasks. The cooperative executor remains supported
and working as a compatibility path; `qemu-m3` exercises it, and it has no new
features. See [Main API: preemptive tasks](#main-api-preemptive-tasks) and
[C ABI](#c-abi-capi-and-includenano_rxh) below.

To keep the project small and easy to track, the earlier STM32F446RE examples
(`boot`, `blink`, `multitask`), the STM32 hardware crate, and the auxiliary
`qemu-fault`/`qemu-bad` test images have been removed. All runnable images come
from the single `firmware` package.

**About "386":** `mps2-an386` is an **Arm Cortex-M4** board model in QEMU, not
an Intel 386 and not x86. QEMU emulates that board, so the firmware is built for
the Arm `thumbv7em-none-eabihf` target.

## Verification status

| Check | Status |
| --- | --- |
| `cargo fmt --all -- --check` | Passes |
| `cargo test --workspace --locked` | Passes: 105 host tests (69 kernel unit + 36 integration) |
| `cargo clippy --workspace --release --locked -- -D warnings` | Passes |
| Target clippy for the firmware | Passes (all eleven binaries, including `capi` and `qemu-capi`) |
| C ABI build-time layout check | Passes: `capi/build.rs` compiles a generated C11 `_Static_assert` probe with `arm-none-eabi-gcc` against `include/nano_rx.h`; Rust const asserts compare `nano_rx_mutex_t`/`nano_rx_queue_t` storage to `Mutex`/`Queue<8>` |
| `tools/build.ps1` | Passes: builds and verifies `qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, `qemu-shell`, and `qemu-capi` |
| `tests/verify_image.ps1` | Passes for all built `target\firmware\*.{elf,bin}` |
| `PendSV`/`SVCall` disassembly | Inspected with `llvm-objdump` in `qemu-preempt-sleep.elf`, `qemu-preempt-overflow.elf`, `qemu-preempt-priority.elf`, and `qemu-preempt-mutex.elf`; frame save/restore, BASEPRI start sequence, outgoing-stack canary/PSP checks, and priority selection path confirmed. In `qemu-capi.elf`, the C minimum-stack task `task_min` compiles to a four-instruction flag store and spin loop with no stack frame |
| C ABI/ELF inspection | `llvm-nm` confirms all twelve exported C ABI functions (`nano_rx_abi_version`, `nano_rx_task_create`, `nano_rx_start`, `nano_rx_sleep`, `nano_rx_yield`, `nano_rx_mutex_*`, `nano_rx_queue_*`) and the `qemu_capi_*`/`task_min` C demo symbols are present in `qemu-capi.elf` (C function-pointer constants have the Thumb bit set) and that no exported C ABI or C demo symbols are pulled into the other ten images; ELF attributes show Cortex-M4 hard-float (`VFPv4-D16`, VFP args) for the C object |
| Execution in QEMU | **NOT RUN** for the current stage here (`qemu-system-arm` is not installed). User-reported external QEMU 8.2.2 run on commit `d4fe6db` (the previous C ABI stage) passed all ten exit-based images then present (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, `qemu-capi`) and the interactive `qemu-shell` echo behavior. The current images rebuilt after the pre-start scheduling and odd-word stack fixes are **NOT RUN** here or externally. |
| Physical hardware | **Not applicable** — no hardware target is kept in this repository |

The host tests execute on the x86_64 host. Target compilation only builds and
structurally verifies the image. Neither replaces actually running the ELF in
QEMU.

## Quick start

Prerequisites: `rustup` with a stable toolchain, the
`thumbv7em-none-eabihf` target, the `clippy`, `rustfmt`, and
`llvm-tools-preview` components, the Arm GNU Toolchain (`arm-none-eabi-gcc` and
`arm-none-eabi-ar`, verified with 16.2.Rel1) for the C ABI demo, and PowerShell
for the helper scripts. `tools/build.ps1` finds the Arm toolchain on `PATH`,
from `ARM_NONE_EABI_GCC`/`ARM_NONE_EABI_AR`, or under `Program Files\Arm`; set
the environment variables for manual target builds. For running the image,
install `qemu-system-arm` and make sure it is on `PATH`.

```powershell
# Host tests and checks.
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --release --locked -- -D warnings

# Build and verify all eleven QEMU firmware images.
# Output: target\firmware\{qemu-m3,qemu-preempt-yield,qemu-preempt-slice,qemu-preempt-sleep,qemu-preempt-overflow,qemu-preempt-priority,qemu-preempt-mutex,qemu-preempt-queue,qemu-preempt-isr-sleep,qemu-shell,qemu-capi}.elf
# (run the .elf files) and matching .bin files (inspection only).
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build.ps1
```

### Run in QEMU manually

Use the same QEMU flags for any of the ten exit-based ELF files, for example
the preemptive mutex image:

```powershell
qemu-system-arm -machine mps2-an386 -cpu cortex-m4 -display none -serial stdio -monitor none -semihosting-config enable=on,target=native -icount shift=0,sleep=off -kernel target\firmware\qemu-preempt-mutex.elf
```

For the interactive shell, use the helper script (it builds unless `-SkipBuild`
is passed and connects the terminal to the serial console):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\run_shell.ps1
```

Or use the harness, which runs the ten exit-based images plus an interactive
serial test of `qemu-shell`, applies a timeout, continues after a failure,
checks each output/reply, and writes `target\qemu-results.log`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\test_qemu.ps1
```

Every image first runs the same 12 boot self-tests. For example,
`qemu-preempt-mutex` output includes:

```text
NANO-RX OPERATING SYSTEM
...
[PASS] kernel.empty_executor
[PASS] kernel.task_lifecycle
[PASS] kernel.round_robin
[PASS] kernel.notifications
[PASS] kernel.sleep_semantics
[PASS] kernel.sleep_clamp
[PASS] arch.vtor_stack_fpu
[PASS] arch.critical_section
[PASS] memory.layout
[PASS] platform.uart
[PASS] timer.systick
[PASS] interrupt.timer0_nvic
Tests Passed : 12
Tests Failed : 0
Tests Skipped: 0
System Status: READY
...
QEMU-PREEMPT-MUTEX RESULT: PASS
```

The preemptive images then print their own scenario summary and final marker:

- `qemu-preempt-priority`: four tasks at fixed priorities HIGH (2), MID_A (1),
  MID_B (1), and LOW (0) run highest-ready-first, with equal-priority mids
  rotating round-robin; a waking HIGH preempts busy-looping LOW at the next
  tick, and idle runs only when every task sleeps; final marker
  `QEMU-PREEMPT-PRIORITY RESULT: PASS`.
- `qemu-preempt-mutex`: HIGH (2), MID (1), and LOW (0) share a blocking mutex.
  LOW holds the lock while HIGH sleeps; MID wakes first and stays runnable, then
  HIGH wakes and blocks on the mutex. Priority inheritance boosts LOW so it
  releases the lock and hands it to HIGH before MID can run, and the image also
  checks recursive/nested lock errors, non-owner unlock, and interrupt-context
  errors; final marker `QEMU-PREEMPT-MUTEX RESULT: PASS`.
- `qemu-preempt-queue`: HIGH (2) receives and LOW (0) sends through a fixed
  2-message queue. The scenario checks blocking receive from an empty queue,
  blocking send to a full queue, and non-blocking Timer0 interrupt sends (both
  the full-queue error path and waking a blocked receiver); final marker
  `QEMU-PREEMPT-QUEUE RESULT: PASS`.
- `qemu-preempt-isr-sleep`: HIGH (2) blocks on an empty queue. LOW (0), inside
  `interrupt::free`, pends Timer0 and calls `sleep(50)`; the Timer0 handler
  calls `send_from_isr`, waking HIGH. The interrupt send must only pend
  `PendSV` and preserve LOW's recorded sleep, so LOW must sleep at least 50
  ticks; final marker `QEMU-PREEMPT-ISR-SLEEP RESULT: PASS`. This image fails
  before the `try_send` fix and passes after it.
- `qemu-preempt-sleep`: two tasks sleep for different durations, wake-up deltas
  and wake order are checked, and the built-in idle task runs `WFI` when no
  task is ready; final marker `QEMU-PREEMPT-SLEEP RESULT: PASS`.
- `qemu-preempt-slice`: two tasks that never yield both make progress under
  1 ms SysTick time slices while integer and FPU patterns survive; final marker
  `QEMU-PREEMPT-SLICE RESULT: PASS`.
- `qemu-preempt-yield`: two tasks alternate for 16 yields while integer
  (`r4`..`r11`) and FPU (`s16`..`s31`) patterns survive each switch; final
  marker `QEMU-PREEMPT-YIELD RESULT: PASS`.
- `qemu-preempt-overflow`: task A deliberately overwrites the canary at the low
  end of its stack and yields; `PendSV` must report `FaultCode::StackOverflow`
  with task A's ID and halt before task B runs; final marker
  `QEMU-PREEMPT-OVERFLOW RESULT: PASS`.
- `qemu-capi`: Rust performs boot self-tests, SysTick, Timer0/NVIC setup, and
  the final PASS/FAIL report; three tasks written in C (`firmware/csrc/
  qemu_capi_demo.c`) are created and started through the public C ABI in
  `include/nano_rx.h`. Before `nano_rx_start`, yield and sleep must return
  `NANO_RX_ERR_INVALID_TASK` without pending PendSV, both before any task
  exists and after tasks are created. The C tasks exercise every ABI function:
  sleep, yield, mutex lock/unlock (including recursive, nested, and non-owner
  errors), blocking queue send/receive, NULL/misaligned pointer rejection,
  invalid stack size and non-Thumb entry rejection, and
  `nano_rx_queue_send_from_isr` from Timer0 (full-queue error, interrupt-context
  rejection of task-only calls, and waking a blocked receiver). One task runs
  on the minimum 80-word stack with no stack frame so tick-driven switches
  exercise the minimum-stack save/restore. Final marker
  `QEMU-CAPI RESULT: PASS`; any failed check prints
  `QEMU-CAPI RESULT: FAIL (stage 0x...)`.
- `qemu-shell`: boots the same 12 self-tests, enables the UART0 RX interrupt
  (IRQ 0), and starts a highest-priority shell task plus two sleeping demo
  tasks. The RX handler queues each received byte with `send_from_isr` and
  counts dropped/overrun bytes. The shell task blocks on that queue and handles
  echo, backspace, CR/LF/CRLF, overlong lines, and unknown commands with no
  heap. Echo stops once the 64-byte line buffer is full: excess printable bytes
  are counted but not echoed, and backspace discards excess bytes first before
  erasing visible text. Commands are `help`, `uptime`, `tasks` (ID, state,
  priority, and fill-pattern peak stack use), and `errors` (kernel error/fault
  state and UART RX loss counters). It prints `QEMU-SHELL READY` and a
  `nano-rx> ` prompt and runs until QEMU is stopped; the automated harness
  feeds commands over serial stdin, verifies each reply, then terminates QEMU
  at the test timeout.

The cooperative compatibility image `qemu-m3` prints `QEMU-M3 RESULT: PASS`
after its six-task cooperative scenario passes.

Every exit-based image exits 0 only if its self-tests and scenario checks pass;
`qemu-shell` stays interactive and is checked by its serial transcript. These
outputs have **not** been observed in this environment because QEMU is not
installed. The user reported that an external QEMU 8.2.2 run on commit
`d4fe6db` passed all ten exit-based images then present (`qemu-m3`,
`qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`,
`qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`,
`qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and `qemu-capi`) and the
interactive `qemu-shell` echo behavior. The current rebuilt images (after the
pre-start scheduling and odd-word stack fixes) are **NOT RUN** here or
externally.

## Repository layout

```text
.
|-- Cargo.toml                 Workspace manifest
|-- Cargo.lock                 Pinned dependency versions
|-- rust-toolchain.toml        Toolchain, target, components
|-- .cargo/config.toml         Thumb target link flag; no default target
|-- include/
|   `-- nano_rx.h              Public C ABI header, lifetime and interrupt rules
|-- capi/                      C ABI crate (nano_rx_capi; bare-metal ARM only)
|   |-- build.rs               Arm GCC C11 _Static_assert layout probe
|   `-- src/
|       |-- lib.rs             extern "C" API, validation, layout const asserts
|       `-- layout.rs          Shared ABI constants used by Rust and the C probe
|-- kernel/                    Hardware-independent, zero-unsafe, no_std kernel
|   `-- src/
|       |-- lib.rs             Kernel root (#![forbid(unsafe_code)])
|       |-- task.rs            Task trait, actions, context, TaskId, TaskState
|       |-- scheduler.rs       Pure Schedule state + cooperative task storage
|       |-- preempt.rs         Safe preemptive scheduler state (Schedule + SPs/bounds/priorities/mutex blocking)
|       |-- mutex.rs           Mutex owner/waiter state and error types
|       |-- queue.rs           Fixed-size message queue state and error types
|       |-- shell.rs           Fixed-buffer line editor and shell command parser
|       |-- stack.rs           Stack bounds, canary, fill pattern, peak-use scan
|       |-- context.rs         Safe Cortex-M initial stack frame builder
|       |-- executor.rs        Cooperative executor (compatibility path), idle loop, step/run
|       |-- notification.rs    IrqSignal mailbox and notification semantics
|       |-- time.rs            Tick/ms conversion, MAX_SLEEP_TICKS, deadlines
|       |-- platform.rs        Platform trait (critical section, idle wait)
|       |-- diag.rs            ErrorCode, FaultCode, RuntimeDiagnostics, DIAGNOSTICS
|       `-- selftest.rs        SelfTestRunner framework and KERNEL_CASES
|-- arch/
|   `-- cortex-m/              Cortex-M architecture crate (bare-metal ARM only)
|       `-- src/
|           |-- lib.rs         VTOR setup, barriers, panic handler
|           |-- boot.rs        boot::init()
|           |-- interrupt.rs   CortexMPlatform (PRIMASK critical sections)
|           |-- idle.rs        WFI wrapper
|           |-- context.rs     PendSV/SVCall context switch assembly
|           |-- preempt.rs     Preemptive runtime, spawn/start/yield, read-only task snapshots
|           `-- fault.rs       [FAULT]/[STACK OVERFLOW]/[PANIC] capture, reporters, trampolines
|-- platforms/
|   `-- mps2-an386/            QEMU MPS2 AN386 platform crate (mps2_an386)
|       |-- memory.x           MPS2 AN386 linker regions
|       |-- device.x           Weak IRQ handler aliases (32 external IRQs)
|       `-- src/               UART0, SysTick, Timer0, semihosting, self-tests
|-- firmware/                  THE firmware package (bins: qemu-m3, qemu-preempt-*, qemu-shell, qemu-capi)
|   |-- Cargo.toml
|   |-- build.rs               Copies memory.x/device.x; compiles/archives the C demo with Arm GCC
|   |-- csrc/
|   |   `-- qemu_capi_demo.c   C tasks and Timer0 hook using every nano_rx_* ABI function
|   `-- src/
|       |-- lib.rs
|       |-- boot.rs            Shared boot preparation and self-tests
|       |-- preempt_test.rs    Integer/FPU register-preservation probe assembly
|       |-- uart_rx.rs         Interrupt-driven UART0 RX queue and loss counters
|       |-- bin/qemu-shell.rs  Interactive shell image (shell + two demo tasks)
|       |-- bin/qemu-preempt-priority.rs  Fixed-priority preemption test image
|       |-- bin/qemu-preempt-mutex.rs     Blocking mutex priority-inheritance test image
|       |-- bin/qemu-preempt-queue.rs     Blocking queue and ISR-safe send test image
|       |-- bin/qemu-preempt-isr-sleep.rs ISR queue send preserves a recorded sleep
|       |-- bin/qemu-preempt-sleep.rs     Preemptive sleep/wake and idle-WFI test image
|       |-- bin/qemu-preempt-slice.rs     SysTick time-slicing test image
|       |-- bin/qemu-preempt-yield.rs     Preemptive yield/register test image
|       |-- bin/qemu-preempt-overflow.rs  Stack-overflow canary-detection test image
|       |-- bin/qemu-capi.rs   Rust boot/timer/report harness for the C ABI tasks
|       `-- bin/qemu-m3.rs     Cooperative executor compatibility scenario
|-- tests/
|   |-- README.md
|   |-- verify_image.ps1       Host-only ELF/BIN structural checks
|   `-- runtime/               Host integration tests for the kernel
|-- tools/
|   |-- build.ps1              Builds and verifies all eleven QEMU images
|   |-- test_qemu.ps1          Runs ten exit images plus the interactive shell test, saves qemu-results.log
|   |-- run_shell.ps1          Launches qemu-shell interactively on the terminal
|   `-- common.ps1             Tool lookup helpers (LLVM and Arm GNU Toolchain)
|-- README.md
|-- ARCHITECTURE.md
|-- DEVELOPMENT.md
|-- BENCHMARKS.md
`-- MEMORY.md
```

## Main API: preemptive tasks

Firmware uses `cortex_m_arch::preempt` (backed by `kernel::PreemptScheduler`)
as the primary task API. Tasks are plain `extern "C" fn(u32) -> !` functions
with their own static stacks; the architecture runtime owns the context switch
and the kernel owns the scheduling state.

```rust
use cortex_m_arch::preempt;

#[repr(align(8))]
struct Stack([u32; 1024]);
static mut WORKER_STACK: Stack = Stack([0; 1024]);

extern "C" fn worker(_arg: u32) -> ! {
    loop {
        // Blocks until the next 10 ticks; other tasks run meanwhile.
        preempt::sleep(10);
    }
}

// In main, after timer::init():
// SAFETY: this image runs once and borrows the static stack exactly once.
let stack = unsafe { &mut *core::ptr::addr_of_mut!(WORKER_STACK.0) };
preempt::spawn(stack, worker, 7, 2).expect("spawn worker");
preempt::start();
```

- `preempt::spawn(stack, entry, arg, priority)` registers a task on a
  `&'static mut [u32]` stack of at least 80 words, with a fixed `u8` priority
  (larger runs first; equal priorities rotate round-robin; priority 0 still
  runs ahead of idle). The stack base must be 8-byte aligned; the stack top is
  rounded down to 8 bytes before the initial frame is written, so odd-word
  stacks such as 81 or 1023 words leave one alignment word unused at the top
  and still fit the canary and one full `PendSV` save.
- `preempt::start()` selects the highest-priority ready task and never returns.
- `preempt::yield_now()` and `preempt::sleep(ticks)` block the caller and pend
  `PendSV`, returning `Result<(), TaskContextError>`. `preempt::sleep(0)` acts
  as a yield; `ticks` is clamped to `MAX_SLEEP_TICKS`. Before the scheduler has
  selected a running task (including all calls before `start`/`try_start`),
  both return `Err(TaskContextError::NoRunningTask)` and neither pend `PendSV`
  nor change any pending action, so no context is saved onto an uninitialized
  task stack.
- SysTick calls the single hook `preempt::on_tick(now)`, which records the tick
  for sleep deadlines and `preempt::now()` and pends `PendSV` to reschedule.
- `preempt::Mutex` is a blocking mutex with priority inheritance. Only the
  owner can unlock; the highest-priority waiter receives ownership and runs
  next. Recursive locking, nested locking, non-owner unlock, and lock/unlock
  from an interrupt return `MutexError` values.
- `preempt::Queue<CAP>` is a fixed-capacity `u32` message queue. `send` blocks
  when full, `receive` blocks when empty, and `send_from_isr`/`try_send` is a
  non-blocking send safe from an interrupt (it returns `QueueError::Full` when
  full). Blocking operations from interrupt context return
  `QueueError::InterruptContext`.
- `preempt::spawn` fills each static task stack with `STACK_FILL_PATTERN`
  before writing the canary and initial frame. `preempt::task_count()` and
  `preempt::task_info(TaskId)` expose a safe read-only snapshot (ID, state,
  base/effective priority, and peak stack words/bytes scanned from the fill
  pattern) without changing scheduler state.
- When no task is ready, the runtime switches to its built-in idle task, which
  executes `WFI` on its own static stack.
- Every `PendSV` switch checks the outgoing stack's low-end canary and saved
  PSP against recorded bounds (including the idle stack); a failure reports
  `FaultCode::StackOverflow` with the task ID and halts. This detects overflow
  after the fact and does not prevent it.
- All runtime and scheduler access, including interrupt-context queue sends
  and `PendSV`, is serialized with PRIMASK.
- `preempt::try_start()` is the fallible form of `start()`: it initializes the
  idle stack, returns `StartError::NoReadyTask` if no task is ready (without
  entering any task), and is used by the C ABI so `nano_rx_start()` can report
  an error instead of panicking. It selects the first task and sets the
  started state under the runtime critical section with interrupts still
  masked, then enters the first task through `SVCall` with PRIMASK still set
  (restoring the caller's PRIMASK on failure), so a tick cannot slip into
  `PendSV` between selection and the first task context.

## C ABI (`capi` and `include/nano_rx.h`)

The [`capi`](capi/) crate exposes a versioned C ABI (`NANO_RX_ABI_VERSION = 1`,
library name `nano_rx_capi`) on top of `cortex_m_arch::preempt`. It is compiled
only for bare-metal ARM (`target_arch = "arm"`, `target_os = "none"`); host
workspace builds see an empty crate. The public contract, lifetime rules, and
interrupt-context rules are documented in [`include/nano_rx.h`](include/nano_rx.h).

- **Caller-owned storage:** `nano_rx_mutex_t` (8 bytes, 4-byte aligned) and
  `nano_rx_queue_t` (52 bytes, 4-byte aligned, capacity 8) are opaque C structs
  initialized by `nano_rx_mutex_init`/`nano_rx_queue_init`. They must remain
  valid for the program lifetime and must not be copied, moved, or
  reinitialized while in use. Task stacks must be writable, at least 80 words
  (320 bytes), 8-byte aligned, and owned by the scheduler forever after
  `nano_rx_task_create` succeeds; the stack top is rounded down to 8 bytes
  when the initial frame is built. There is no heap.
- **Functions:** `nano_rx_abi_version`, `nano_rx_task_create`, `nano_rx_start`,
  `nano_rx_sleep`, `nano_rx_yield`, `nano_rx_mutex_init`,
  `nano_rx_mutex_lock`, `nano_rx_mutex_unlock`, `nano_rx_queue_init`,
  `nano_rx_queue_send`, `nano_rx_queue_receive`, and
  `nano_rx_queue_send_from_isr`. Every fallible function returns
  `nano_rx_status_t` (`int32_t`): `NANO_RX_OK` (0) or a negative
  `NANO_RX_ERR_*` code (`NULL`, `MISALIGNED`, `INVALID_ARGUMENT`, `FULL`,
  `EMPTY`, `NOT_OWNER`, `RECURSIVE_LOCK`, `NESTED_LOCK`, `INTERRUPT_CONTEXT`,
  `INVALID_TASK`, `NO_READY_TASK`, `INVALID_STACK`, `INTERNAL`).
- **Validation:** every pointer argument is checked for NULL and required
  alignment before use; stack sizes are checked for the minimum, overflow,
  `INT32_MAX` byte bound, and address wrap; task entries must be non-NULL with
  the Thumb bit set. No Rust panic crosses into C.
- **Interrupt context:** only `nano_rx_abi_version()` and
  `nano_rx_queue_send_from_isr()` may be called from Handler mode. All other
  ABI functions return `NANO_RX_ERR_INTERRUPT_CONTEXT` from an interrupt or
  exception handler.
- **Layout checks:** `capi/build.rs` generates a C11 probe from
  `capi/src/layout.rs` and compiles it with `arm-none-eabi-gcc` (`_Static_assert`
  on header constants, type sizes/alignments, and status values). Rust const
  asserts in `capi/src/lib.rs` check that the C storage types match `Mutex` and
  `Queue<8>`. `firmware/build.rs` compiles `firmware/csrc/qemu_capi_demo.c`
  with the same Cortex-M4 hard-float ABI (`-mcpu=cortex-m4 -mthumb
  -mfloat-abi=hard -mfpu=fpv4-sp-d16`) and archives it; without
  `--whole-archive` the linker pulls the C object only into `qemu-capi`.

Minimal C task example:

```c
#include "nano_rx.h"

static uint32_t worker_stack[1024] __attribute__((aligned(NANO_RX_STACK_ALIGNMENT)));
static nano_rx_queue_t events;

static void worker(uint32_t arg) {
    (void)arg;
    for (;;) {
        uint32_t value;
        if (nano_rx_queue_receive(&events, &value) == NANO_RX_OK) {
            /* handle value */
        }
    }
}

void start_demo(void) {
    nano_rx_task_id_t id;
    nano_rx_queue_init(&events);
    nano_rx_task_create(worker, worker_stack, 1024u, 0u, 2u, &id);
    (void)nano_rx_start(); /* returns only on error */
}
```

`qemu-capi` writes its three scenario tasks (including a minimum-stack task)
and Timer0 hook in C and calls every ABI function. Rust only performs boot
self-tests, timer/NVIC setup, and the final PASS/FAIL report.

## Cooperative executor (compatibility path)

The cooperative executor (`kernel::Executor`, `kernel::Task`) remains working
and unchanged; `qemu-m3` exercises it. It is not the main scheduling API and
receives no new features. A cooperative task implements `kernel::Task`:

```rust
use kernel::{Task, TaskAction, TaskContext};

struct BlinkTask {
    ticks: u32,
}

impl Task for BlinkTask {
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction {
        // One bounded step only: never spin or block here.
        let _ = ctx.has_notification();
        TaskAction::Sleep { ticks: self.ticks }
    }
}
```

`poll` returns one of four actions:

- `Yield`: stay ready for the next round-robin turn.
- `Sleep { ticks }`: sleep for `ticks` (clamped to `MAX_SLEEP_TICKS =
  0x7FFF_FFFF`) from the time the action is applied. `ticks == 0` acts as a
  `Yield`. A pending notification does not veto the sleep and is preserved; a
  notification arriving while sleeping wakes the task early.
- `WaitNotification`: if a notification is already pending, consume it and stay
  ready; otherwise block until notified.
- `Complete`: finish permanently.

Cooperative tasks are polled round-robin by `Executor` and share the main
stack. There is still no heap, filesystem, networking, or bootloader.

## Firmware behavior

All eleven images run on the QEMU `mps2-an386` machine and share the boot path:

1. `cortex-m-rt` initializes `.data`/`.bss`, enables the FPU, and calls `main`.
2. `cortex_m_arch::boot::init()` sets VTOR, enables configurable fault
   handlers, sets `PendSV` to the lowest priority, and configures FPU automatic
   stacking (`FPCCR.ASPEN = 1`, `LSPEN = 0`).
3. UART0 is initialized, fault/panic hooks are installed, and the NANO-RX
   banner is printed.
4. SysTick starts as a 1 ms tick.
5. The 6 kernel self-tests and 6 MPS2 platform self-tests run. A failed or
   incomplete boot prints `System Status: FAULT` or `System Status: DEGRADED`
   and exits 1 without starting any scheduler.
6. `DIAGNOSTICS.reset_runtime_counters()` clears activity counters while
   keeping the self-test summary.

Then each image runs its own scenario:

- `qemu-m3`: a six-task cooperative scenario runs round-robin scheduling,
  sleep/wake, pending notifications across sleep, SysTick notifications, idle
  waits, and diagnostics; it prints `QEMU-M3 RESULT: PASS`/`FAIL` and exits 0/1.
- `qemu-preempt-yield`: spawns two tasks on static 4 KiB stacks; the tasks
  alternate by pending `PendSV`, and each switch preserves `r4`..`r11` and
  `s16`..`s31`; it prints `QEMU-PREEMPT-YIELD RESULT: PASS`/`FAIL`.
- `qemu-preempt-slice`: spawns two tasks that never yield; SysTick calls
  `preempt::on_tick` each tick, which pends `PendSV` for 1 ms slices, both
  tasks make progress, and register patterns survive the asynchronous
  switches; it prints `QEMU-PREEMPT-SLICE RESULT: PASS`/`FAIL`.
- `qemu-preempt-sleep`: spawns two tasks that call `preempt::sleep`; SysTick
  calls `preempt::on_tick` each tick, which records the real tick and pends
  `PendSV` to wake sleepers, and the
  runtime switches to its built-in idle task (`WFI` loop) when no task is ready;
  wake deltas, wake order, idle entry, and self-tests are checked, and it prints
  `QEMU-PREEMPT-SLEEP RESULT: PASS`/`FAIL`.
- `qemu-preempt-overflow`: spawns two tasks; task A overwrites the canary at the
  low end of its own stack and yields, and the outgoing-stack check in `PendSV`
  must report `FaultCode::StackOverflow` with task A's ID and halt before task B
  runs. Detection is after the fact: it reports a stack that has already been
  corrupted, it does not prevent overflow. The image overrides the overflow
  reporter to print `QEMU-PREEMPT-OVERFLOW RESULT: PASS` and exit 0 only when
  the report and diagnostics are correct; if task B runs, the image fails.
- `qemu-preempt-priority`: spawns four tasks at fixed priorities HIGH (2),
  MID_A (1), MID_B (1), and LOW (0); HIGH is spawned last but must run first.
  While HIGH sleeps, the equal-priority mids alternate round-robin before LOW
  runs; LOW busy-loops without yielding until HIGH's deadline, and HIGH must
  preempt LOW at the next tick. Idle must not run while LOW (priority 0) is
  ready and must run once all four tasks sleep. It prints
  `QEMU-PREEMPT-PRIORITY RESULT: PASS`/`FAIL` and exits 0/1.
- `qemu-preempt-mutex`: spawns LOW (0), MID (1), and HIGH (2) tasks; LOW locks
  a mutex, MID wakes and stays runnable, and HIGH wakes and blocks on the lock.
  Priority inheritance raises LOW's effective priority so LOW unlocks and hands
  the mutex to HIGH before MID runs; the image checks the event order, loop
  counters, recursive/nested/non-owner/interrupt-context errors, completion,
  and self-tests, then prints `QEMU-PREEMPT-MUTEX RESULT: PASS`/`FAIL`.
- `qemu-preempt-queue`: spawns LOW (0) and HIGH (2) tasks sharing a 2-message
  queue. HIGH blocks receiving; LOW sends and wakes HIGH, sleeps, fills the
  queue, triggers a Timer0 interrupt whose non-blocking send returns `Full`,
  then blocks sending; HIGH wakes and dequeues, LOW retries successfully, and a
  second Timer0 interrupt send wakes HIGH with the final message. Blocking queue
  calls from interrupt context must return `InterruptContext`. It prints
  `QEMU-PREEMPT-QUEUE RESULT: PASS`/`FAIL` and exits 0/1.
- `qemu-preempt-isr-sleep`: spawns LOW (0) and HIGH (2). HIGH blocks on an
  empty queue; LOW enters `interrupt::free`, records `sleep(50)`, and pends
  Timer0. The Timer0 handler sends with `send_from_isr`, waking HIGH, which
  receives the message and blocks again. Because the interrupt send only sets
  the `PendSV` pending bit and never overwrites LOW's recorded sleep action,
  LOW stays asleep and must resume at least 50 ticks later. It prints
  `QEMU-PREEMPT-ISR-SLEEP RESULT: PASS`/`FAIL` and exits 0/1.
- `qemu-capi`: boots with the shared self-tests, checks the Rust/C ABI version,
  then calls the C entry point `qemu_capi_demo_run`. The C code initializes two
  mutexes and an 8-entry queue, runs NULL/misaligned/invalid-stack/non-Thumb
  pointer checks, verifies `nano_rx_start` reports `NO_READY_TASK` on an empty
  task table, creates LOW (priority 1) and HIGH (priority 3) tasks on static
  C stacks, and starts them. HIGH sleeps, blocks on a mutex held by LOW
  (priority inheritance), yields, then receives 11 queue messages; LOW checks
  mutex recursive/nested/non-owner errors, fills the queue, triggers Timer0
  for interrupt-context rejections and the full-queue `send_from_isr` error,
  blocks sending the tenth value, then triggers Timer0 to wake HIGH with the
  final value. `qemu_capi_finish` requires all C checks, the 12 boot self-tests,
  and zero kernel errors before printing `QEMU-CAPI RESULT: PASS` and exiting 0.
- `qemu-shell`: enables the UART0 RX interrupt and starts a highest-priority
  shell task (priority 3) plus two sleeping demo tasks (priorities 2 and 1).
  The `UART0RX` handler drains `RXFULL` into a 64-entry preemptive queue with
  `send_from_isr`, counts full-queue drops and UART overruns, and clears the
  latched `INTSTATUS.RX` bit. The shell task blocks on that queue and edits
  lines with the fixed 64-byte `kernel::shell::LineEditor` (echo, backspace,
  CR/LF/CRLF, overlong-line error, unknown-command reply). Echo stops at 64
  bytes; further printable bytes are counted but not echoed, and backspace
  discards excess bytes before erasing visible characters. `help`, `uptime`,
  `tasks`, and `errors` print kernel uptime, task snapshots with peak stack
  use, and kernel/UART error counters. It prints `QEMU-SHELL READY` and a
  prompt and runs until QEMU is stopped; the harness feeds commands through
  serial stdin and checks each reply before terminating QEMU.

The ten exit-based images exit through semihosting with status 0 on pass and 1
on failure. `qemu-shell` is interactive and has no exit command.

## Documentation map

- [ARCHITECTURE.md](ARCHITECTURE.md): layers, scheduling, sleep/notification
  semantics, diagnostics, fault codes, self-tests, fault reporting, boot
  sequence, QEMU scenario, unsafe inventory.
- [DEVELOPMENT.md](DEVELOPMENT.md): build/test commands, host tests, QEMU
  harness, image verification, troubleshooting.
- [BENCHMARKS.md](BENCHMARKS.md): measured size, section breakdown, hash, and
  timing notes.
- [MEMORY.md](MEMORY.md): MPS2 AN386 memory map, linker configuration, measured
  RAM/Flash usage, vector table.
- [tests/README.md](tests/README.md): host tests, firmware self-tests, image
  verification, QEMU harness.
