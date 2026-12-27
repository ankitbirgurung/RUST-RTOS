# Developing NANO-RX (v0.1.0)

## Current verification status

As of 2026-12-27:

- Host workspace build, host tests (107: 71 kernel unit + 36 integration),
  formatting, host clippy, and target clippy pass.
- CPU-accounting tick reset is covered: the MPS2 `timer::init` resets the
  platform tick counter and the preemptive kernel tick baseline together on
  every timer restart; `kernel::preempt::elapsed_ticks` rejects backwards
  deltas (host-tested with a stale baseline of 7 and a next tick of 1).
- All eleven firmware images (`qemu-m3`, `qemu-preempt-yield`,
  `qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`,
  `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`,
  `qemu-preempt-isr-sleep`, `nano-rx`, `qemu-capi`) compile for
  `thumbv7em-none-eabihf` and pass host-side structural image verification.
  The product image is `target\firmware\nano-rx.elf`; it is built from the
  `nano-rx` binary in `firmware/` (source `firmware/src/bin/nano-rx.rs`).
- `tools/package.ps1` builds the product ELF with `--remap-path-prefix`,
  strips debug sections, fails if the ELF still contains `C:\Users` or the
  repository path, and writes `target\dist\nano-rx-v0.1.0.zip` with
  `nano-rx.elf`, `LICENSE-MIT`, `LICENSE-APACHE`, and `RUNNING.md`. The
  packaging script has been run locally and its archive was re-opened and
  checked.
- The C ABI build-time layout check passes: `capi/build.rs` compiles a C11
  `_Static_assert` probe against `include/nano_rx.h` with Arm GNU GCC
  16.2.1, and Rust const asserts compare the opaque C storage to `Mutex` and
  `Queue<8>`. `firmware/build.rs` compiles `firmware/csrc/qemu_capi_demo.c`
  with the same Cortex-M4 hard-float ABI and archives it.
- The `PendSV`, `SVCall`, and start-first-task machine code in
  `qemu-preempt-sleep.elf`, `qemu-preempt-overflow.elf`,
  `qemu-preempt-priority.elf`, and `qemu-preempt-mutex.elf` was inspected with
  `llvm-objdump`: the expected save/restore sequence, BASEPRI-guarded start
  sequence, vector table entries, outgoing-stack canary/PSP checks, and
  priority selection path are present. `llvm-nm` confirms all twelve
  `nano_rx_*` C ABI symbols and the C demo symbols are in `qemu-capi.elf`, C
  function-pointer constants carry the Thumb bit, and the C object is not
  linked into the other ten images; ELF attributes show Cortex-M4 hard-float
  (`VFPv4-D16`, VFP args) for the C object. In `qemu-capi.elf`, the C
  minimum-stack task `task_min` is a four-instruction flag store and spin loop
  with no stack frame (no push/sub sp/str to stack), so it fits the 80-word
  stack with room for the canary and a full PendSV save.
- **The current v0.1.0 firmware images have not been executed in QEMU in this
  environment.** QEMU is not installed here. `tools/test_qemu.ps1` runs the
  ten exit-based images with a per-image timeout and drives the `nano-rx`
  product image through serial stdin/stdout: short boot checks, `tasks`
  immediately after boot and after `reboot` with a following `uptime` (fails if
  any CPU percentage exceeds 100% or task plus idle ticks exceed uptime),
  `help` via a backspace edit, `version`, `errors`, `demo` usage,
  unknown/overlong input, `demo start`/progress/`stop`/status, `reboot` back to
  a working prompt, and `shutdown` exiting QEMU with status 0. It continues
  after failure and writes
  `target/qemu-results.log`; it has been syntax-checked and fails cleanly when
  `qemu-system-arm` is missing, but its image-execution path has not run.
- **User-reported external QEMU 8.2.2 results (separate from the above):** the
  user reported that the prior stage's ten exit-based images (`qemu-m3`,
  `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`,
  `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`,
  `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and `qemu-capi`) passed
  three runs each on QEMU 8.2.2. That run predates the v0.1.0 product shell,
  CPU accounting, demo, reboot, and shutdown changes. The current v0.1.0
  images are **NOT RUN** here or externally.
- The STM32 hardware target and auxiliary firmware images were removed at the
  user's request so there is one firmware package to track and run.

Verification levels are kept separate:

| Level | What it means here | Status |
| --- | --- | --- |
| Host-tested | Hardware-independent kernel logic exercised on the host with `SimClock` and `TestPlatform`, plus unit tests for diagnostics, `FaultCode`, `RuntimeDiagnostics`, the self-test framework, initial task frames (including rounded-down tops for odd-word stacks), stack bounds/canary checks and fill-pattern peak scan, read-only task snapshots, per-task CPU tick accounting (including rejection of a stale baseline of 7 followed by tick 1), preemptive scheduling state including fixed priorities, idle selection, real-tick wake-ups, blocking mutex state with priority inheritance, fixed-size message queues with blocking and non-blocking operations, and shell line editing/command parsing (including `version`, `reboot`, `shutdown`, and `demo` subcommands). | Passes (107 tests) |
| Target-compiled | `qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, `nano-rx`, and `qemu-capi` compiled and linked for `thumbv7em-none-eabihf`; ELF/BIN structurally verified on host against the MPS2 map; C ABI layout probe and C demo compiled with Arm GNU GCC 16.2.1. | Passes |
| Disassembly-inspected | `PendSV`/`SVCall`/start-first-task code in `qemu-preempt-sleep.elf`, `qemu-preempt-overflow.elf`, `qemu-preempt-priority.elf`, and `qemu-preempt-mutex.elf` inspected with `llvm-objdump`; `qemu-capi` ABI symbols, Thumb function-pointer constants, and C object isolation checked with `llvm-nm`/`llvm-objdump`/`arm-none-eabi-readelf`; `task_min` inspected as a frameless flag-store/spin loop. | Passes (static inspection only) |
| QEMU-verified | Current `.elf` images executed under `qemu-system-arm` and checked by `tools/test_qemu.ps1`. | **NOT RUN** for the v0.1.0 stage here (QEMU not installed). User-reported external QEMU 8.2.2 run on the prior stage: all ten exit-based images then present (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and `qemu-capi`) passed three runs each. The current v0.1.0 product and regression images are NOT RUN here or externally. |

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

# Build and verify all eleven QEMU firmware images.
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build.ps1

# Build the stripped, path-remapped release zip (target\dist\nano-rx-v0.1.0.zip).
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
- `firmware` (`qemu-m3`) — the single QEMU firmware package with eleven
  binaries: `qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
  `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
  `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
  `nano-rx`, and `qemu-capi`.
- `tests/runtime` (`runtime-tests`) — host integration tests.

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

`tools/build.ps1` writes twenty-two files to `target/firmware/`:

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
| `target/firmware/qemu-capi.elf` | **C ABI demo firmware (C tasks using every `nano_rx_*` function) to run.** Pass this to QEMU `-kernel`. |
| `target/firmware/qemu-capi.bin` | Flat binary for size and structural verification only. |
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
`target\dist\nano-rx-v0.1.0.zip`.

## Host tests

Run all host tests with:

```powershell
cargo test --workspace --locked
```

This runs **107 tests**: 71 unit tests inside `kernel` and 36 integration tests
in `tests/runtime/`. The integration package has no library or binary; it
declares six test targets:

| Test target | Coverage |
| --- | --- |
| `tests/runtime/tests/diagnostics_tests.rs` | Public-API diagnostics snapshots: self-test summary storage, read-only snapshots, task states/counts, scheduler/poll/idle/timer/notification counters, `FaultCode` classification, fatal-fault retention, and preservation of the self-test summary. |
| `tests/runtime/tests/executor_tests.rs` | Round-robin order, cooperative yield, completed-task behavior, empty executor, idle waiting for sleep deadlines, idle waking on an interrupt-safe signal, `run()` completion. |
| `tests/runtime/tests/task_tests.rs` | Unique task IDs and registration, capacity exhaustion, zero capacity, completed slots not reused, state transitions for yield/sleep/wait/complete. |
| `tests/runtime/tests/notification_tests.rs` | Notification delivery, coalescing, pending notification preserved across sleep, notification during sleep via `IrqSignal`, pending notification satisfying a wait, simultaneous notifications, rejected notifications to completed tasks. |
| `tests/runtime/tests/sleep_wake_tests.rs` | Exact deadline expiry, simultaneous sleeping wake-ups in round-robin order, mixed timer/notification wake-ups, idle with only waiting tasks, zero-tick sleep as yield, deadline anchored at action application rather than poll start. |
| `tests/runtime/tests/timer_tests.rs` | Tick/ms conversion and saturation, `MAX_SLEEP_TICKS` clamp, deadline wraparound arithmetic, full sleep across `u32` wrap, exact deadline boundary, mixed long/short deadlines, `MAX_SLEEP_TICKS`/`2^31`/`u32::MAX` boundary clamping, and a `2^31`-tick sleep request clamped through the executor. |

The 71 kernel unit tests cover:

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
- `preempt` (18): `PreemptScheduler` start/switch rotation and saved SP tracking,
  capacity/empty-start errors, per-task stack-bounds and priority registration,
  stack-check detection of a corrupted canary or out-of-bounds saved SP,
  sleep/deadline handling through `Schedule`, all-sleeping idle selection plus
  wake-up at the real tick passed to `switch_from_idle`, highest-priority
  selection and preemption of a lower-priority task when a higher-priority
  sleeper wakes, round-robin rotation among equal priorities, priority 0
  running ahead of idle while idle wakes the highest-priority ready task,
  blocking mutex acquisition with owner priority inheritance and
  highest-priority handoff, tie-breaking by task ID, rejection of recursive,
  nested, non-owner, and interrupt-context operations, queue blocking on empty
  receive/full send, highest-priority waiter wakeup, non-blocking send,
  rejection of blocking queue operations from interrupt context, read-only
  `task_info` snapshots with fill-pattern stack peaks, per-task CPU tick
  accounting (including wrapping and unknown task IDs), and `elapsed_ticks`
  rejecting a stale baseline of 7 followed by a restarted tick of 1 while still
  accepting a real `u32` tick wrap.
- `mutex` (2): owner/waiter bitmask round trips and rejection of out-of-range
  task IDs.
- `queue` (2): FIFO ring-buffer behavior with wrap-around and full/empty
  handling, and separate send/receive waiter masks with out-of-range ID
  rejection.
- `shell` (5): printable ASCII echo/storage up to 64 bytes, echo suppression
  for excess bytes, backspace/delete editing without underflow (discarding
  excess bytes before erasing visible text), CR/LF/CRLF termination,
  overlong-line flagging and backspace recovery, and exact command parsing
  (including `version`, `reboot`, `shutdown`, and `demo start|stop|status`)
  with whitespace trimming and unknown commands.
- `stack` (6): stack-bounds validation, usable `[low + 4, high)` PSP range,
  intact-canary/in-bounds acceptance, corrupted-canary and out-of-bounds
  failures, fill-pattern peak word counting above the canary, and the 80-word
  minimum stack (canary + 52-word initial frame + 26-word PendSV save + 1
  alignment-slack word).
- `scheduler` (9): `Schedule` logic without task storage, selected task running
  state, no double selection, capacity exhaustion, invalid slot/state errors,
  zero-tick sleep as yield, pending notification preserved across sleep,
  oversized sleep clamping and deadline ordering.
- `time` (5): tick units, clamping, wraparound ordering, exact deadline,
  maximum sleep not immediately expired.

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
PRIMASK/`WFI`/NVIC behavior, SysTick registers, UART, fault handlers, or
semihosting.

## QEMU regression

The firmware images are built for QEMU's `mps2-an386` machine. QEMU loads the
ELF directly; no flashing or unpacking is required.

### Manual command

From the repository root, after `tools/build.ps1` (substitute any of the ten
exit-based `.elf` files for the main-API `qemu-preempt-mutex.elf` example):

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
- `-SkipBuild`: use the existing ELF in `-FirmwareDir` instead of running
  `tools/build.ps1`.
- `-FirmwareDir <dir>`: defaults to `target\firmware`.
- `-TimeoutSeconds <n>`: timeout, default 30.

What the harness does:

1. Fails immediately with a clear message if the QEMU executable is not found.
2. Builds all eleven firmware images with `tools/build.ps1` unless `-SkipBuild`.
3. Runs each exit-based image under QEMU with a per-image timeout (default
   30 s): `qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
   `qemu-preempt-sleep`, `qemu-preempt-overflow`,
   `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`,
   `qemu-preempt-isr-sleep`, then `qemu-capi`. A timeout or failure does not
   stop the remaining images.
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
   - `QEMU-CAPI RESULT: PASS` for `qemu-capi`.
5. Drives `nano-rx` interactively through serial stdin/stdout pipes with an
   overall timeout (default 30 s). It waits for `NANO-RX READY`, checks the
   short product boot identification (`NANO-RX 0.1.0 (2026)`), the
   `Boot self-tests: 12 passed, 0 failed` summary, the prompt, and the absence
   of per-test `[PASS]` lines. Immediately after boot it sends `tasks` and then
   `uptime`, failing if any of the six CPU percentages exceeds 100% or the sum
   of task plus idle ticks exceeds the uptime read after `tasks`. It then sends
   `help` via a backspace-edited line (`helx\bp`), `version`, `errors`, `demo`
   usage, `bogus`, and an 80-character overlong line, waiting for each expected
   reply. Next it starts the producer/consumer demo and polls `demo status`
   until produced and consumed are nonzero, stops the demo, checks stopped
   status, sends `reboot` and waits for a fresh banner/prompt, immediately
   repeats the `tasks` plus `uptime` CPU-accounting check, sends `version` to
   prove the prompt works, and finally sends `shutdown` and requires QEMU to
   exit with status 0. Lines are LF-terminated because QEMU's Windows stdio
   backend strips CR from redirected stdin; CR and CRLF are covered by host
   unit tests.
6. Writes the captured output, exit codes, and per-image/overall status to
   `target/qemu-results.log`, then fails if any image failed.

**Status:** the updated v0.1.0 script has been syntax-checked and run only far
enough to confirm it reports the missing QEMU executable cleanly. It has not
executed any image, and `target/qemu-results.log` has not been produced for
this stage. When QEMU is available, run the harness and record QEMU version,
command, output, exit code, and date.

### Expected image behavior (not yet observed here)

Common to all eleven images:

- 6 kernel self-tests and 6 MPS2 platform self-tests run and pass.
- The ten regression images print the full banner (architecture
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
- `qemu-preempt-mutex`: LOW (0) holds a mutex while HIGH (2) sleeps; MID (1)
  wakes and stays runnable; HIGH wakes and blocks on the mutex. Priority
  inheritance boosts LOW, which unlocks and hands ownership to HIGH before MID
  runs. The image prints the 9-event order, checks recursive/nested/non-owner
  and interrupt-context errors, requires both loop counters non-zero, and
  prints `QEMU-PREEMPT-MUTEX RESULT: PASS`, exiting 0. A hang hits the 300-tick
  watchdog and exits 1.
- `qemu-preempt-queue`: HIGH (2) blocks receiving from an empty queue; LOW (0)
  sends and wakes it, then fills the 2-message queue while HIGH sleeps and
  triggers Timer0 to test the non-blocking full-queue error path and
  interrupt-context rejection. LOW blocks sending; HIGH wakes and dequeues,
  allowing LOW's retry to succeed; a second Timer0 send wakes HIGH with the
  final message. The image prints the received values and checks, and
  `QEMU-PREEMPT-QUEUE RESULT: PASS`, exiting 0. A hang hits the 300-tick
  watchdog and exits 1.
- `qemu-preempt-isr-sleep`: HIGH (2) blocks on an empty queue; LOW (0), inside
  `interrupt::free`, pends Timer0 and calls `sleep(50)`. The Timer0 handler
  calls `send_from_isr`, waking HIGH; the send only pends `PendSV` and must
  preserve LOW's recorded sleep. The image prints the start/wake/delta ticks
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
- `qemu-preempt-overflow`: task A damages its stack canary and yields; `PendSV`
  reports `[STACK OVERFLOW]` with `Fault code : StackOverflow (0x0005)`,
  `Code : FaultStackOverflow (0x0905)`, task A's ID, and the corrupted canary
  reason, `DIAGNOSTICS` records the same fault with the task ID, the reporter
  prints `Overflow checks: report=true diagnostics=true selftests=true` and
  `QEMU-PREEMPT-OVERFLOW RESULT: PASS`, and exits 0. If task B is scheduled,
  the image prints `FAIL` and exits 1.
- `qemu-capi`: Rust boots with the shared self-tests, prints the boot stage
  and starts the C ABI scenario, then calls `qemu_capi_demo_run()`. The C tasks
  exercise all twelve `nano_rx_*` functions (task create/start, sleep, yield,
  mutex init/lock/unlock, queue init/send/receive/send_from_isr), including
  pre-start yield/sleep rejection (`INVALID_TASK`, no pending PendSV, before
  and after task creation), pointer/stack/entry validation, mutex
  recursive/nested/non-owner errors, blocking queue send/receive, and Timer0
  interrupt-context rejection, full-queue `send_from_isr`, and blocked-receiver
  wakeup. A third C task runs on the 80-word minimum stack and spins without a
  stack frame while tick-driven PendSV switches save/restore its context. The
  image prints
  `C ABI checks   : caller_pass=true selftests=true kernel_errors=0` and
  `QEMU-CAPI RESULT: PASS`, and exits 0; a failed check prints
  `QEMU-CAPI RESULT: FAIL (stage 0x...)` and exits 1; a hang hits the 300-tick
  watchdog and exits 1.
- `qemu-m3` (cooperative compatibility): runtime diagnostics from the
  diagnostic task and final snapshot; scenario checks pass and
  `QEMU-M3 RESULT: PASS`, exit 0.
- `nano-rx`: the product image prints a compact two-line identification, the
  single-line `Boot self-tests: 12 passed, 0 failed (6 kernel + 6 platform)`
  summary, then `NANO-RX READY` and `nano-rx> `. It spawns five tasks: shell
  (ID 0, priority 3), heartbeat (ID 1, priority 2), worker (ID 2, priority 1),
  and demo producer/consumer (IDs 3/4, priority 2). The harness expects the
  `help` reply (including `version`, `demo`, `reboot`, and `shutdown`),
  `NANO-RX 0.1.0` / `Release : 2026` version output, `Uptime: <n> ticks
  (<n> ms)`, `Tasks: 5` with CPU ticks/percentages for every task and an
  `idle state=Idle` line (checked immediately after boot and after reboot,
  with every percentage at most 100% and task plus idle ticks at most the
  following `uptime` reading), `Kernel errors: count=0` with `last error: none`/
  `last fault: none` and `UART RX: dropped=0 overrun=0`, `usage: demo
  start|stop|status`, `unknown command: bogus`, and `error: line too long (max
  64 bytes)`. `demo start` runs the queue + mutex producer/consumer without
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
runs it for every built image (`qemu-m3`, `qemu-preempt-yield`,
`qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`,
`qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`,
`qemu-preempt-isr-sleep`, `nano-rx`, `qemu-capi`).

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

## v0.1.0 exit criteria

Host-side implementation work is complete:

1. The required release workspace build, 107 host tests, host clippy, fmt, and
   target clippy pass.
2. `qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`,
   `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`,
   `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, `nano-rx`, and `qemu-capi`
   compile and pass structural image verification against the MPS2 map, and the
   C ABI build-time layout probe passes.
3. The product image boots with a short banner ending at the `nano-rx> ` prompt,
   implements `help`, `version`, `uptime`, `tasks` (per-task and idle CPU
   usage), `errors`, `demo start|stop|status`, `reboot`, and `shutdown`, and
   keeps the demo tasks silent so the prompt is not flooded.
4. `tools/test_qemu.ps1` runs the ten exit-based images with a timeout and
   drives `nano-rx` through serial stdin/stdout with a timeout, checking
   commands, demo progress, reboot back to a working prompt, shutdown exit 0,
   continues after failure, and writes `target/qemu-results.log`.
5. `tools/package.ps1` produces `target\dist\nano-rx-v0.1.0.zip` containing
   `nano-rx.elf`, `LICENSE-MIT`, `LICENSE-APACHE`, and `RUNNING.md`; the ELF is
   built with `--remap-path-prefix`, stripped of debug sections, and checked for
   embedded `C:\Users`/repository paths.
6. `LICENSE-MIT` and `LICENSE-APACHE` are present, the manifests declare
   `MIT OR Apache-2.0`, and the boot banner release year is 2026.

Outstanding acceptance verification (not performed in this environment):

1. Run `tools/test_qemu.ps1` with QEMU installed and record the results of all
   eleven images in `target/qemu-results.log`.
2. Confirm the ten regression images still pass, and `nano-rx` answers `help`
   (including backspace editing), `version`, `uptime`, `tasks` immediately
   after boot and after reboot (five tasks plus idle CPU usage; no percentage
   above 100% and task plus idle ticks no greater than the following uptime),
   `errors`, `demo` usage, unknown, and overlong-line inputs; `demo start`
   makes producer/consumer progress, `demo stop` stops it, `reboot` returns to
   a fresh working prompt, and `shutdown` exits QEMU with status 0.
3. Record tool versions, commands, results, and any deviations.

QEMU execution must be reported separately from host tests and target
compilation. It has not been claimed as done for v0.1.0.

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
