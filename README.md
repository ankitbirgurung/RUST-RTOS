# NANO-RX

[Robot and black-box replay demo](https://ankitbirgurung.github.io/RUST-RTOS/docs/demo/)


> ![NANO-RX robot playground](docs/demo/screenshot.png)

NANO-RX is a small `#![no_std]` Rust RTOS for the Arm Cortex-M4F, with a
complete runnable product image for QEMU's `mps2-an386` machine. It is built
around a preemptive fixed-priority scheduler, has no heap, and keeps the
hardware-independent kernel free of `unsafe` code.

The v1.2.0 product image is **`nano-rx.elf`**. It boots to a short banner and
the `nano-rx> ` prompt, then stays running until you type `shutdown` or stop
QEMU. The same firmware package also builds twenty-two regression and demo
images that test the scheduler, mutex, queue, events and timeouts, software
timers and task exit, interrupt priorities and paths, async executor, stack
protection and exception-stacking overflow handling, local-array guard
coverage, watchdog reset, robot motor control, safe-state supervision,
deterministic robot simulation, the persistent robot black box, and the C ABI.

## Features

- **Preemptive scheduler:** static tasks with fixed priorities, equal-priority
  round-robin, `PendSV` context switching, tick-based sleep, and a built-in
  `WFI` idle context.
- **MPU stack guards:** every task stack and the idle stack is 512-byte
  aligned and reserves a 512-byte (128-word) no-access MPU guard region at the
  low end, followed by the canary at word 128. The guard holds a worst-case
  hardware exception frame (up to 108 bytes including alignment padding) and
  local frames up to 256 bytes plus compiler overhead. `PendSV` reprograms the
  active guard on each switch, and a downward overflow faults in `MemManage`
  before corrupting memory below the stack. Exception stacking that hits the
  guard sets `MSTKERR` and is reported as `MemManage` without reading the
  missing stacked frame; the switch-time canary/bounds check remains as an
  after-the-fact detector for deliberate canary damage or a very large local
  frame that skips over the guard. The minimum stack is 208 words (832 bytes:
  128 guard + 80 usable).
- **Synchronization:** blocking mutex with nested locking (up to four distinct
  mutexes per task) and transitive priority inheritance through the ownership
  chain, plus a fixed-capacity message queue with blocking task calls and
  interrupt-safe `send_from_isr`, latched event flag groups (`Event`), and
  bounded `lock_timeout` / `send_timeout` / `receive_timeout` / `wait_timeout`
  waits with waiter cleanup on timeout.
- **Watchdog reset:** a critical task can register with a tick timeout and must
  check in before the deadline. The tick hook polls registered entries and, on
  a missed check-in, records `FaultCode::WatchdogTimeout`, reports `[WATCHDOG]`,
  and resets the system through `SYSRESETREQ` by default. Task exit removes its
  own watchdog entry.
- **Robot motor demo:** `robot_motor` runs a fixed-rate closed-loop control
  task against a simulated motor/encoder plant. An urgent Timer1
  emergency-stop interrupt runs inside a kernel-aware critical section, latches
  the stop using only platform/atomic operations and no kernel calls, and the
  control task drives zero output and verifies the plant coasts to a stop.
- **Motor safe state:** a hardware-independent `SafeState` supervisor latches
  a reason at boot and on emergency stop, fault, panic, watchdog expiry, reset,
  or command timeout. While latched it forces motor outputs to zero; a
  transient operator latch must be cleared and explicitly armed again, and the
  Cortex-M fatal paths call an installed hook before reporting/resetting.
- **Simulated two-wheeled robot:** shared safe Rust in `kernel::robot` provides
  motor, encoder, and distance-sensor driver traits with deterministic
  simulated implementations, a two-wheel plant, and an integer controller used
  identically on target and host. The product image runs a robot task every 5
  ticks; a sensor fault or command timeout latches the safe state.
- **Robot black box:** `kernel::blackbox` is a fixed-capacity, checksummed ring
  buffer of inputs, commands, motor outputs, ticks, and safe-state reasons
  (CRC-32 header and record stream). Each record also stores the controller
  safety state immediately before the step (armed flag, latched reason, last
  command tick), so replay can be seeded from the oldest surviving record after
  the ring wraps. It lives in persistent `.uninit` RAM so it survives reset,
  restores valid evidence on the next boot, and freezes only on failures so
  later steps cannot overwrite the evidence; boot and normal reset keep the
  motors gated without freezing the recorder. The product image uses
  `BlackBox<64>` (3,380 bytes plus a 4-byte demo stage marker).
- **Shell dump, replay, what-if, and demo:** `blackbox`/`blackbox dump` print a
  stable `BLACKBOX v2` text dump; `blackbox clear` clears records and a latched
  failure so the robot runs and records again; `blackbox demo` drives with
  changing nonzero outputs, injects a sensor failure, freezes the box as
  `SensorFailure`, crashes, reboots, and dumps automatically. The host
  `nano-replay` tool verifies both header and record checksums, rejects altered
  dumps, accepts a dump embedded in a full terminal transcript, prints the
  timeline, replays recorded inputs through the shared controller from the
  oldest record's pre-step safety state, and requires every decision to match;
  `--gain` and other overrides run what-if mode and report the first differing
  decision (without predicting subsequent motion). `tools/blackbox_demo.ps1`
  runs the whole failure sequence in one command.
- **Software timers and task lifecycle:** static-safe one-shot and periodic
  software timers fire from the scheduler switch path, and a preemptive task
  can exit cleanly to release its task slot for safe reuse (exit is rejected
  while the task still owns a mutex).
- **Interrupt priority levels:** kernel-aware interrupts (SysTick, UART0,
  Timer0, priority `0x80`) are masked by the preemptive kernel's `BASEPRI`
  critical sections and may call non-blocking `*_from_isr` APIs; urgent
  interrupts (Timer1, priority `0x40`) are never masked by the kernel and must
  not call kernel functions. Kernel calls from urgent context return an error
  in both Rust and C.
- **No-heap async executor:** a fixed-capacity executor polls pinned Rust
  `async` futures only after they are woken, uses an interrupt-safe atomic
  `WakeSet`, and blocks its preemptive task until an interrupt wakes it (no busy
  polling). `qemu-async-exec` exercises Timer0 interrupt wake-ups.
- **CPU accounting:** per-task and idle CPU ticks are attributed at context
  switches and shown as ticks and percentages by the shell `tasks` command.
- **Product shell:** interrupt-driven UART0 receive, no-heap 64-byte line
  editor, diagnostics, producer/consumer demo, event-group commands, software
  timer commands, watchdog status/register/kick/unregister commands, `reboot`,
  and `shutdown`.
- **C ABI:** a versioned (ABI v5) C interface in
  [`include/nano_rx.h`](include/nano_rx.h) implemented by the [`capi`](capi/)
  crate and exercised by `qemu-capi`. Thirty functions cover task
  create/start/exit, sleep/yield, mutex/queue operations with bounded timeouts,
  event groups, one-shot/periodic software timers, and critical-task watchdog
  registration; kernel calls from urgent context return
  `NANO_RX_ERR_URGENT_CONTEXT`. ABI v5 requires 512-byte stack alignment and at
  least 208 words per task stack.
- **Compatibility path:** the original cooperative executor remains available
  and is exercised by `qemu-m3`.
- **Self-tests and diagnostics:** required kernel/platform self-tests run at
  boot; structured error/fault codes, MPU stack guards, and stack canaries are built in.

## Requirements

- Rust stable via `rustup`, with the `thumbv7em-none-eabihf` target and the
  `clippy`, `rustfmt`, and `llvm-tools-preview` components.
- PowerShell for the helper scripts.
- The Arm GNU Toolchain (`arm-none-eabi-gcc` and `arm-none-eabi-ar`; verified
  with 16.2.Rel1) for target builds. The helper scripts find it on `PATH`, from
  `ARM_NONE_EABI_GCC`/`ARM_NONE_EABI_AR`, or under `Program Files\Arm`.
- QEMU (`qemu-system-arm`) with the `mps2-an386` machine model to run images.
  QEMU is not needed for host tests or image builds.

## Build and run

Run these commands from the repository root:

```powershell
# Host checks.
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --release --locked -- -D warnings

# Build and structurally verify all firmware images into target\firmware\.
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build.ps1

# Run the product image interactively in QEMU.
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\run_shell.ps1
```

`tools\run_shell.ps1` builds first unless you pass `-SkipBuild`, then launches
`target\firmware\nano-rx.elf` with the serial console attached. To run the
product image manually:

```powershell
qemu-system-arm -machine mps2-an386 -cpu cortex-m4 -display none `
  -serial mon:stdio -monitor none `
  -semihosting-config enable=on,target=native `
  -kernel .\target\firmware\nano-rx.elf
```

The image ends at the `nano-rx> ` prompt. Use `shutdown` to exit QEMU with
status 0, or `reboot` to reset and return to a fresh prompt.

### Release package

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\package.ps1
```

This builds the product ELF with `--remap-path-prefix`, strips debug
information, verifies the ELF contains no local `C:\Users` or repository path,
and writes `target\dist\nano-rx-v1.2.0.zip` containing:

- `nano-rx.elf`
- `LICENSE-MIT`
- `LICENSE-APACHE`
- `RUNNING.md` (run instructions and shell command reference)

### Other firmware images

`tools\build.ps1` also builds these exit-based regression images:

| Image | Purpose |
| --- | --- |
| `qemu-preempt-yield.elf` | Yield-driven `PendSV` switching and register preservation |
| `qemu-preempt-slice.elf` | 1 ms SysTick time slicing |
| `qemu-preempt-sleep.elf` | Sleep deadlines, wake order, and idle `WFI` |
| `qemu-preempt-overflow.elf` | Stack-canary overflow detection (after-the-fact) |
| `qemu-mpu-guard.elf` | MPU stack-guard switching and `MemManage` fault before corruption |
| `qemu-mpu-recursion.elf` | Real recursive stack growth, `MSTKERR` exception-stacking fault, and unchanged memory below the guard |
| `qemu-mpu-local-arrays.elf` | Local arrays 8-256 bytes each hit the 512-byte guard across resets, with an unchanged 512-byte sentinel below |
| `qemu-watchdog.elf` | Critical-task watchdog timeout, report, and system reset |
| `robot_motor.elf` | Simulated encoder, fixed-rate control loop, and urgent latched emergency stop |
| `qemu-safe-state.elf` | Safe state at boot and after emergency stop, command timeout, CPU fault, panic, watchdog expiry, and reset |
| `qemu-robot.elf` | Deterministic 30-step two-wheel robot simulation, shared controller checksum, and sensor-fault safe state |
| `qemu-blackbox.elf` | Persistent `.uninit` black box survives reset; pre-step safety state, exact replay, what-if first difference, and dump formatting |
| `qemu-preempt-priority.elf` | Fixed-priority selection and preemption |
| `qemu-preempt-mutex.elf` | Blocking mutex, nested locks, and transitive priority inheritance |
| `qemu-preempt-queue.elf` | Blocking queue and interrupt-safe send |
| `qemu-preempt-isr-sleep.elf` | ISR queue send preserves a recorded sleep |
| `qemu-capi.elf` | C tasks using every `nano_rx_*` ABI function |
| `qemu-irq-priority.elf` | Urgent vs kernel-aware interrupt priority behavior |
| `qemu-async-exec.elf` | No-heap async executor with Timer0 interrupt wake-ups |
| `qemu-events-timeouts.elf` | Event signals, `Any`/`All` waits, and bounded event/queue/mutex timeouts |
| `qemu-timers-exit.elf` | One-shot/periodic software timers and safe task-slot reuse after task exit |
| `qemu-m3.elf` | Cooperative executor compatibility scenario |

The automated QEMU harness runs those images and drives `nano-rx.elf` through
its shell checks:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\test_qemu.ps1
```

See [tests/README.md](tests/README.md) and [DEVELOPMENT.md](DEVELOPMENT.md) for
the detailed test matrix, image verification rules, and QEMU harness behavior.
Final static flash/RAM/stack measurements for all 23 images are in
[MEMORY.md](MEMORY.md) and [BENCHMARKS.md](BENCHMARKS.md); they are host-side
ELF measurements, and QEMU execution is **NOT RUN** in this environment.

## Shell commands

The product shell accepts one line at a time (CR, LF, or CRLF), supports
backspace/delete, and limits a command line to 64 bytes.

| Command | What it does |
| --- | --- |
| `help` | Show the command list. |
| `version` | Show product, kernel, release, author, architecture, platform, and build information. |
| `uptime` | Show kernel uptime in ticks and milliseconds. |
| `tasks` | Show every task's ID, state, priority, CPU ticks/percentage, and peak stack use, plus idle CPU usage. |
| `errors` | Show kernel error/fault state and UART receive loss counters. |
| `demo start` | Start the producer/consumer demo using a queue and a mutex. |
| `demo stop` | Stop the demo. |
| `demo status` | Show running state, queue length, produced/consumed counts, and checksum. |
| `events` / `event status` | Show the shell event group's latched bits and waiter count. |
| `event set <mask>` / `event clear <mask>` | Set or clear event bits (decimal or `0x` hex). |
| `event wait <mask> <ticks>` | Wait up to `ticks` for any of `mask` (Any mode) and report satisfied bits or timeout. |
| `timers` | List bound software timer slots and the shell timer callback count. |
| `timer start <ticks> [periodic]` / `timer stop` | Start a one-shot or periodic shell timer, or stop it. |
| `watchdog` | List critical-task watchdog entries. |
| `watchdog register <ticks>` / `kick` / `unregister` | Register the shell task, check in, or remove its watchdog entry. |
| `blackbox` / `blackbox dump` | Dump the persistent, checksummed robot black box (header, control settings, and recorded steps). |
| `blackbox clear` | Clear the persistent black box, including a latched failure, so the robot runs and records again. |
| `blackbox demo` | Drive the robot with changing outputs, inject a distance-sensor failure, freeze the box as `SensorFailure`, crash, reboot, and dump the black box automatically. |
| `usb insert` / `usb eject` / `usb status` | Insert, eject, or show the simulated FAT stick (requires `shell` and `usb-storage`; not in the default build). |
| `ls [path]` | List a directory on the simulated stick (root when omitted; FAT short names). |
| `cat <path>` | Print a file from the simulated stick. |
| `write <path> <text>` | Create or replace a file with inline text (up to 64 bytes). |
| `cp <source> <destination>` | Copy one file on the simulated stick. |
| `rm <path>` | Remove a file or empty directory on the simulated stick. |
| `mkdir <path>` | Create a directory on the simulated stick. |
| `reboot` | Request a Cortex-M system reset; the image boots back to a working prompt. |
| `shutdown` | Exit QEMU with semihosting status 0. |

The demo tasks never print to the console, so starting the demo cannot flood
the prompt. `tasks` reports CPU usage from context-switch tick accounting at
1 ms tick resolution.

The `usb` and file commands are compiled only when both `shell` and
`usb-storage` are enabled. All FAT work runs in a dedicated lowest-priority
storage task with its filesystem state on that task's stack, never in the
shell, robot, or interrupt handlers; the robot task keeps its shared safe-stop
path in every build with the robot feature. The USB storage task peak stack use
is 7.6 KB in QEMU measurement (16 KiB reserved). On QEMU the
stick is a single fixed host file, `nano-rx-usb.img`, accessed through
semihosting; real USB hardware is not implemented. Create the image with
`cargo run --locked -p usb-image -- .\nano-rx-usb.img 1024` and run QEMU with
`-semihosting-config enable=on,target=native` from the directory containing
it. QEMU execution of these commands is **NOT RUN** in this environment.

### Black box replay and what-if mode

Save a shell `blackbox` dump to a file, then run the host replay tool:

```powershell
cargo run --locked -p nano-replay -- .\target\blackbox-dump.txt
```

The tool verifies the dump's header and record CRC-32 checksums, rejects
altered dumps, and accepts either a standalone dump or a full terminal
transcript containing one. It prints the recorded timeline, seeds replay from
the pre-step controller safety state stored in the oldest record (so wrapped
rings replay exactly), replays the same inputs through the shared deterministic
controller, and requires every replayed command, motor output, and safe state
to match the recording.

What-if mode changes control settings for the same recorded inputs:

```powershell
cargo run --locked -p nano-replay -- .\target\blackbox-dump.txt --gain 3 --timeout 10
```

It prints the first decision that differs from the recording. Supported
overrides are `--gain`, `--damping`, `--balance`, `--target-mm`,
`--max-command`, and `--timeout`. **What-if replay cannot predict how the robot
would then have moved:** it deliberately replays the recorded sensor inputs
only. A changed output would change the robot's later motion, so decisions
after the first difference are not a trajectory prediction; only the first
differing decision is a deterministic comparison of the control logic.

### One-command black-box demo

The host script runs the whole incident sequence in one command: it boots
`nano-rx.elf` under QEMU, types `blackbox demo`, waits for the robot to drive
with changing nonzero outputs and then fail, crash, reset, and dump
automatically with `freeze_reason=SensorFailure`, saves the dump to
`target\blackbox-demo.txt`, and replays it with `nano-replay`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\blackbox_demo.ps1
```

The demo prints `BLACKBOX DEMO: PASS` only after the dump shows changing
nonzero driving outputs and a final zero-output fault, and the replay reports
every record matched. `tools\test_qemu.ps1` runs the same demo and also drives
a long run that wraps the 64-record ring; it passes both real captured dumps to
`nano-replay` and requires every record to match.

## Repository layout

```text
kernel/                 Hardware-independent, zero-unsafe kernel
arch/cortex-m/          Cortex-M boot, PendSV/SVCall context switch, preempt runtime
platforms/mps2-an386/   UART0, SysTick, Timer0/Timer1, semihosting, platform self-tests
firmware/               Firmware package; product bin nano-rx and regression bins
capi/                   C ABI crate (nano_rx_capi)
include/nano_rx.h       Public C ABI header
tests/                  Host integration tests, image verifier, test documentation
tools/                  Build, run, QEMU harness, and release packaging scripts
```

## Limitations

- **Tested only in QEMU.** NANO-RX is built and checked for QEMU's
  `mps2-an386` Cortex-M4F model. It has not been validated on physical
  hardware.
- **No real-time guarantees.** Scheduling is tick-based and best-effort.
  CPU percentages are derived from context-switch tick accounting, not a
  high-resolution profiler, and QEMU virtual time is not a wall-clock
  measurement. No interrupt-latency figure is claimed from QEMU.
- **Urgent interrupt rules.** Urgent handlers (priority `0x40` on MPS2) are
  never masked by kernel critical sections, so they must not call kernel
  functions, touch kernel state, or print to the console. Kernel-aware
  handlers (priority `0x80`) may call only the non-blocking `*_from_isr` APIs.
- **MPU scope.** The MPU guard protects only the 512-byte region immediately
  below each task stack (and the idle stack). It does not isolate tasks from
  each other or protect other memory; urgent handlers still must not touch
  kernel state. Local arrays up to 256 bytes are covered, but a very large
  local frame can still skip over the guard in one stack-pointer adjustment
  and write below it without touching guard addresses; the switch-time
  canary/bounds check remains the after-the-fact fallback for that case.
- **Watchdog scope.** The critical-task watchdog is a software watchdog polled
  from the 1 ms SysTick tick hook; it is not an independent hardware watchdog.
  It resets the core through `SYSRESETREQ` after reporting the missed check-in.
- **Motor and robot scope.** `robot_motor` and the product robot task use
  simulated motor, encoder, and distance-sensor models, not hardware drivers or
  a real-time performance claim. The urgent emergency-stop handler only
  stops/clears Timer1 and writes static atomics.
- **Black-box scope.** The recorder keeps a fixed ring (64 steps in `nano-rx`)
  in persistent RAM; it does not persist across power loss or survive corrupt
  RAM. Boot and normal reset do not freeze it; after a failure it rejects new
  records until `blackbox clear` or a fresh run. What-if replay uses only the
  recorded sensor inputs and cannot predict how the robot would then have
  moved. QEMU execution is **NOT RUN** here, so no runtime CPU or stack
  high-water figures are claimed for the recorder.
- **Small fixed-footprint system.** There is no heap, filesystem, networking,
  or dynamic module loading. The shell has a fixed 64-byte line buffer and a
  64-byte UART receive queue.
- **Compatibility scope.** The C ABI covers task creation/start/exit,
  sleep/yield, mutexes, queues, events, software timers, and watchdog
  registration; it is not a POSIX or CMSIS-RTOS API.
- **QEMU semihosting dependency.** `shutdown` and the exit-based regression
  images require QEMU's `-semihosting-config enable=on,target=native`.

## License

NANO-RX is licensed under either the [MIT License](LICENSE-MIT) or the
[Apache License 2.0](LICENSE-APACHE), at your option.

Copyright 2026 Ankit Bir Gurung.

## Documentation

- [ARCHITECTURE.md](ARCHITECTURE.md): layers, scheduling, preemption, mutex and
  queue semantics, shell runtime, diagnostics, and boot sequence.
- [DEVELOPMENT.md](DEVELOPMENT.md): build/test commands, target layout, image
  verification, QEMU harness, packaging, and troubleshooting.
- [docs/FEATURES.md](docs/FEATURES.md): v1.2 Cargo feature matrix, feature
  build commands, and ELF size/symbol verification.
- [tests/README.md](tests/README.md): host tests, firmware self-tests, scenario
  checks, and QEMU regression details.
- [MEMORY.md](MEMORY.md): MPS2 AN386 memory map, linker configuration, and
  measured RAM/Flash use.
- [BENCHMARKS.md](BENCHMARKS.md): measured image sizes, hashes, and timing
  notes.
- [docs/learning.md](docs/learning.md): plain-language notes, key code lines,
  and one exercise for each stage, v1.0.0 feature, and v1.2.0 black-box/robot
  feature.
