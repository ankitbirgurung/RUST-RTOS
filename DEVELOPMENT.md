# Developing NANO-RX (v1.1.0)

## Current verification status

As of 2026-12-28:

- Host workspace build, host tests (180: 131 kernel unit + 7 `nano-replay` unit
  + 42 integration), formatting, host clippy, and target clippy pass.
- Interrupt priority levels are implemented and documented: faults and
  `SVCall` use `0x00`, urgent interrupts use `0x40`, kernel-aware interrupts
  (`SysTick`, `UART0RX`, `UART0TX`, `Timer0`) use `0x80`, and `PendSV` uses
  `0xFF`. Preemptive runtime critical sections use `BASEPRI = 0x80` instead of
  `PRIMASK`, so urgent interrupts are never masked while kernel-aware
  interrupts and `PendSV` are masked. Restoring `BASEPRI` when a
  `KernelCriticalSection` drops is followed by `ISB` so the restored mask takes
  effect before the caller continues. Every interrupt in use has an explicit
  priority set at boot (`arch/cortex-m/src/boot.rs` for core exceptions and
  `platforms/mps2-an386/src/lib.rs` for MPS2 external interrupts). The
  cooperative compatibility executor keeps its original `PRIMASK` critical
  section and `WFI` path unchanged, and the platform self-tests still test that
  `PRIMASK` path.
- Kernel calls from urgent context return `UrgentContext` errors in Rust
  (`TaskContextError`, `SpawnError`, `StartError`, `MutexError`,
  `QueueError`); infallible read-only accessors return neutral values without
  borrowing the runtime. The C ABI is version 5 and returns
  `NANO_RX_ERR_URGENT_CONTEXT` (`-14`) from every kernel call except
  `nano_rx_abi_version()` in urgent context.
- MPU stack guards are implemented: each task stack and the idle stack is
  512-byte aligned and reserves a 512-byte (128-word) no-access MPU region at
  its low end, with the canary at word 128. The 512-byte guard holds a
  worst-case hardware exception frame (up to 108 bytes including alignment
  padding) and local frames up to 256 bytes plus compiler overhead. `PendSV`
  reprograms MPU region 0 for the incoming task (or idle), and the MPU is
  enabled with the first task's guard at `try_start` (`PRIVDEFENA` keeps the
  privileged default map for all other memory). `qemu-mpu-guard` verifies guard
  switching and a `MemManage` fault (`DACCVIOL`/`MMARVALID`, `MMFAR` at the
  guard base) before a guard write can modify memory. `qemu-mpu-recursion`
  recurses with a small frame to the bottom of the usable stack, parks PSP 16
  bytes above the guard, and lets SysTick exception stacking fail with
  `CFSR.MSTKERR`; the custom fault trampolines pass a raw frame pointer, the
  shared capture path checks `MSTKERR` before reading any stacked frame,
  reports `MemManage`/`ErrorCode::FaultMemManage` with zeroed frame fields, and
  the reporter verifies that a 128-word (512-byte) sentinel region below the
  guard is unchanged. `qemu-mpu-local-arrays` recurses with local byte arrays
  of 8, 16, 32, 64, 128, 192, and 256 bytes across resets, verifies each hits
  the 512-byte guard (`DACCVIOL`/`MMARVALID`, `MMFAR` inside the guard), and
  checks that its 128-word sentinel below the guard is unchanged. A very large
  local frame can still skip over the 512-byte guard in one stack-pointer
  adjustment; the switch-time canary/bounds check remains the after-the-fact
  fallback. `qemu-preempt-overflow` preserves the after-the-fact canary
  detector by damaging the canary at word 128 without touching the guard. ABI
  version 5 raised the C constants to `NANO_RX_MIN_STACK_WORDS = 208`
  (128-word guard + 80 usable words) and `NANO_RX_STACK_ALIGNMENT = 512`.
- Critical-task watchdog support is implemented: `kernel::watchdog::Watchdog<N>`
  stores fixed-capacity entries with wraparound-safe deadlines; the preemptive
  runtime registers/kicks/unregisters entries under its critical section,
  rejects interrupt/urgent context as appropriate, clears entries on task exit
  and slot reuse, and polls from `preempt::on_tick`. A missed check-in records
  `FaultCode::WatchdogTimeout` / `ErrorCode::WatchdogTimeout`, reports
  `[WATCHDOG]`, and resets the core through `SYSRESETREQ` after the reporter
  returns. `qemu-watchdog` validates the timeout and observes the reset on a
  second boot using a `.uninit` marker.
- Robot motor demo support is implemented: `kernel::motor` provides a
  deterministic simulated encoder/motor plant, a saturating proportional
  controller with a latched emergency stop, and a wraparound-safe fixed-rate
  loop helper. `robot_motor` runs a fixed-rate control task and pends urgent
  Timer1 from inside a kernel-aware critical section; the urgent handler calls
  no kernel code and only stops/clears Timer1, records `BASEPRI`, and sets
  static atomics. The task latches zero output and verifies the plant coasts to
  rest.
- Motor safe-state supervision is implemented in `kernel::safety`: `SafeState`
  latches `Boot`, `EmergencyStop`, `Fault`, `Panic`, `WatchdogExpiry`,
  `Reset`, or `CommandTimeout`, gates every motor command to zero, only arms
  from `Boot`, and only clears operator-recoverable `EmergencyStop`/`CommandTimeout`
  latches. Cortex-M fault, panic, watchdog, and reset paths call an installed
  safe-state hook before reporting/resetting. `qemu-safe-state` exercises all
  reasons across four boots (boot/estop/timeout, UsageFault, panic, watchdog
  expiry, and reset) using `.uninit` stage/reason words.
- The simulated two-wheeled robot is implemented in `kernel::robot` with
  motor, encoder, and distance-sensor driver traits, deterministic simulated
  implementations, a two-wheel plant, and an integer `RobotController` shared
  by target and host. `qemu-robot` verifies a 30-step closed-loop checksum
  (`0x3A67_8A06`, distance 505 mm, position 295), non-zero outputs, and a
  sensor fault latching `Fault` with zero outputs.
- The persistent black box is implemented in `kernel::blackbox`: a fixed
  `BlackBox<N>` ring with a CRC-32-protected header (52 bytes) and record
  stream (52 bytes per record), `.uninit` reset preservation through `init`,
  and failure-only freezing that preserves evidence and rejects further pushes.
  Each record stores the controller safety state immediately before the step
  (armed flag, latched reason, last command tick) so replay is seeded from the
  oldest surviving record after the ring wraps. Boot and normal reset keep the
  motors gated without freezing the recorder. The product image uses
  `BlackBox<64>` (3,380 bytes) plus a 4-byte demo stage marker in `.uninit`
  (3,384 bytes total), records a simulated robot task every 5 ticks, and
  freezes on failure through the safe-state hook. `kernel::replay` and the
  `nano-replay` host tool provide timeline, exact replay from the recorded
  pre-step state, and what-if first-difference output; `qemu-blackbox` records
  eight steps plus a sensor-fault step into a capacity-16 box (888 bytes
  `.uninit`), verifies reset preservation, recorded pre-step state, exact
  replay, a changed gain first difference at index 0, and dump formatting.
- Product shell black-box support is implemented: `blackbox`/`blackbox dump`
  print the stable `BLACKBOX v2` text dump, `blackbox clear` clears records and
  a latched failure so the robot runs and records again, and `blackbox demo`
  drives with changing outputs, injects a sensor failure, freezes the recorder
  as `SensorFailure`, crashes/resets, and dumps automatically after reboot.
  `nano-replay` verifies header and record CRC-32 checksums, rejects altered
  dumps, accepts a full terminal transcript, and requires every decision to
  match. `tools/blackbox_demo.ps1` runs that sequence, validates the changing
  nonzero outputs and final zero-output fault, and replays the captured dump
  with `nano-replay`.
- C ABI version 5 and product shell commands are implemented: the C ABI exposes
  30 functions covering task create/start/exit, sleep/yield, mutex/queue
  operations with bounded timeouts, event groups, one-shot/periodic software
  timers, and critical-task watchdog registration, with statuses `-15..-19`
  (`TIMEOUT`, `ALREADY_REGISTERED`, `NOT_FOUND`, `INVALID_TIMER`,
  `HOLDS_MUTEX`). `qemu-capi` runs five C tasks (including an ephemeral task
  that exits and a mutex holder for bounded-lock checks) and exercises every
  function from the C demo and both interrupt hooks. The `nano-rx` shell adds
  `events`/`event set|clear|wait|status`, `timers`/`timer
  start <ticks> [periodic]|stop`, `watchdog`/`watchdog
  register|kick|unregister`, and `blackbox`/`blackbox dump`/`blackbox clear`/
  `blackbox demo`; `kernel::shell` parser tests cover them (131 kernel unit
  tests total, 180 host tests including 7 replay unit tests and 42 integration
  tests).
- Final flash/RAM/stack measurements are recorded for all 23 images in
  `MEMORY.md` and `BENCHMARKS.md` (static host-side ELF measurements; QEMU
  execution remains **NOT RUN** here). The docs distinguish configured static
  stack reservations (task stacks plus the 384-word/1,536-byte idle stack,
  including the 128-word/512-byte MPU guard in each) from runtime stack
  high-water marks, which have not been observed because QEMU is not installed.
  No real-time latency, context-switch, timer-jitter, CPU-share, or
  stack-margin claim is made from static numbers. Black-box CPU cost is
  reported only as bounded CRC work (`HEADER_CRC_BYTES = 46`,
  `RECORD_CRC_BYTES = 52`, append push 98 bytes, worst-case full-ring push
  46 + 64 * 52 = 3,374 bytes for `BlackBox<64>`).
- CPU-accounting tick reset remains covered: the MPS2 `timer::init` resets the
  platform tick counter and the preemptive kernel tick baseline together on
  every timer restart; `kernel::preempt::elapsed_ticks` rejects backwards
  deltas (host-tested with a stale baseline of 7 and a next tick of 1).
- All twenty-three firmware images (`qemu-m3`, `qemu-preempt-yield`,
  `qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`,
  `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`,
  `qemu-preempt-isr-sleep`, `nano-rx`, `robot_motor`, `qemu-capi`,
  `qemu-irq-priority`, `qemu-async-exec`, `qemu-events-timeouts`,
  `qemu-timers-exit`, `qemu-mpu-guard`, `qemu-mpu-recursion`,
  `qemu-mpu-local-arrays`, `qemu-watchdog`, `qemu-safe-state`, `qemu-robot`,
  and `qemu-blackbox`) compile for `thumbv7em-none-eabihf` and pass host-side
  structural image verification. The product image is
  `target\firmware\nano-rx.elf`; it is built from the `nano-rx` binary in
  `firmware/` (source `firmware/src/bin/nano-rx.rs`).
- `tools/package.ps1` builds the product ELF with `--remap-path-prefix`,
  strips debug sections, fails if the ELF still contains `C:\Users` or the
  repository path, and writes `target\dist\nano-rx-v1.1.0.zip` with
  `nano-rx.elf`, `LICENSE-MIT`, `LICENSE-APACHE`, and `RUNNING.md`. See
  [BENCHMARKS.md](BENCHMARKS.md) for the final stripped ELF size and SHA-256.
- The C ABI build-time layout check passes: `capi/build.rs` compiles a C11
  `_Static_assert` probe against `include/nano_rx.h` with Arm GNU GCC
  16.2.1, and Rust const asserts compare the opaque C storage to `Mutex`,
  `Queue<8>`, `Event`, and `Timer` and the watchdog snapshot layout to
  `layout.rs`. `firmware/build.rs` compiles `firmware/csrc/qemu_capi_demo.c`
  with the same Cortex-M4 hard-float ABI and archives it.
- The `PendSV`, `SVCall`, and start-first-task machine code in the built
  images was inspected with `llvm-objdump`: `SVCall` clears `BASEPRI`,
  `PendSV` has the expected save/restore sequence, and the start transition
  sets/keeps `BASEPRI >= 0x80`, clears `PRIMASK` with `cpsie i`, and executes
  `svc 0` without ever setting `PRIMASK` to mask urgent interrupts. Vector
  table entries, outgoing-stack canary/PSP checks, and the priority selection
  path are present; `qemu-irq-priority.elf`, `qemu-capi.elf`, and
  `qemu-async-exec.elf` contain strong `TIMER0`/`TIMER1` handlers as needed.
  `llvm-nm` confirms all thirty `nano_rx_*` C ABI symbols and the C demo
  symbols are in `qemu-capi.elf`, C function-pointer constants carry the Thumb
  bit, and the C object is not linked into the other twenty-two images; ELF
  attributes show Cortex-M4 hard-float (`VFPv4-D16`, VFP args) for
  the C object. In `qemu-capi.elf`, the C minimum-stack task `task_min` is a
  four-instruction flag store and spin loop with no stack frame (no
  push/sub sp/str to stack), so it fits the 208-word stack (128 guard words plus
  80 usable words) with room for the canary and a full PendSV save.
- **The current v1.1.0 firmware images have not been executed in QEMU in this
  environment.** QEMU is not installed here. `tools/test_qemu.ps1` runs the
  twenty-two exit-based images (including `qemu-mpu-local-arrays`,
  `qemu-safe-state`, `qemu-robot`, `qemu-blackbox`, `qemu-irq-priority`,
  `qemu-mpu-guard`, `qemu-mpu-recursion`, `qemu-watchdog`, `robot_motor`,
  `qemu-async-exec`, `qemu-events-timeouts`, and `qemu-timers-exit`) with a
  per-image timeout and drives the `nano-rx` product image through serial
  stdin/stdout: short boot checks (`NANO-RX 1.1.0 (2026)`), `tasks` immediately
  after boot and after `reboot` with a following `uptime` (six tasks plus
  idle; fails if any CPU percentage exceeds 100% or task plus idle ticks exceed
  uptime), `help` via a backspace edit, `version`, `errors`, `demo` usage,
  `events`/`event set|clear|wait` (including a timeout), `timers`/`timer
  start` one-shot and periodic/`timer stop`, `watchdog
  register|status|kick|unregister`, `blackbox` dump, `blackbox clear`, a long
  run that wraps the 64-record ring, saves `target\qemu-long-run-dump.txt`,
  and replays it with `nano-replay` requiring 64 matched records, unknown/
  overlong input, `demo start`/progress/`stop`/status, `reboot` back to a
  working prompt with an unfrozen black box, and `shutdown` exiting QEMU with
  status 0. After the product run it invokes `tools/blackbox_demo.ps1` with
  `target\qemu-demo-dump.txt` and replays that real dump too, requiring every
  record to match. It continues after failure and writes all build and QEMU
  output to one log (`target/qemu-results.log` by default, or `-LogPath`).
  Passing an explicit `-FirmwareDir` (a copied directory of ELF files) or
  `-SkipBuild` uses the existing ELFs without building. The default and
  copied-ELF paths have both been exercised with `qemu-system-arm` missing:
  each writes its log (including `overall: NOT RUN (QEMU executable not
  found)`) and fails cleanly, while the copied-directory run records
  `skip build: True` without building. Its image-execution path has not run
  because QEMU is unavailable.
- **User-reported external QEMU 8.2.2 results (separate from the above):** the
  user reported that the prior stage's ten exit-based images (`qemu-m3`,
  `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`,
  `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`,
  `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and `qemu-capi`) passed
  three runs each on QEMU 8.2.2. That run predates the v0.1.0, v0.2.0, v1.0.0,
  and v1.1.0 changes, including the BASEPRI priority model, the ABI
  v2/v3/v4/v5 error codes, events/timeouts, software timers/task exit, MPU
  guards, watchdog reset, robot motor demo, safe state, simulated robot, black
  box, and the shell commands. The current v1.1.0 images are **NOT RUN** here
  or externally.
- The STM32 hardware target and auxiliary firmware images were removed at the
  user's request so there is one firmware package to track and run.

Verification levels are kept separate:

| Level | What it means here | Status |
| --- | --- | --- |
| Host-tested | Hardware-independent kernel logic exercised on the host with `SimClock` and `TestPlatform`, plus unit tests for diagnostics, `FaultCode`, `RuntimeDiagnostics`, the self-test framework, initial task frames (including rounded-down tops for odd-word stacks), stack bounds/canary checks, MPU guard geometry/alignment and local-array guard coverage, fill-pattern peak scan, read-only task snapshots, per-task CPU tick accounting (including rejection of a stale baseline of 7 followed by tick 1), preemptive scheduling state including fixed priorities, idle selection, real-tick wake-ups, blocking mutex state with priority inheritance, fixed-size message queues with blocking and non-blocking operations, urgent-context rejection for mutex, queue, and event operations, event/queue/mutex timeout cleanup, software timer callbacks and task exit/slot reuse, no-heap async executor wake-set/poll behavior (interrupt wake, selective polling, self-wake, coalescing, fixed capacity), watchdog registration/check-in/timeout/wraparound/clear behavior, simulated motor/encoder and controller/emergency-stop behavior, fixed-rate loop scheduling/wraparound, motor safe-state reasons/gating/timeout/recovery and snapshot restore, deterministic two-wheel robot/controller/drivers, black-box ring/checksum/freeze/reset-preservation/pre-step state/clear/dump behavior, replay/what-if decisions including wrapped rings and driving sensor failures, `nano-replay` dump parsing/transcript/checksum verification/CLI, and shell line editing/command parsing (including `version`, `reboot`, `shutdown`, `demo`, `events`/`event`, `timers`/`timer`, `watchdog`, and `blackbox` subcommands including `clear`). | Passes (180 tests) |
| Target-compiled | `qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, `nano-rx`, `robot_motor`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`, `qemu-events-timeouts`, `qemu-timers-exit`, `qemu-mpu-guard`, `qemu-mpu-recursion`, `qemu-mpu-local-arrays`, `qemu-watchdog`, `qemu-safe-state`, `qemu-robot`, and `qemu-blackbox` compiled and linked for `thumbv7em-none-eabihf`; ELF/BIN structurally verified on host against the MPS2 map; C ABI layout probe (including ABI v5, 208-word minimum, 512-byte alignment, event/timer storage, and watchdog snapshot) and C demo compiled with Arm GNU GCC 16.2.1. | Passes |
| Disassembly-inspected | `PendSV`/`SVCall`/start-first-task code in the built images inspected with `llvm-objdump` for the BASEPRI start transition and context save/restore; `qemu-irq-priority.elf` and `qemu-capi.elf` checked for strong `TIMER1` vectors; `qemu-capi` ABI symbols, Thumb function-pointer constants, and C object isolation checked with `llvm-nm`/`llvm-objdump`/`arm-none-eabi-readelf`; all 30 C ABI `nano_rx_*` functions confirmed in `qemu-capi.elf`; `task_min` inspected as a frameless flag-store/spin loop. | Passes (static inspection only) |
| QEMU-verified | Current `.elf` images executed under `qemu-system-arm` and checked by `tools/test_qemu.ps1`. | **NOT RUN** for the v1.1.0 stage here (QEMU not installed). User-reported external QEMU 8.2.2 run on the prior stage: all ten exit-based images then present (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and `qemu-capi`) passed three runs each. That run predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; the current v1.1.0 product and regression images are NOT RUN here or externally. |
## Prerequisites

- `rustup` and a stable Rust toolchain (verified with `rustc 1.101.0` /
  `cargo 1.101.0` on Windows).
- The `thumbv7em-none-eabihf` target.
- The `clippy`, `rustfmt`, and `llvm-tools-preview` components.
- PowerShell for the helper scripts in `tools/` and `tests/`.
- The Arm GNU Toolchain (`arm-none-eabi-gcc` and `arm-none-eabi-ar`, verified
  with 16.2.Rel1, `arm-none-eabi-gcc 16.2.1 20261201`) for target builds: it
  compiles the C ABI layout probe in `capi/build.rs` and
  `firmware/csrc/qemu_capi_demo.c` in `firmware/build.rs`. `tools/build.ps1`
  finds it via `ARM_NONE_EABI_GCC`, `PATH`, or `Program Files\Arm`; manual
  target cargo commands need its `bin` directory on `PATH` or
  `ARM_NONE_EABI_GCC`/`ARM_NONE_EABI_AR` set. Host workspace builds do not
  need it.
- For QEMU execution only: `qemu-system-arm` with the `mps2-an386` machine
  model. QEMU is **not** required for host tests, target compilation, or image
  verification.

`rust-toolchain.toml` requests the stable channel, the target, and the three
components. To do it explicitly:

```powershell
rustup show
rustup target add thumbv7em-none-eabihf
rustup component add clippy rustfmt llvm-tools-preview
```

The LLVM tools (`llvm-size`, `llvm-objcopy`, `llvm-objdump`, `llvm-nm`) live
under:

```text
<rustc sysroot>/lib/rustlib/<host-triple>/bin
```

`tools/common.ps1` finds them automatically via `rustc --print sysroot` and
`rustc -vV`. The toolchain in this environment does not ship `llvm-readelf`;
the scripts use `llvm-objdump -h` and accept both its 5-column and 6-column
output forms.

## Build and checks

Run commands from the repository root.

```powershell
# Host workspace build.
cargo build --release --locked --workspace

# Deterministic host tests.
cargo test --workspace --locked

# Host lint and format checks.
cargo clippy --workspace --release --locked -- -D warnings
cargo fmt --all -- --check

# Target clippy: kernel, Cortex-M architecture, MPS2 platform, C ABI, and firmware.
# Manual target builds need arm-none-eabi-gcc/ar on PATH or ARM_NONE_EABI_GCC/AR set.
cargo clippy --target thumbv7em-none-eabihf --release --locked `
  -p kernel -p cortex-m-arch -p mps2-an386 -p capi -p qemu-m3 `
  --features firmware -- -D warnings

# Build and verify all twenty-three QEMU firmware images.
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build.ps1

# Verify optional feature combinations by inspecting the built ELFs.
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\verify_features.ps1

# Build the stripped, path-remapped release zip (target\dist\nano-rx-v1.1.0.zip).
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\package.ps1
```

`--locked` makes Cargo use `Cargo.lock` exactly. If dependencies are
intentionally changed, update `Cargo.lock` deliberately and re-run the checks.

### Cargo target layout

`.cargo/config.toml` deliberately has **no default build target**:

- `cargo build --release --locked --workspace` and
  `cargo test --workspace --locked` run on the host.
- The firmware binaries in `firmware/` are gated by
  `required-features = ["firmware"]` and built for `thumbv7em-none-eabihf`.
- `tools/build.ps1` runs:

  ```powershell
  cargo build --release --locked --target thumbv7em-none-eabihf `
    -p qemu-m3 --features firmware
  ```

- `.cargo/config.toml` sets `rustflags = ["-C", "link-arg=-Tlink.x"]` only for
  the `thumbv7em-none-eabihf` target.

Workspace members:

- `kernel` — hardware-independent, zero-unsafe kernel.
- `arch/cortex-m` (`cortex-m-arch`) — Cortex-M architecture support.
- `platforms/mps2-an386` (`mps2-an386`) — MPS2 AN386 platform crate.
- `capi` (`nano_rx_capi`) — C ABI crate for bare-metal ARM, with public header
  `include/nano_rx.h` and a build-time Arm GCC C11 layout probe. Host builds
  see an empty crate.
- `firmware` (`qemu-m3`) — the single QEMU firmware package with twenty-three
  binaries: `qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
  `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
  `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
  `nano-rx`, `robot_motor`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`,
  `qemu-events-timeouts`, `qemu-timers-exit`, `qemu-mpu-guard`,
  `qemu-mpu-recursion`, `qemu-mpu-local-arrays`, `qemu-watchdog`,
  `qemu-safe-state`, `qemu-robot`, and `qemu-blackbox`.
- `tests/runtime` (`runtime-tests`) — host integration tests.
- `tools/replay` (`nano-replay`) — host black-box dump parser, timeline,
  replay, and what-if CLI.

Target gating:

- `arch/cortex-m` is `#![cfg(all(target_arch = "arm", target_os = "none"))]`
  and has `cortex-m`/`cortex-m-rt`/`kernel` as bare-metal target dependencies
  only; on the host it is an empty crate. The `kernel` crate has no
  `cortex-m`/`cortex-m-rt` dependencies and compiles with
  `#![forbid(unsafe_code)]`.
- `platforms/mps2-an386` is `#![cfg(target_arch = "arm")]` and has bare-metal
  target dependencies only (`cortex-m`, `cortex-m-arch`, `kernel`); on the host
  it is an empty crate. Its timer driver calls
  `cortex_m_arch::preempt::reset_tick` so every timer restart resets the kernel
  tick baseline automatically.
- `capi` is `#![cfg(all(target_arch = "arm", target_os = "none"))]` and has
  bare-metal target dependencies only; on the host it is an empty crate.
- `firmware`'s library is `#![cfg(target_os = "none")]`; its binary requires
  `--features firmware` and the thumb target. `firmware/build.rs` compiles
  `firmware/csrc/qemu_capi_demo.c` with Arm GNU GCC only for
  `target_arch = "arm"` + `target_os = "none"`, using the same Cortex-M4
  hard-float ABI as Rust (`-mcpu=cortex-m4 -mthumb -mfloat-abi=hard
  -mfpu=fpv4-sp-d16`), and links the archive without `--whole-archive` so only
  `qemu-capi` pulls in the C object.

The release profile in the workspace `Cargo.toml` is:

```toml
[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
panic = "abort"
debug = true
```

`debug = true` keeps DWARF debug information in the ELF, which is why the
`target/firmware/*.elf` files are much larger than the flat binaries. QEMU loads
the ELF directly.

### Build artifacts

`tools/build.ps1` writes forty-six files to `target/firmware/`:

| File | Description |
| --- | --- |
| `target/firmware/nano-rx.elf` | **Interactive UART shell firmware to run.** Pass this to QEMU `-kernel`, or use `tools/run_shell.ps1`. |
| `target/firmware/nano-rx.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-preempt-priority.elf` | **Main-API fixed-priority preemption test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-preempt-priority.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-preempt-mutex.elf` | **Main-API blocking mutex priority-inheritance test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-preempt-mutex.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-preempt-queue.elf` | **Main-API message-queue and ISR-safe send test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-preempt-queue.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-preempt-isr-sleep.elf` | **Main-API ISR queue send preserves a recorded sleep test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-preempt-isr-sleep.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-preempt-sleep.elf` | **Main-API sleep/wake and idle-WFI test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-preempt-sleep.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-preempt-slice.elf` | **Main-API 1 ms time-slicing test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-preempt-slice.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-preempt-yield.elf` | **Main-API yield/register test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-preempt-yield.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-preempt-overflow.elf` | **Main-API stack-overflow canary-detection test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-preempt-overflow.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-mpu-guard.elf` | **MPU stack-guard switching and `MemManage` fault test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-mpu-guard.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-mpu-recursion.elf` | **Real recursive stack growth and `MSTKERR` exception-stacking guard test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-mpu-recursion.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-mpu-local-arrays.elf` | **Local arrays 8-256 bytes each hit the 512-byte MPU guard across resets.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-mpu-local-arrays.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-safe-state.elf` | **Motor safe state at boot and after emergency stop, timeout, fault, panic, watchdog, and reset.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-safe-state.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-robot.elf` | **Deterministic two-wheeled robot simulation and sensor-fault safe-state firmware.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-robot.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-blackbox.elf` | **Persistent black-box reset preservation, replay, what-if, and dump formatting firmware.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-blackbox.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-watchdog.elf` | **Critical-task watchdog timeout, report, and system-reset test firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-watchdog.bin` | Flat binary for size and structural verification only. |
| `target/firmware/robot_motor.elf` | **Simulated encoder, fixed-rate motor-control, and urgent emergency-stop demo firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/robot_motor.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-capi.elf` | **C ABI demo firmware (C tasks using every `nano_rx_*` function) to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-capi.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-irq-priority.elf` | **Urgent vs kernel-aware interrupt priority demonstration firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-irq-priority.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-async-exec.elf` | **No-heap async executor with Timer0 interrupt wake-ups firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-async-exec.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-events-timeouts.elf` | **Event flags and bounded timeout regression firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-events-timeouts.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-timers-exit.elf` | **Software timers and task-exit slot reuse regression firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-timers-exit.bin` | Flat binary for size and structural verification only. |
| `target/firmware/qemu-m3.elf` | **Cooperative executor compatibility scenario firmware to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-m3.bin` | Flat binary for size and structural verification only; QEMU does not load it. |

The script clears stale files from `target/firmware/` before writing these.
Cargo's original ELF output remains under
`target/thumbv7em-none-eabihf/release/`. Exact sizes, section breakdown, and
SHA-256 hash are in [BENCHMARKS.md](BENCHMARKS.md).

`tools/package.ps1` performs a separate product build with `RUSTFLAGS`
containing `--remap-path-prefix` mappings for the repository, user profile,
Cargo home, and Rust toolchain paths (plus `-C link-arg=-Tlink.x` because
`RUSTFLAGS` overrides `.cargo/config.toml`). It copies `nano-rx` to staging,
runs `llvm-objcopy --strip-debug`, rejects any remaining `.debug_*` section,
and fails if the ELF bytes still contain `C:\Users` (either slash form,
case-insensitive) or the repository path. The zip contains `nano-rx.elf`,
`LICENSE-MIT`, `LICENSE-APACHE`, and `RUNNING.md`; the script re-opens the zip
and checks the file list and ELF hash. The default output is
`target\dist\nano-rx-v1.1.0.zip`.

## Host tests

Run all host tests with:

```powershell
cargo test --workspace --locked
```

This runs **180 tests**: 131 unit tests inside `kernel`, 7 unit tests in
`tools/replay` (`nano-replay`), and 42 integration tests in `tests/runtime/`.
The integration package has no library or binary; it declares seven test
targets:

| Test target | Coverage |
| --- | --- |
| `tests/runtime/tests/async_executor_tests.rs` | No-heap async executor: interrupt wake only polls after wake, selective polling of one woken task, self-wake repolled in the same pass, coalesced wakes, fixed capacity/completed slots not reused, and out-of-range wake-set indices. |
| `tests/runtime/tests/diagnostics_tests.rs` | Public-API diagnostics snapshots: self-test summary storage, read-only snapshots, task states/counts, scheduler/poll/idle/timer/notification counters, `FaultCode` classification, fatal-fault retention, and preservation of the self-test summary. |
| `tests/runtime/tests/executor_tests.rs` | Round-robin order, cooperative yield, completed-task behavior, empty executor, idle waiting for sleep deadlines, idle waking on an interrupt-safe signal, `run()` completion. |
| `tests/runtime/tests/task_tests.rs` | Unique task IDs and registration, capacity exhaustion, zero capacity, completed slots not reused, state transitions for yield/sleep/wait/complete. |
| `tests/runtime/tests/notification_tests.rs` | Notification delivery, coalescing, pending notification preserved across sleep, notification during sleep via `IrqSignal`, pending notification satisfying a wait, simultaneous notifications, rejected notifications to completed tasks. |
| `tests/runtime/tests/sleep_wake_tests.rs` | Exact deadline expiry, simultaneous sleeping wake-ups in round-robin order, mixed timer/notification wake-ups, idle with only waiting tasks, zero-tick sleep as yield, deadline anchored at action application rather than poll start. |
| `tests/runtime/tests/timer_tests.rs` | Tick/ms conversion and saturation, `MAX_SLEEP_TICKS` clamp, deadline wraparound arithmetic, full sleep across `u32` wrap, exact deadline boundary, mixed long/short deadlines, `MAX_SLEEP_TICKS`/`2^31`/`u32::MAX` boundary clamping, and a `2^31`-tick sleep request clamped through the executor. |

The 131 kernel unit tests cover:

- `diag` (9): error-code round trips and severity, `FaultCode` round trips,
  mapping, and severity, fatal-error promotion to fault fields vs recoverable
  errors, diagnostics error/fault recording, task-state snapshots, read-only
  snapshots with self-test summary, runtime counter reset preserving errors/
  faults/self-tests, boot banner contents, diagnostics report formatting.
- `selftest` (10): report counts/readiness, required vs optional skips, no-pass
  degradation, overflow as failure, runner output, `SelfTestRunner` reporting,
  `READY`/`DEGRADED`/`FAULT` status mapping, and `KERNEL_CASES` passing and
  repeatability on the host.
- `context` (5): initial extended-frame layout, ARMv7-M basic-before-FP
  offsets relative to stack top (`r0 -0x68`, `lr -0x54`, `pc -0x50`,
  `xPSR -0x4C`), `EXC_RETURN`/`xPSR`/PC/arg values, 8-byte PSP alignment,
  top-of-stack placement, rejection of too-small or misaligned stacks, and
  rounding odd-word 8-byte-aligned stack tops down for stack sizes 79, 80, 81,
  1023, and 1024 words while leaving room for the canary and one full PendSV
  save (79 words is rejected by `spawn`/the ABI minimum even though the frame
  itself still fits after rounding).
- `preempt` (27): `PreemptScheduler` start/switch rotation and saved SP tracking,
  capacity/empty-start errors, per-task stack-bounds and priority registration,
  stack-check detection of a corrupted canary or out-of-bounds saved SP,
  sleep/deadline handling through `Schedule`, all-sleeping idle selection plus
  wake-up at the real tick passed to `switch_from_idle`, highest-priority
  selection and preemption of a lower-priority task when a higher-priority
  sleeper wakes, round-robin rotation among equal priorities, priority 0
  running ahead of idle while idle wakes the highest-priority ready task,
  blocking mutex acquisition with owner priority inheritance and
  highest-priority handoff, nested mutex locking with transitive inheritance
  through an ownership chain and level-by-level timeout unwind, depth-limit
  rejection, tie-breaking by task ID, rejection of recursive, non-owner, and
  interrupt-context operations, urgent-context rejection for mutex and queue
  operations (without changing state),
  queue blocking on empty receive/full send, highest-priority waiter wakeup,
  non-blocking send, rejection of blocking queue operations from interrupt
  context, read-only `task_info` snapshots with fill-pattern stack peaks,
  per-task CPU tick accounting (including wrapping and unknown task IDs), and
  `elapsed_ticks` rejecting a stale baseline of 7 followed by a restarted tick
  of 1 while still accepting a real `u32` tick wrap.
- `mutex` (2): owner/waiter bitmask round trips and rejection of out-of-range
  task IDs.
- `event` (3): latched event bits with explicit clear, `Any`/`All` condition
  checks, and waiter bitmask round trips with out-of-range ID rejection.
- `timer` (2): timer handle unbound/bind slot state and timer ID ordering/round
  trips.
- `queue` (2): FIFO ring-buffer behavior with wrap-around and full/empty
  handling, and separate send/receive waiter masks with out-of-range ID
  rejection.
- `shell` (6): printable ASCII echo/storage up to 64 bytes, echo suppression
  for excess bytes, backspace/delete editing without underflow (discarding
  excess bytes before erasing visible text), CR/LF/CRLF termination,
  overlong-line flagging and backspace recovery, and exact command parsing
  (including `version`, `reboot`, `shutdown`, `demo start|stop|status`,
  `events`/`event`, `timers`/`timer`, `watchdog`, and
  `blackbox`/`blackbox dump`/`blackbox clear`/`blackbox demo`) with whitespace
  trimming and unknown commands.
- `stack` (9): stack-bounds validation, usable `[low + 4, high)` PSP range,
  intact-canary/in-bounds acceptance, corrupted-canary and out-of-bounds
  failures, fill-pattern peak word counting above the canary, the 80-word
  minimum usable stack and 208-word total minimum (128-word MPU guard + canary
  + 52-word initial frame + 26-word PendSV save + 1 alignment-slack word),
  MPU guard geometry covering local arrays up to 256 bytes with frame overhead,
  512-byte alignment, and guarded-slice rejection of short or misaligned
  stacks.
- `safety` (7): boot-safe gating until armed, emergency stop forcing zero
  output, command timeout latching and requiring clear+arm, timeout
  wraparound, fatal reasons latching until an explicit new boot state, reason
  round trips with unknown values mapping to `Fault`, and snapshot/restore of
  armed, latched, and last-command-tick state.
- `robot` (6): simulated drivers starting off/clamping/stopping, two-wheel
  plant encoder and distance updates, boot-safe deterministic controller
  commands, emergency-stop/sensor-fault/timeout latching, sensor fault stopping
  a running loop, and repeatable closed-loop convergence.
- `blackbox` (9): ring chronological order and wraparound, record/input
  conversion, checksum corruption detection for records/header/geometry and
  pre-step safety state, freeze latching the first failure and rejecting
  further pushes, failure-only freeze mapping for boot/reset, `.uninit`/reset
  preservation and corruption clearing, clearing to unfreeze and record again,
  bounded RAM/CRC cost reporting, and stable complete dump formatting.
- `replay` (8): exact recorded output replay, command/output/safe-state checks,
  changed gain and changed timeout reporting the first differing decision,
  handling fault/freeze records, wrapped rings replaying exactly after several
  wraps and with a latched safe state/last command tick, and driving steps with
  changing outputs before a sensor failure replaying exactly.
- `scheduler` (9): `Schedule` logic without task storage, selected task running
  state, no double selection, capacity exhaustion, invalid slot/state errors,
  zero-tick sleep as yield, pending notification preserved across sleep,
  oversized sleep clamping and deadline ordering.
- `time` (5): tick units, clamping, wraparound ordering, exact deadline,
  maximum sleep not immediately expired.
- `watchdog` (5): register/check-in deadline refresh and expiry, invalid
  timeout/duplicate/capacity rejection, unregister/check-in/info missing-entry
  errors, slot-order polling with `u32` tick wraparound, and clear.
- `motor` (7): simulated encoder/plant stepping, clamping, and delta reporting;
  saturating proportional controller output and limits; extreme-error overflow
  safety; latched emergency stop forcing zero output until cleared; fixed-rate
  loop scheduling, lateness, and missed deadlines; unstarted and wrapped
  deadlines; and the full progress/latch/coast-to-rest demo scenario.

The 7 `tools/replay` unit tests cover dump parsing and exact replay, detecting
a recorded output mismatch in a checksum-valid dump, rejecting truncated or
inconsistent dumps, rejecting altered dumps through header and record checksums
(including pre-step fields), accepting a dump inside a full terminal transcript,
and parsing what-if overrides to report the first difference.

All tests are deterministic: `SimClock` is a shared simulated monotonic
counter, and `TestPlatform` counts critical sections, records idle deadlines,
and runs a test-provided simulated interrupt callback on each idle wait. No
test depends on wall-clock time or threads.

`tests/runtime/tests/common/mod.rs` provides `SimClock` and `TestPlatform`.
When adding tests, use those helpers instead of sleeping or using real time,
and ensure every `Executor::step` that can enter idle has an `on_wait` callback
that advances the clock or posts a notification; otherwise `step` waits forever
for an interrupt, which is the intended firmware behavior.

Host tests verify kernel logic only. They do not execute Cortex-M instructions,
`BASEPRI`/`PRIMASK`/`WFI`/NVIC behavior, SysTick registers, UART, fault
handlers, or semihosting.

## QEMU regression

The firmware images are built for QEMU's `mps2-an386` machine. QEMU loads the
ELF directly; no flashing or unpacking is required.

### Manual command

From the repository root, after `tools/build.ps1` (substitute any of the
twenty-two exit-based `.elf` files for the main-API `qemu-preempt-mutex.elf`
example):

```powershell
qemu-system-arm -machine mps2-an386 -cpu cortex-m4 -display none -serial stdio -monitor none -semihosting-config enable=on,target=native -icount shift=0,sleep=off -kernel target\firmware\qemu-preempt-mutex.elf
```

For the interactive shell, use the helper script (it builds unless
`-SkipBuild` is passed, then connects the terminal to `-serial mon:stdio` so
`Ctrl-A` followed by `X` quits QEMU):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\run_shell.ps1
```

Flags that matter:

- `-machine mps2-an386 -cpu cortex-m4` selects the Cortex-M4 MPS2 AN386 model
  with the memory map, UART0, SysTick, Timer0/NVIC wiring, and semihosting
  assumed by `platforms/mps2-an386`.
- `-display none -monitor none -serial stdio` routes UART0 to the console with
  no graphical or monitor windows.
- `-semihosting-config enable=on,target=native` is required for
  `SYS_EXIT`/`SYS_EXIT_EXTENDED`; without it `bkpt 0xAB` escalates to a fault
  and the run will not exit cleanly.
- `-icount shift=0,sleep=off` makes virtual time deterministic relative to
  executed instructions and disables host real-time sleeping. SysTick/Timer0
  counts are reproducible, but this is **not** a real-time measurement.

### Automated harness

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\test_qemu.ps1
```

Parameters:

- `-Qemu <path>`: QEMU executable; default `qemu-system-arm` looked up on
  `PATH`.
- `-SkipBuild` (alias `-NoBuild`): use the existing ELF in `-FirmwareDir`
  instead of running `tools/build.ps1`. Passing an explicit `-FirmwareDir`
  also skips the build, so a copied directory of ELF files can be tested
  directly without building.
- `-FirmwareDir <dir>`: defaults to `target\firmware`. Relative paths are
  resolved from the current directory.
- `-LogPath <file>`: optional path for the single combined log; defaults to
  `target\qemu-results.log`.
- `-TimeoutSeconds <n>`: timeout, default 30.

What the harness does:

1. Fails with a clear message if the QEMU executable is not found, after
   writing the log with `overall: NOT RUN (QEMU executable not found)`.
2. Builds all twenty-three firmware images with `tools/build.ps1` unless
   `-SkipBuild` is passed or an explicit `-FirmwareDir` is given. Build output
   (stdout and stderr) is captured into the same log.
3. Runs each exit-based image under QEMU with a per-image timeout (default
   30 s): `qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
   `qemu-preempt-sleep`, `qemu-preempt-overflow`,
   `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`,
   `qemu-preempt-isr-sleep`, `qemu-capi`, `qemu-irq-priority`,
   `qemu-async-exec`, `qemu-events-timeouts`, `qemu-timers-exit`,
   `qemu-mpu-guard`, `qemu-mpu-recursion`, `qemu-mpu-local-arrays`,
   `qemu-watchdog`, `robot_motor`, `qemu-safe-state`, `qemu-robot`, and
   `qemu-blackbox`. A timeout or failure does not stop the remaining images.
4. Requires exit code 0, `NANO-RX OPERATING SYSTEM`, `Tests Failed : 0`,
   `System Status: READY`, and that image's marker:
   - `QEMU-M3 RESULT: PASS` for `qemu-m3`;
   - `QEMU-PREEMPT-YIELD RESULT: PASS` for `qemu-preempt-yield`;
   - `QEMU-PREEMPT-SLICE RESULT: PASS` for `qemu-preempt-slice`;
   - `QEMU-PREEMPT-SLEEP RESULT: PASS` for `qemu-preempt-sleep`;
   - `QEMU-PREEMPT-OVERFLOW RESULT: PASS` for `qemu-preempt-overflow`;
   - `QEMU-PREEMPT-PRIORITY RESULT: PASS` for `qemu-preempt-priority`;
   - `QEMU-PREEMPT-MUTEX RESULT: PASS` for `qemu-preempt-mutex`;
   - `QEMU-PREEMPT-QUEUE RESULT: PASS` for `qemu-preempt-queue`;
   - `QEMU-PREEMPT-ISR-SLEEP RESULT: PASS` for `qemu-preempt-isr-sleep`;
   - `QEMU-CAPI RESULT: PASS` for `qemu-capi`;
   - `QEMU-IRQ-PRIORITY RESULT: PASS` for `qemu-irq-priority`;
   - `QEMU-ASYNC-EXEC RESULT: PASS` for `qemu-async-exec`;
   - `QEMU-EVENTS-TIMEOUTS RESULT: PASS` for `qemu-events-timeouts`;
   - `QEMU-TIMERS-EXIT RESULT: PASS` for `qemu-timers-exit`;
   - `QEMU-MPU-GUARD RESULT: PASS` for `qemu-mpu-guard`;
   - `QEMU-MPU-RECURSION RESULT: PASS` for `qemu-mpu-recursion`;
   - `QEMU-MPU-LOCAL-ARRAYS RESULT: PASS` for `qemu-mpu-local-arrays`;
   - `QEMU-WATCHDOG RESULT: PASS` for `qemu-watchdog`;
   - `ROBOT-MOTOR RESULT: PASS` for `robot_motor`;
   - `QEMU-SAFE-STATE RESULT: PASS` for `qemu-safe-state`;
   - `QEMU-ROBOT RESULT: PASS` for `qemu-robot`;
   - `QEMU-BLACKBOX RESULT: PASS` for `qemu-blackbox`.
5. Drives `nano-rx` interactively through serial stdin/stdout pipes with an
   overall timeout (default 30 s). It waits for `NANO-RX READY`, checks the
   short product boot identification (`NANO-RX 1.1.0 (2026)`), the
   `Boot self-tests: 12 passed, 0 failed` summary, the prompt, and the absence
   of per-test `[PASS]` lines. Immediately after boot it sends `tasks` and then
   `uptime`, failing if any of the seven CPU percentages (six tasks plus idle) exceeds 100% or the sum
   of task plus idle ticks exceeds the uptime read after `tasks`. It then sends
   `help` via a backspace-edited line (`helx\bp`), `version`, `errors`, `demo`
   usage, `events`/`event set|clear|wait` (including a timeout),
   `timers`/`timer start` one-shot and periodic/`timer stop`, `watchdog
   register|status|kick|unregister`, `blackbox` dump, `blackbox clear`,
   `bogus`, and an 80-character overlong line, waiting for each expected reply.
   Next it starts the producer/consumer demo and polls `demo status` until
   produced and consumed are nonzero, stops the demo, checks stopped status,
   lets the robot run long enough to wrap the 64-record ring, captures the dump
   to `target\qemu-long-run-dump.txt`, and runs `nano-replay` requiring 64
   matched records. It sends `reboot` and waits for a fresh banner/prompt,
   immediately repeats the `tasks` plus `uptime` CPU-accounting check, sends
   `version` to prove the prompt works, checks the black box is still unfrozen
   after normal reset, and finally sends `shutdown` and requires QEMU to exit
   with status 0. After the product run it executes
   `tools/blackbox_demo.ps1` (driving sensor failure, crash, reboot, dump, host
   replay) into `target\qemu-demo-dump.txt` and replays that real dump too,
   requiring every record to match and `BLACKBOX DEMO: PASS`. Lines are
   LF-terminated because QEMU's Windows stdio backend strips CR from redirected
   stdin; CR and CRLF are covered by host unit tests.
6. Writes all build output plus each image's captured output, exit code, and
   per-image/overall status to the single log (`target/qemu-results.log` by
   default), then fails if any image failed.

**Status:** the updated v1.1.0 script has been syntax-checked and run only
through its missing-executable paths: the default `target\firmware` path, a
copied ELF directory with `-FirmwareDir`, `-SkipBuild`, the `-NoBuild` alias,
and a custom `-LogPath`. Each writes the combined log with
`overall: NOT RUN (QEMU executable not found)` and exits with an error; the
copied-directory and no-build paths record `skip build: True` without
building. It has not executed any image. QEMU **NOT RUN** for v1.1.0. No
interrupt-latency or real-time figures are claimed from QEMU. When QEMU is
available, run the harness and record QEMU version, command, output, exit
code, and date.

### Expected image behavior (not yet observed here)

Common to all twenty-three images:

- 6 kernel self-tests and 6 MPS2 platform self-tests run and pass.
- The twenty-two regression/demo images print the full banner (architecture
  `ARM Cortex-M4F`, platform `QEMU ARM MPS2 AN386 (Cortex-M4)`), per-test
  lines, and `Tests Passed : 12`, `Tests Failed : 0`, `Tests Skipped: 0`,
  `System Status: READY`.
- The product image `nano-rx` runs the same self-tests silently and prints
  only the compact identification plus `Boot self-tests: 12 passed, 0 failed`.

Image-specific (main-API preemptive images first; `qemu-m3` is the cooperative
compatibility path):

- `qemu-preempt-priority`: four tasks at fixed priorities HIGH (2), MID_A (1),
  MID_B (1), and LOW (0) produce the 10-event order `0,1,2,1,2,3,0,3,3,0`;
  `HIGH`'s wake delta is in `4..=7` ticks, `LOW` busy-loops before that wake
  with zero idle switches, and idle switches occur only after all four tasks
  sleep. The image prints `Priority events: ...`, `Priority timing: ...`,
  `Priority checks: order=true timing=true priority=true idle=true
  selftests=true`, and `QEMU-PREEMPT-PRIORITY RESULT: PASS`, and exits 0. A
  hang hits the 300-tick watchdog and exits 1.
- `qemu-preempt-mutex`: phase 1 has LOW (0) hold a mutex while HIGH (3)
  sleeps; MID (1) wakes and stays runnable; HIGH wakes and blocks on the
  mutex. Priority inheritance boosts LOW, which unlocks and hands ownership to
  HIGH before MID runs. Phase 2 forms a nested chain (LOW owns outer, MID owns
  inner and waits on outer, HIGH waits on inner) while NOISE (2) spins ready;
  HIGH's priority must propagate through MID to LOW so LOW outranks NOISE, and
  LOW snapshots `task_info` to require LOW/MID/HIGH effective priority 3 and
  NOISE Ready at priority 2 before unlocking. The image prints the 9-event
  phase-1 order, checks recursive lock rejection, nested lock success,
  non-owner and interrupt-context errors, requires the loop counters and
  phase-2 completion flags, and prints `QEMU-PREEMPT-MUTEX RESULT: PASS`,
  exiting 0. A hang hits the 300-tick watchdog and exits 1.
- `qemu-preempt-queue`: HIGH (2) blocks receiving from an empty queue; LOW (0)
  sends and wakes it, then fills the 2-message queue while HIGH sleeps and
  triggers Timer0 to test the non-blocking full-queue error path and
  interrupt-context rejection. LOW blocks sending; HIGH wakes and dequeues,
  allowing LOW's retry to succeed; a second Timer0 send wakes HIGH with the
  final message. The image prints the received values and checks, and
  `QEMU-PREEMPT-QUEUE RESULT: PASS`, exiting 0. A hang hits the 300-tick
  watchdog and exits 1.
- `qemu-preempt-isr-sleep`: HIGH (2) blocks on an empty queue; LOW (0), inside
  the kernel-aware `BASEPRI` critical section, pends Timer0 and calls
  `sleep(50)`. The Timer0 handler calls `send_from_isr`, waking HIGH; the send
  only pends `PendSV` and must preserve LOW's recorded sleep. The image prints
  the start/wake/delta ticks
  and `Isr sleep checks: isr=true high_received=true slept=true selftests=true`,
  requiring `delta >= 50`, and prints `QEMU-PREEMPT-ISR-SLEEP RESULT: PASS`,
  exiting 0. Before the `try_send` fix the interrupt overwrote the pending
  sleep with `Yield`, so LOW woke immediately with `delta < 50` and the image
  printed `FAIL`. A hang hits the 300-tick watchdog and exits 1.
- `qemu-preempt-sleep`: both tasks' sleep deltas are within
  `requested..=requested+3` ticks, wake order checks pass, the idle task ran
  (`idle > 0`), zero errors,
  `timing=true order=true idle=true selftests=true`, and
  `QEMU-PREEMPT-SLEEP RESULT: PASS`, exit 0.
- `qemu-preempt-slice`: both tasks complete 4 probes without yielding, at least
  one SysTick slice request occurs, zero register errors,
  `progress=true registers=true slicing=true selftests=true`, and
  `QEMU-PREEMPT-SLICE RESULT: PASS`, exit 0.
- `qemu-preempt-yield`: 16 alternating records from two tasks, zero register
  errors, `order=true registers=true selftests=true`, and
  `QEMU-PREEMPT-YIELD RESULT: PASS`, exit 0.
- `qemu-preempt-overflow`: task A damages its stack canary at word 128 (above the
  MPU guard) and yields; `PendSV` reports `[STACK OVERFLOW]` with
  `Fault code : StackOverflow (0x0005)`, `Code : FaultStackOverflow (0x0905)`,
  task A's ID, and the corrupted canary reason, `DIAGNOSTICS` records the same
  fault with the task ID, the reporter prints
  `Overflow checks: report=true diagnostics=true selftests=true` and
  `QEMU-PREEMPT-OVERFLOW RESULT: PASS`, and exits 0. If task B is scheduled,
  the image prints `FAIL` and exits 1.
- `qemu-mpu-guard`: task B runs first, verifies its own guard is active, and
  yields; task A verifies `PendSV` switched region 0 to its guard and stores to
  the first guard word. The MPU must raise `MemManage` with `DACCVIOL` and
  `MMARVALID` set and `MMFAR` equal to task A's guard base before the write
  completes. The fault reporter validates the fault fields, active guard,
  diagnostics record, and self-tests, prints `QEMU-MPU-GUARD RESULT: PASS`,
  and exits 0; an unblocked store prints `FAIL` and exits 1.
- `qemu-mpu-recursion`: one task on a 512-byte-aligned 4 KiB stack recurses
  with a small frame until PSP is within 64 bytes above its 512-byte guard,
  then places PSP 16 bytes above the guard and waits in `WFI`. The next SysTick
  exception frame overlaps the guard, so hardware stacking must fail with
  `CFSR.MSTKERR`; the fault path must report `MemManage`/`FaultMemManage`
  without reading the missing frame (stacked register fields zero), and the
  reporter validates the active guard, `MSTKERR`, diagnostics, self-tests, and
  that a 128-word (512-byte) sentinel region below the guard is unchanged. It
  prints `QEMU-MPU-RECURSION RESULT: PASS` and exits 0 only if all checks pass.
- `qemu-mpu-local-arrays`: one task on a 512-byte-aligned 4 KiB stack recurses
  with a local byte array of 8, 16, 32, 64, 128, 192, or 256 bytes at each
  level, writing the array on every level. Each stage resets into the next via
  a `.uninit` stage word; the fault reporter must observe a `MemManage`
  data-access fault (`DACCVIOL`/`MMARVALID`) with `MMFAR` inside the active
  512-byte guard, diagnostics/self-tests intact, and the 128-word sentinel
  region below the guard unchanged. After the 256-byte stage it prints
  `QEMU-MPU-LOCAL-ARRAYS RESULT: PASS` and exits 0.
- `qemu-safe-state`: four boots connected by `.uninit` stage/reason words verify
  the safe-state hook and zero motor output at boot, after emergency stop,
  command timeout, a real UsageFault, a panic, a watchdog expiry, and reset.
  It prints `QEMU-SAFE-STATE RESULT: PASS` and exits 0.
- `qemu-robot`: runs the shared deterministic two-wheeled robot for 30 steps
  from 800 mm, checks the fixed output checksum (`0x3A67_8A06`), final distance
  505 mm, left position 295, non-zero outputs, then injects a distance-sensor
  fault and verifies `Fault` with zero outputs; it also checks self-tests and
  zero kernel errors, prints `QEMU-ROBOT RESULT: PASS`, and exits 0.
- `qemu-blackbox`: first boot records 8 normal steps plus one sensor-fault step
  (storing the pre-step safety state in each record) into a capacity-16
  `.uninit` black box, freezes it with `SensorFailure`, verifies checksums and
  that pushes are rejected while frozen, then resets. Second boot restores the
  box through `init`, verifies records, freeze reason, and the recorded
  pre-step safety state survived, replays the recorded inputs exactly, checks a
  changed gain reports first difference index 0, and exercises the dump writer.
  It prints `QEMU-BLACKBOX RESULT: PASS` and exits 0.
- `robot_motor`: one task runs a fixed-rate (5-tick) closed-loop position
  controller against the simulated motor/encoder plant. On iteration 6 it
  enters a kernel-aware `BASEPRI` critical section and pends urgent Timer1 as
  an emergency-stop button; the urgent handler stops/clears Timer1, records
  `BASEPRI`, and sets static atomics without calling any kernel code. The task
  observes the latch, latches `MotorController::emergency_stop`, commands zero
  output for the remaining iterations, and verifies closed-loop progress,
  fixed-rate intervals, urgent execution inside the critical section, one
  latched stop, zero post-stop commands, and coasting to zero velocity. It
  prints `ROBOT-MOTOR RESULT: PASS` and exits 0, or `FAIL` and exits 1; a hang
  hits the 300-tick watchdog.
- `qemu-watchdog`: a higher-priority keeper task registers a 50-tick timeout
  and checks in every 3 ticks; a lower-priority critical task registers a
  12-tick timeout, checks in once after 2 ticks, and stops checking in. On the
  next tick after its deadline the tick hook must record
  `FaultCode::WatchdogTimeout` / `ErrorCode::WatchdogTimeout` with the
  critical task's ID and report `[WATCHDOG]` with matching timeout, last
  check-in, deadline, and detection tick. The custom reporter validates the
  fields, diagnostics, healthy keeper entry, and self-tests, writes a `.uninit`
  marker, and returns so the core requests `SYSRESETREQ`. On the second boot
  the image observes the marker, prints `QEMU-WATCHDOG RESULT: PASS`, and
  exits 0; invalid fields or a missing reset print `FAIL` and exit 1.
- `qemu-capi`: Rust boots with the shared self-tests, prints the boot stage
  and starts the C ABI scenario (ABI version 5), then calls
  `qemu_capi_demo_run()`. The five C tasks exercise all thirty `nano_rx_*`
  functions: task create/start/exit, sleep, yield, mutex
  init/lock/unlock/lock_timeout, queue init/send/receive/send_timeout/
  receive_timeout/send_from_isr, event init/set/clear/wait/wait_timeout,
  timer init/start_one_shot/start_periodic/stop/is_active, and watchdog
  register/kick/unregister/info. Checks include pre-start yield/sleep rejection
  (`INVALID_TASK`, no pending PendSV, before and after task creation),
  pointer/stack/entry validation, recursive-lock rejection with nested
  second-mutex locking and non-owner unlock errors, blocking queue
  send/receive with bounded variants, event Any/All waits and timeouts,
  one-shot/periodic timers with callback counts, watchdog lifecycle, task-exit
  rejection while holding a mutex, and Timer0 kernel-aware interrupt-context
  rejection, full-queue `send_from_isr`, event set/clear, and blocked-receiver
  wakeup. A minimum-stack task runs on the 208-word stack (128 guard words + 80
  usable words) and spins without a stack frame while tick-driven PendSV
  switches save/restore its context; a short-lived task exits through
  `nano_rx_task_exit` and a mutex holder enables the bounded-lock timeout check.
  A Timer1 urgent hook checks that every C ABI kernel call except
  `nano_rx_abi_version()` returns `NANO_RX_ERR_URGENT_CONTEXT`. The image prints
  `C ABI checks   : caller_pass=true selftests=true kernel_errors=0` and
  `QEMU-CAPI RESULT: PASS`, and exits 0; a failed check prints
  `QEMU-CAPI RESULT: FAIL (stage 0x...)` and exits 1; a hang hits the 300-tick
  watchdog and exits 1.
- `qemu-irq-priority`: Timer1 is configured at urgent priority `0x40` and
  Timer0 at kernel-aware priority `0x80`. A task enters the preemptive kernel's
  `BASEPRI` critical section (`0x80`) and pends both timers. Timer1 must run
  inside that critical section while `BASEPRI` still reads `0x80`, must see
  urgent context, must observe that Timer0 has not run, and must get
  `UrgentContext` errors from every fallible kernel call plus neutral read-only
  values. Timer0 must stay pending until the critical section ends, then run
  with `BASEPRI == 0` in kernel-aware context, reject blocking calls with
  `InterruptContext`, and succeed with `send_from_isr`. The task receives the
  message and the image prints `QEMU-IRQ-PRIORITY RESULT: PASS` and exits 0;
  failures print `FAIL` and exit 1; a hang hits the 300-tick watchdog and
  exits 1. This demonstrates ordering/masking behavior only; it makes no
  real-time latency claim.
- `qemu-async-exec`: one preemptive task runs `AsyncExecutor<2>` with two
  pinned `async` futures, each waiting for a Timer0 interrupt event. While both
  are pending the task blocks in `preempt::wait_async_wake()` instead of
  spinning, so the idle task runs `WFI`. Each Timer0 interrupt stops the timer,
  sets one event flag, and wakes the matching static `AsyncWakerData`, marking
  the wake bit and signaling the async wake queue. The image requires each
  future to be polled exactly twice, exactly two waits and two Timer0
  interrupts, both event flags consumed, `idle_switches() > 0`, all 12 boot
  self-tests, and zero kernel errors; it prints `Async exec`/`Async checks`
  lines and `QEMU-ASYNC-EXEC RESULT: PASS` (exit 0) or `FAIL` (exit 1). A hang
  hits the 300-tick watchdog.
- `qemu-timers-exit`: HIGH (1) starts one-shot and periodic software timers,
  sleeps while LOW (0) verifies `try_exit` rejects a mutex owner and then exits
  with `preempt::exit()`, checks timer callback counts and stop/restart handle
  reuse, and spawns two replacement tasks that reuse the freed task slot with
  clean priority and CPU state. It prints `QEMU-TIMERS-EXIT RESULT: PASS` and
  exits 0; failures print `FAIL` and exit 1; a hang hits the 300-tick watchdog.
- `qemu-m3` (cooperative compatibility): runtime diagnostics from the
  diagnostic task and final snapshot; scenario checks pass and
  `QEMU-M3 RESULT: PASS`, exit 0.
- `nano-rx`: the product image prints a compact two-line identification, the
  single-line `Boot self-tests: 12 passed, 0 failed (6 kernel + 6 platform)`
  summary, then `NANO-RX READY` and `nano-rx> `. It spawns six tasks: shell
  (ID 0, priority 3), heartbeat (ID 1, priority 2), worker (ID 2, priority 1),
  demo producer/consumer (IDs 3/4, priority 2), and the robot task (ID 5,
  priority 1). The harness expects the `help` reply (including `version`,
  `demo`, `events`, `timers`, `watchdog`, `blackbox`, `reboot`, and
  `shutdown`), `NANO-RX 1.1.0` / `Release : 2026` version output,
  `Uptime: <n> ticks (<n> ms)`, `Tasks: 6` with CPU ticks/percentages for every
  task and an `idle state=Idle` line (checked immediately after boot and after
  reboot, with every percentage at most 100% and task plus idle ticks at most
  the following `uptime` reading), `Kernel errors: count=0` with `last error:
  none`/`last fault: none` and `UART RX: dropped=0 overrun=0`, `usage: demo
  start|stop|status`, `Event:`/`Event set:`/`Event wait:` output for
  `events`/`event set|clear|wait`, `Timer:`/`Timer started:`/`Timer stopped`
  output for `timers`/`timer start <ticks> [periodic]|stop`, `Watchdogs: 0` and
  `Watchdog registered:`/`Watchdog kicked`/`Watchdog unregistered` output for
  the watchdog commands, a `BLACKBOX v2` dump ending in `BLACKBOX END` for
  `blackbox`, `Blackbox cleared: records=0 frozen=0` for `blackbox clear`,
  `unknown command: bogus`, and `error: line too long (max 64
  bytes)`. `demo start` runs the queue + mutex producer/consumer without
  printing from either task; repeated `demo status` must show running,
  nonzero produced/consumed, and a checksum; `demo stop` followed by status
  must show stopped with nonzero counters. `reboot` must print `Rebooting...`
  and then a fresh boot banner, self-test summary, `NANO-RX READY`, and
  prompt that answers `version`. `shutdown` must print `Shutting down...` and
  exit QEMU with status 0. Echo stops once 64 bytes are stored; excess
  characters are not echoed, and backspace discards excess characters before
  erasing visible text.

## Host-side image verification

`tests/verify_image.ps1` is a structural check on the host. `tools/build.ps1`
runs it for every built image (all twenty-three: `qemu-m3`, `qemu-preempt-yield`,
`qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`,
`qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`,
`qemu-preempt-isr-sleep`, `nano-rx`, `robot_motor`, `qemu-capi`,
`qemu-irq-priority`, `qemu-async-exec`, `qemu-events-timeouts`,
`qemu-timers-exit`, `qemu-mpu-guard`, `qemu-mpu-recursion`,
`qemu-mpu-local-arrays`, `qemu-watchdog`, `qemu-safe-state`, `qemu-robot`,
and `qemu-blackbox`).

### Running directly

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\verify_image.ps1 `
  -Elf .\target\firmware\qemu-m3.elf `
  -Bin .\target\firmware\qemu-m3.bin
```

Optional parameter:

- `-ExpectedStackTop <hex>` overrides the MPS2 default (`0x20400000`).

### Checks performed

1. The flat binary contains at least the full vector table.
2. Initial MSP equals the expected stack top.
3. Reset and HardFault vectors are non-zero Thumb addresses in the code region.
4. Core exception vectors (Reset, NMI, HardFault, MemManage, BusFault,
   UsageFault, SVCall, PendSV, SysTick) are valid Thumb addresses in the code
   region.
5. Every non-zero vector among all 48 entries is a Thumb address in the code
   region; zero reserved entries are allowed.
6. `.vector_table` exists, starts at `0x0000_0000`, and is `0x00c0` bytes.
7. Code sections (`.vector_table`, `.text`, `.rodata`, `.gnu.sgstubs`) fit
   inside the 4 MiB code region at `0x0000_0000`.
8. RAM sections (`.data`, `.bss`, `.uninit`) fit inside the 4 MiB RAM region at
   `0x2000_0000`.
9. `.data`'s load address (LMA) lies in the code region and is included when
   computing the expected flat-binary length.
10. The `.bin` length equals the span from the code base to the end of the
   highest non-empty code-region section, including `.data`'s load image.
11. The binary is no larger than the code region.

The verifier also sums `.data` + `.bss` + `.uninit` and reports static RAM.
Stack use (including task objects and executor tables) is not included.

**What this does not verify:** the script does not execute instructions, does
not emulate the Cortex-M4, does not check that UART0 prints, and does not check
that SysTick/Timer0 interrupts fire. Host tests verify kernel logic with
simulated time; neither replaces QEMU execution.

## Repository conventions

- `#![no_std]` everywhere in kernel/architecture/platform/firmware/capi; no
  heap, allocator, OS, HAL, or Embassy. The C demo is freestanding C11 with no
  libc dependency.
- Hardware-independent kernel modules must not import MCU/PAC types, MPS2
  register addresses, or Cortex-M registers; use `Platform`/`Clock` abstractions
  and `core::fmt::Write`. The `kernel` crate is `#![forbid(unsafe_code)]`.
  Architecture code stays in `arch/cortex-m` and is target-gated to bare-metal
  ARM.
- Keep the MPS2 platform and firmware free of STM32 peripheral addresses or PAC
  types.
- Unsafe code is limited to the boundaries listed in
  [ARCHITECTURE.md](ARCHITECTURE.md). Every `unsafe` block needs an adjacent
  `SAFETY:` comment explaining why it is sound.
- **Interrupt priority rules:** define every interrupt priority explicitly at
  boot. Kernel-aware interrupts (`0x80`: `SysTick`, `UART0RX`, `UART0TX`,
  `Timer0`) are masked by the preemptive runtime's `BASEPRI` critical section
  and may call non-blocking `*_from_isr` kernel APIs. Urgent interrupts
  (`0x40`: `Timer1`) are never masked by the kernel and must not call kernel
  functions, touch scheduler state, or write to the console; kernel calls from
  urgent context return `UrgentContext`/`NANO_RX_ERR_URGENT_CONTEXT`.
  `SVCall`/configurable faults stay at `0x00` and `PendSV` at `0xFF`. Do not
  reintroduce `PRIMASK` in preemptive-kernel critical sections; the cooperative
  executor and platform PRIMASK self-tests keep their original behavior.
- Do not invent peripheral registers or addresses. Cite QEMU's `hw/arm/mps2.c`,
  the CMSDK UART/Timer documentation, or Armv7-M documentation in comments.
- **The preemptive scheduler is the main API.** New tasks should use
  `cortex_m_arch::preempt` (`spawn`, `start`, `yield_now`, `sleep`, `Mutex`,
  `Queue`, `on_tick`). The cooperative executor (`kernel::Task`/`Executor`,
  exercised by `qemu-m3`) stays working as a compatibility path and receives
  no new features; its `poll` methods must stay bounded (no busy-wait, no
  blocking calls). Preemptive test tasks may spin only to exercise preemption.
  No application task code runs in interrupt handlers; ISRs do timer
  bookkeeping and call `preempt::on_tick(now)`, which records the tick and
  pends `PendSV`.
- The C ABI boundary lives in `capi` and is documented in `include/nano_rx.h`:
  exported functions must validate pointer/alignment/stack/entry arguments and
  return a status instead of panicking; `kernel` stays `#![forbid(unsafe_code)]`;
  every `unsafe` block (Rust or FFI) needs an adjacent `SAFETY:` comment. C
  objects and task stacks passed through the ABI must remain valid for the
  program lifetime; changes to C-visible types or constants must update
  `include/nano_rx.h`, `capi/src/layout.rs`, and the build-time probe together.
- Target builds require the Arm GNU Toolchain (`arm-none-eabi-gcc` and
  `arm-none-eabi-ar`) for the C layout probe and `qemu_capi_demo.c`; do not
  bypass the build-time layout check.
- Run `cargo fmt --all -- --check`, `cargo test --workspace --locked`, host and
  target clippy, and `tools/build.ps1` before considering a change complete.
  Run `tools/test_qemu.ps1` when QEMU is available.
- `target/` is ignored. Keep `Cargo.lock` and `rust-toolchain.toml` in sync
  with dependency/toolchain changes.

## v1.1.0 exit criteria

Host-side implementation work is complete:

1. The required release workspace build, 180 host tests, host clippy, fmt, and
   target clippy pass.
2. All twenty-three images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
   `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
   `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
   `nano-rx`, `robot_motor`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`,
   `qemu-events-timeouts`, `qemu-timers-exit`, `qemu-mpu-guard`,
   `qemu-mpu-recursion`, `qemu-mpu-local-arrays`, `qemu-watchdog`,
   `qemu-safe-state`, `qemu-robot`, and `qemu-blackbox`) compile and pass
   structural image verification against the MPS2 map, and the C ABI build-time
   layout probe passes.
3. Interrupt priority levels are explicit: `urgent` (`0x40`, never masked by
   the kernel, no kernel calls), `kernel-aware` (`0x80`, masked by `BASEPRI`,
   may call non-blocking `*_from_isr`), `SVCall`/faults (`0x00`), and `PendSV`
   (`0xFF`). `SysTick`, UART, Timer0, and Timer1 priorities are configured
   explicitly. Preemptive runtime critical sections use `BASEPRI`; urgent
   calls return errors in Rust and C (ABI v5, `NANO_RX_ERR_URGENT_CONTEXT`).
4. `qemu-irq-priority` demonstrates Timer1 running inside a kernel `BASEPRI`
   critical section while Timer0 waits until the section ends.
   `qemu-async-exec` demonstrates a no-heap async executor woken by Timer0,
   `qemu-events-timeouts` demonstrates latched event flags and bounded waits,
   `qemu-timers-exit` demonstrates one-shot/periodic software timers and
   task exit with safe slot reuse, `qemu-mpu-guard` demonstrates per-task
   MPU stack-guard switching and a `MemManage` fault before a guard write,
   `qemu-mpu-recursion` demonstrates real recursive growth into the guard and
   an `MSTKERR` exception-stacking `MemManage` report without touching memory
   below the guard, `qemu-mpu-local-arrays` demonstrates local byte arrays
   8-256 bytes each faulting inside the enlarged 512-byte guard across resets,
   `qemu-watchdog` demonstrates a missed critical-task check-in reporting and
   resetting the core, `robot_motor` demonstrates a simulated-encoder fixed-rate
   control loop with an urgent latched emergency stop, `qemu-safe-state`
   demonstrates motor safe state at boot and after emergency stop, timeout,
   fault, panic, watchdog expiry, and reset, `qemu-robot` demonstrates the
   deterministic two-wheeled robot simulation and sensor-fault safe state, and
   `qemu-blackbox` demonstrates persistent black-box reset preservation,
   exact replay, what-if first difference, and dump formatting.
5. The product image boots with a short banner ending at the `nano-rx> ` prompt,
   implements `help`, `version`, `uptime`, `tasks` (per-task and idle CPU
   usage), `errors`, `demo start|stop|status`, `events`/`event`, `timers`/`timer`,
   `watchdog`, `blackbox`/`blackbox dump`/`blackbox clear`/`blackbox demo`,
   `reboot`, and `shutdown`, runs the simulated robot task with a persistent
   `.uninit` `BlackBox<64>`, and keeps the demo tasks silent so the prompt is
   not flooded.
6. `tools/test_qemu.ps1` runs the twenty-two exit-based images (including
   `qemu-mpu-local-arrays`, `qemu-safe-state`, `qemu-robot`, `qemu-blackbox`,
   `qemu-mpu-guard`, `qemu-mpu-recursion`, `qemu-watchdog`, and `robot_motor`)
   with a timeout and drives `nano-rx` through serial stdin/stdout with a
   timeout, checking commands, demo progress, reboot back to a working prompt,
   shutdown exit 0, continues after failure, and writes all build/QEMU output to
   one log (`target/qemu-results.log` by default). It checks `blackbox clear`,
   runs a long wrap that is replayed with `nano-replay` (64 records required),
   verifies the black box stays unfrozen after a normal reboot, and after the
   product run invokes `tools/blackbox_demo.ps1` for the one-command
   driving/failure/reboot/dump/replay sequence, replaying that real dump too.
   It can run a copied directory of ELF files without building (`-FirmwareDir
   <dir>` or `-SkipBuild`).
7. `tools/package.ps1` produces `target\dist\nano-rx-v1.1.0.zip` containing
   `nano-rx.elf`, `LICENSE-MIT`, `LICENSE-APACHE`, and `RUNNING.md`; the ELF is
   built with `--remap-path-prefix`, stripped of debug sections, and checked for
   embedded `C:\Users`/repository paths.
8. Flash/RAM sizes for all twenty-three images are recorded in
   [BENCHMARKS.md](BENCHMARKS.md) and [MEMORY.md](MEMORY.md); black-box RAM is
   3,380 bytes for `BlackBox<64>` (3,384 bytes `.uninit` with the demo stage
   word) and CRC work is bounded, with no runtime CPU claim while QEMU is
   `NOT RUN`.
9. `LICENSE-MIT` and `LICENSE-APACHE` are present, the manifests declare
   `MIT OR Apache-2.0`, and the boot banner release year is 2026.

Outstanding acceptance verification (not performed in this environment):

1. Run `tools/test_qemu.ps1` with QEMU installed and record the results of all
   twenty-three images in `target/qemu-results.log`.
2. Confirm the twenty-two regression/demo images still pass (including
   `qemu-irq-priority`, `qemu-watchdog`, `robot_motor`, `qemu-async-exec`,
   `qemu-mpu-local-arrays`, `qemu-safe-state`, `qemu-robot`, and
   `qemu-blackbox`), and `nano-rx` answers `help` (including backspace
   editing), `version`, `uptime`, `tasks` immediately after boot and after
   reboot (six tasks plus idle CPU usage; no percentage above 100% and task
   plus idle ticks no greater than the following uptime), `errors`, `demo`
   usage, `blackbox` dump, `blackbox clear`, unknown, and overlong-line inputs;
   `demo start` makes producer/consumer progress, `demo stop` stops it, a long
   run wraps the ring and its dump replays with all 64 records matching,
   `blackbox demo` triggers the driving/failure/reboot/automatic dump sequence,
   `tools/blackbox_demo.ps1` reports `BLACKBOX DEMO: PASS`, the demo dump
   replays with every record matching, `reboot` returns to a fresh working
   prompt with the black box still unfrozen, and `shutdown` exits QEMU with
   status 0.
3. Record tool versions, commands, results, and any deviations.

QEMU execution must be reported separately from host tests and target
compilation. QEMU is **NOT RUN** for v1.1.0. QEMU virtual-time behavior must
not be presented as real-time latency measurements.

## Troubleshooting

| Symptom | Likely cause / fix |
| --- | --- |
| `can't find crate for core` or target not installed | Run `rustup target add thumbv7em-none-eabihf`; verify `rustup show` reports the active target. |
| `cargo build -p qemu-m3` says the binary is skipped | The firmware binary needs `--features firmware` and the thumb target; use `tools/build.ps1` or the explicit command in this document. |
| `could not find link.x`, `memory.x`, or `device.x` errors | Ensure commands run from the repository root and `.cargo/config.toml` is present. `firmware/build.rs` copies `platforms/mps2-an386/{memory.x,device.x}`. |
| `failed to run Arm GNU compiler 'arm-none-eabi-gcc'` or `Arm GNU Toolchain is required` | Install the Arm GNU Toolchain (16.2.Rel1) and put its `bin` directory on `PATH`, or set `ARM_NONE_EABI_GCC` and `ARM_NONE_EABI_AR` to the full paths of `arm-none-eabi-gcc.exe` and `arm-none-eabi-ar.exe`. `tools/build.ps1` searches `PATH` and `Program Files\Arm` automatically. |
| `C ABI layout check failed` | `include/nano_rx.h` and `capi/src/layout.rs` (or the Rust `Mutex`/`Queue<8>` layout) disagree. Update the header, `layout.rs`, and the Rust const asserts together; the compiler error lists the failed `_Static_assert`. |
| QEMU script says `QEMU executable 'qemu-system-arm' was not found on PATH` | QEMU is not installed or not on `PATH`. Install QEMU later and pass `-Qemu <path to qemu-system-arm.exe>`, or add it to `PATH`. This is the expected result in the current environment. |
| QEMU run does not exit or faults at `bkpt 0xAB` | Start QEMU with `-semihosting-config enable=on,target=native`; the firmware exits via semihosting. |
| QEMU run shows wrong machine behavior | Use `-machine mps2-an386 -cpu cortex-m4`; the firmware is linked for the AN386 memory map and 32 external IRQs. |
| `tools/package.ps1` fails with `still contains a local C:\Users path` | Path remapping did not cover a build path. Check the `--remap-path-prefix` entries built from the repository, user profile, Cargo home, and Rust toolchain locations; do not weaken the check. |
| `tools/package.ps1` fails with `still contains debug sections` | Ensure `llvm-objcopy --strip-debug` ran on the copied ELF before zipping; the release profile keeps DWARF (`debug = true`), so stripping is a packaging step. |
| `Missing llvm-objcopy` from a script | Run `rustup component add llvm-tools-preview` and re-run `rustup show`. |
| PowerShell refuses to run a `.ps1` file | Use `powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build.ps1` (or the relevant script). |
| `cargo build --locked` fails after editing a manifest | Update `Cargo.lock` deliberately, review the diff, and re-run checks. |

## References

- [README.md](README.md): project overview, where the firmware is, quick start,
  QEMU command.
- [ARCHITECTURE.md](ARCHITECTURE.md): layers, scheduling, diagnostics,
  self-tests, fault reporting, boot sequence, QEMU scenario, unsafe inventory.
- [BENCHMARKS.md](BENCHMARKS.md): measured size, section breakdown, hash, and
  timing notes.
- [MEMORY.md](MEMORY.md): MPS2 memory map, linker configuration, measured
  RAM/Flash usage, vector table.
- [tests/README.md](tests/README.md): host tests, firmware self-tests, image
  verification, QEMU harness.
- [docs/learning.md](docs/learning.md): plain-language notes, key code lines,
  and exercises for urgent interrupts and the async executor.
