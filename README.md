# NANO-RX

NANO-RX is a minimal `#![no_std]` Rust RTOS. This repository contains **one
firmware target**: the QEMU MPS2 AN386 image in [`firmware/`](firmware/).

> **The firmware to run is:**
>
> ```text
> target\firmware\qemu-m3.elf
> ```
>
> Build it with `tools/build.ps1` and run it with `qemu-system-arm`. The
> `qemu-m3.bin` file next to it is only for size and structural verification;
> QEMU loads the `.elf` file directly.

To keep the project small and easy to track, the earlier STM32F446RE examples
(`boot`, `blink`, `multitask`), the STM32 hardware crate, and the auxiliary
`qemu-fault`/`qemu-bad` test images have been removed. The only runnable
firmware is `qemu-m3`.

**About "386":** `mps2-an386` is an **Arm Cortex-M4** board model in QEMU, not
an Intel 386 and not x86. QEMU emulates that board, so the firmware is built for
the Arm `thumbv7em-none-eabihf` target.

## Verification status

| Check | Status |
| --- | --- |
| `cargo fmt --all -- --check` | Passes |
| `cargo test --workspace --locked` | Passes: 75 host tests (39 kernel unit + 36 integration) |
| `cargo clippy --workspace --release --locked -- -D warnings` | Passes |
| Target clippy for the firmware | Passes |
| `tools/build.ps1` | Passes: builds and verifies `qemu-m3` and `qemu-preempt-yield` |
| `tests/verify_image.ps1` | Passes for all built `target\firmware\*.{elf,bin}` |
| Execution in QEMU | **NOT RUN** here; `qemu-system-arm` is not installed |
| Physical hardware | **Not applicable** — no hardware target is kept in this repository |

The host tests execute on the x86_64 host. Target compilation only builds and
structurally verifies the image. Neither replaces actually running the ELF in
QEMU.

## Quick start

Prerequisites: `rustup` with a stable toolchain, the
`thumbv7em-none-eabihf` target, the `clippy`, `rustfmt`, and
`llvm-tools-preview` components, and PowerShell for the helper scripts. For
running the image, install `qemu-system-arm` and make sure it is on `PATH`.

```powershell
# Host tests and checks.
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --release --locked -- -D warnings

# Build and verify the QEMU firmware.
# Output: target\firmware\qemu-m3.elf (run this) and qemu-m3.bin (inspection).
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build.ps1
```

### Run in QEMU manually

```powershell
qemu-system-arm -machine mps2-an386 -cpu cortex-m4 -display none -serial stdio -monitor none -semihosting-config enable=on,target=native -icount shift=0,sleep=off -kernel target\firmware\qemu-m3.elf
```

Or use the harness, which runs the same command and checks the output and exit
code:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\test_qemu.ps1
```

Expected output includes:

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
QEMU-M3 RESULT: PASS
```

The image exits 0 only if every self-test and scenario check passes. This
output has **not** been observed in this environment because QEMU is not
installed.

## Repository layout

```text
.
|-- Cargo.toml                 Workspace manifest
|-- Cargo.lock                 Pinned dependency versions
|-- rust-toolchain.toml        Toolchain, target, components
|-- .cargo/config.toml         Thumb target link flag; no default target
|-- kernel/                    Hardware-independent, zero-unsafe, no_std kernel
|   `-- src/
|       |-- lib.rs             Kernel root (#![forbid(unsafe_code)])
|       |-- task.rs            Task trait, actions, context, TaskId, TaskState
|       |-- scheduler.rs       Pure Schedule state + cooperative task storage
|       |-- preempt.rs         Safe preemptive scheduler state (Schedule + SPs)
|       |-- context.rs         Safe Cortex-M initial stack frame builder
|       |-- executor.rs        Cooperative executor, idle loop, step/run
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
|           |-- preempt.rs     Preemptive runtime, spawn/start/yield
|           `-- fault.rs       [FAULT]/[PANIC] capture, reporters, trampolines
|-- platforms/
|   `-- mps2-an386/            QEMU MPS2 AN386 platform crate (mps2_an386)
|       |-- memory.x           MPS2 AN386 linker regions
|       |-- device.x           Weak IRQ handler aliases (32 external IRQs)
|       `-- src/               UART0, SysTick, Timer0, semihosting, self-tests
|-- firmware/                  THE firmware package (bin: qemu-m3)
|   |-- Cargo.toml
|   |-- build.rs               Copies MPS2 memory.x/device.x
|   `-- src/
|       |-- lib.rs
|       |-- boot.rs            Shared boot preparation and self-tests
|       |-- bin/qemu-m3.rs     Cooperative QEMU firmware entry point and scenario
|       `-- bin/qemu-preempt-yield.rs  Preemptive yield/register test image
|-- tests/
|   |-- README.md
|   |-- verify_image.ps1       Host-only ELF/BIN structural checks
|   `-- runtime/               Host integration tests for the kernel
|-- tools/
|   |-- build.ps1              Builds and verifies qemu-m3
|   |-- test_qemu.ps1          Runs qemu-m3 under QEMU and checks output
|   `-- common.ps1             Tool lookup helpers
|-- README.md
|-- ARCHITECTURE.md
|-- DEVELOPMENT.md
|-- BENCHMARKS.md
`-- MEMORY.md
```

## Firmware behavior

`qemu-m3` runs on the QEMU `mps2-an386` machine:

1. `cortex-m-rt` initializes `.data`/`.bss`, enables the FPU, and calls `main`.
2. `cortex_m_arch::boot::init()` sets VTOR and enables configurable fault
   handlers.
3. UART0 is initialized, fault/panic hooks are installed, and the NANO-RX
   banner is printed.
4. SysTick starts as a 1 ms tick.
5. The 6 kernel self-tests and 6 MPS2 platform self-tests run. A failed or
   incomplete boot prints `System Status: FAULT` or `System Status: DEGRADED`
   and exits 1 without starting the scheduler.
6. `DIAGNOSTICS.reset_runtime_counters()` clears activity counters while
   keeping the self-test summary.
7. A six-task cooperative scenario runs round-robin scheduling, sleep/wake,
   pending notifications across sleep, SysTick notifications, idle waits, and
   diagnostics.
8. The image prints final diagnostics and `QEMU-M3 RESULT: PASS`/`FAIL`, then
   exits 0/1 through semihosting.

## How tasks work in one page

A task implements `kernel::Task`:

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

Tasks are cooperative and share one main stack. There is no preemption,
per-task stack, context switch, heap, filesystem, networking, or bootloader.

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
