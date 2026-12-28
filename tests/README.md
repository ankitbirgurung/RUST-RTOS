# Tests and Verification

The project has three host-side verification layers, a build-time C ABI layout
check, one emulator harness that is written but not yet executed for v1.1.0,
and one firmware package built as twenty-three images:

1. **Host runtime/unit tests** in `tests/runtime/` and `kernel` exercise the
   hardware-independent kernel with a simulated clock and platform. The
   `kernel::preempt` tests cover the main preemptive scheduler API (priorities,
   stack checks, fill-pattern stack peaks, read-only task snapshots, per-task
   CPU tick accounting, sleep, mutex, queue, events/timeouts, software timers,
   task exit with slot reuse, watchdog registry timeouts/wraparound, and
   urgent-context rejection);
   `kernel::shell` tests line editing and command parsing (including `version`,
   `reboot`, `shutdown`, `demo`, `events`/`event`, `timers`/`timer`,
   `watchdog`, and `blackbox` subcommands including `clear`); `kernel::safety`,
   `kernel::robot`, `kernel::blackbox`, and `kernel::replay` cover safe state
   (including snapshot/restore), the simulated two-wheeled robot, persistent
   black-box recording (including pre-step safety state, failure-only freeze,
   and clearing), and replay/what-if (including wrapped rings and driving
   sensor failures); `tools/replay` has unit tests for dump/transcript parsing,
   checksum verification, and CLI behavior; the async
   executor tests cover the no-heap fixed-capacity executor and wake-set
   polling; the executor tests cover the cooperative compatibility path.
2. **Firmware self-tests** in `kernel` and `platforms/mps2-an386` are real
   startup tests compiled into all twenty-three images
   (`nano-rx`, `qemu-preempt-priority`, `qemu-preempt-mutex`,
   `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, `qemu-preempt-sleep`,
   `qemu-preempt-slice`, `qemu-preempt-yield`, `qemu-preempt-overflow`,
   `qemu-mpu-guard`, `qemu-mpu-recursion`, `qemu-mpu-local-arrays`,
   `qemu-watchdog`, `robot_motor`, `qemu-safe-state`, `qemu-robot`,
   `qemu-blackbox`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`,
   `qemu-events-timeouts`, `qemu-timers-exit`, and the cooperative
   compatibility image `qemu-m3`). The kernel cases also run as a host unit
   test; the MPS2 platform cases require MPS2 core registers, UART0, SysTick,
   and Timer0/NVIC.
3. **C ABI build-time layout check** in `capi/build.rs` compiles a generated
   C11 `_Static_assert` probe against `include/nano_rx.h` with
   `arm-none-eabi-gcc` and compares it to `capi/src/layout.rs`; Rust const
   asserts in `capi/src/lib.rs` compare the C storage types to `Mutex`,
   `Queue<8>`, `Event`, and `Timer`, and the watchdog snapshot layout to
   `layout.rs`. `firmware/build.rs` compiles `firmware/csrc/qemu_capi_demo.c`
   with the same Cortex-M4 hard-float ABI as Rust.
4. **Host image verification** in `tests/verify_image.ps1` checks the structure
   of each built `target/firmware/*.{elf,bin}`.
5. **QEMU regression harness** in `tools/test_qemu.ps1` runs the twenty-two
   exit-based `target/firmware/*.elf` images (including `qemu-irq-priority`,
   `qemu-async-exec`, `qemu-events-timeouts`, `qemu-timers-exit`,
   `qemu-mpu-guard`, `qemu-mpu-recursion`, `qemu-mpu-local-arrays`,
   `qemu-watchdog`, `robot_motor`, `qemu-safe-state`, `qemu-robot`, and
   `qemu-blackbox`), checks output and exit code, drives `nano-rx` through
   serial stdin/stdout with a timeout (including `blackbox clear`, a long
   wrap that is replayed with `nano-replay` requiring 64 records, and an
   unfrozen black box after normal reset), runs `tools/blackbox_demo.ps1` and
   replays the captured demo dump with every record matching, and writes all
   build and QEMU output to one log (`target/qemu-results.log` by default). It
   can use a copied directory of ELF files without building (`-FirmwareDir
   <dir>` or `-SkipBuild`). **It has not been executed against
   QEMU in this environment** because QEMU is not installed; it writes
   `overall: NOT RUN` to the log and exits with an error.

## Host tests

Run all workspace tests from the repository root:

```powershell
cargo test --workspace --locked
```

This runs **180 tests**: 131 unit tests inside `kernel`, 7 unit tests in
`tools/replay` (`nano-replay`), and 42 integration tests in `tests/runtime/`.
The integration package has no library or binary; it declares seven test
targets:

| Test target | Focus |
| --- | --- |
| `tests/runtime/tests/async_executor_tests.rs` | No-heap async executor: interrupt wake polls only after wake, selective polling of the woken task, self-wake repolled in the same pass, coalesced wakes, fixed capacity and completed slots not reused, and out-of-range wake-set indices. |
| `tests/runtime/tests/diagnostics_tests.rs` | Public-API diagnostics snapshots: self-test summary storage, read-only snapshots, task states/counts, scheduler/poll/idle/timer/notification counters, `FaultCode` classification, fatal-fault retention, and preservation of the self-test summary. |
| `tests/runtime/tests/executor_tests.rs` | Round-robin order, cooperative yield, completed tasks, empty executor, idle until a sleep deadline, idle waking on an interrupt-safe signal, `run()` returning after all tasks complete. |
| `tests/runtime/tests/task_tests.rs` | Task registration and unique IDs, capacity exhaustion, zero capacity, completed slots not reused, and state transitions for yield/sleep/wait/complete. |
| `tests/runtime/tests/notification_tests.rs` | Notification delivery, coalescing, pending notification preserved across sleep, notification during sleep via `IrqSignal`, pending notification satisfying a wait, simultaneous notifications, and rejected notifications to completed tasks. |
| `tests/runtime/tests/sleep_wake_tests.rs` | Exact deadline expiry, simultaneous sleeping wake-ups in round-robin order, mixed timer/notification wake-ups, idle with only waiting tasks, zero-tick sleep as yield, and deadline anchored at action application rather than poll start. |
| `tests/runtime/tests/timer_tests.rs` | Tick/ms conversion and saturation, `MAX_SLEEP_TICKS` clamp, wraparound-safe deadline arithmetic, a full sleep across the `u32` wrap, the exact-deadline boundary, mixed long/short deadlines, `MAX_SLEEP_TICKS`/`2^31`/`u32::MAX` boundary clamping, and a `2^31`-tick sleep request clamped through the executor. |

The 131 `kernel` unit tests are:

| Module | Count | Focus |
| --- | ---: | --- |
| `kernel::diag::tests` | 9 | Error-code round trips/severity, `FaultCode` round trips/mapping/severity, fatal-error promotion to fault fields, diagnostics error and fault recording, task-state snapshots, read-only snapshots with self-test summary, runtime counter reset preserving errors/faults/self-tests, boot banner identity, diagnostics report formatting. |
| `kernel::selftest::tests` | 10 | Report counts/readiness, required vs optional skips, no-pass degradation, overflow as failure, runner output, `SelfTestRunner` reporting, `READY`/`DEGRADED`/`FAULT` status mapping, and `KERNEL_CASES` passing/repeatability on the host. |
| `kernel::context::tests` | 5 | Initial extended-frame layout, ARMv7-M basic-before-FP offsets from stack top (`r0 -0x68`, `lr -0x54`, `pc -0x50`, `xPSR -0x4C`, `s0-s15 -0x48..-0x0C`, `FPSCR -0x08`, reserved `-0x04`, saved PSP top `-0xD0`), `EXC_RETURN`/`xPSR`/PC/argument values, 8-byte PSP alignment, top-of-stack placement, rejection of too-small or misaligned stacks, and rounding odd-word 8-byte-aligned stack tops down for stack sizes 79, 80, 81, 1023, and 1024 words while keeping room for the canary and one full PendSV save. |
| `kernel::preempt::tests` | 27 | `PreemptScheduler` start/switch rotation and saved stack pointers, capacity/empty-start errors, per-task stack-bounds and priority registration, stack-check detection of corrupted canaries and out-of-bounds saved SPs, sleep/deadline handling through `Schedule`, selection of idle when all tasks sleep followed by wake-up at the real tick passed to `switch_from_idle`, highest-priority selection and preemption of a lower-priority task when a higher-priority sleeper wakes, round-robin rotation among equal priorities, priority 0 running ahead of idle while idle wakes the highest-priority ready task, blocking mutex acquisition with owner priority inheritance and highest-priority handoff, nested mutex locking with transitive inheritance through an ownership chain and level-by-level timeout unwind, nesting-depth limit rejection, equal-priority tie-breaking by task ID, rejection of recursive, non-owner, and interrupt-context operations, urgent-context rejection for mutex/queue/event operations without changing state, queue blocking on empty receive/full send, highest-priority waiter wakeup, non-blocking send, rejection of blocking queue operations from interrupt context, event `Any`/`All` waits with multi-waiter wakeup and latched clear, event timeout waiter cleanup and zero-timeout polling, queue send/receive timeout cleanup with resource-wake priority, mutex timeout cleanup restoring inherited priority with handoff winning over an elapsed deadline, software timer one-shot/periodic firing, stop/restart handle reuse, capacity and context rejection, task exit rejecting a mutex owner and releasing/reusing slots with all state reset, read-only `task_info` snapshots with fill-pattern stack peaks, per-task CPU tick accounting (including wrapping and unknown task IDs), and `elapsed_ticks` rejecting a stale baseline of 7 with next tick 1 while accepting a real `u32` wrap. |
| `kernel::timer::tests` | 2 | Timer handle unbound/bind slot state and timer ID ordering/round trips. |
| `kernel::mutex::tests` | 2 | Owner/waiter bitmask round trips and rejection of out-of-range task IDs. |
| `kernel::event::tests` | 3 | Latched event bits with explicit clear, `Any`/`All` condition checks, and waiter bitmask round trips with out-of-range ID rejection. |
| `kernel::queue::tests` | 2 | FIFO ring-buffer behavior with wrap-around and full/empty handling, and separate send/receive waiter masks with out-of-range ID rejection. |
| `kernel::shell::tests` | 6 | Printable ASCII storage/echo up to 64 bytes, echo suppression for excess bytes, backspace/delete editing without underflow (discarding excess bytes before erasing visible text), CR/LF/CRLF single termination, overlong-line flagging and backspace recovery, and exact command parsing (including `version`, `reboot`, `shutdown`, `demo start|stop|status`, `events`/`event set|clear|wait|status`, `timers`/`timer start|stop`, `watchdog register|kick|unregister`, and `blackbox`/`blackbox dump`/`blackbox clear`/`blackbox demo`, with decimal and `0x` masks) with whitespace trimming and unknown commands. |
| `kernel::stack::tests` | 9 | Stack-bounds validation, usable `[low + 4, high)` PSP range, intact-canary/in-bounds acceptance, corrupted-canary and out-of-bounds failures, fill-pattern peak word counting above the canary, the 80-word minimum usable stack and 208-word total minimum (128 MPU guard words + 1 canary + 52 initial-frame + 26 PendSV-save + 1 alignment-slack word), and MPU guard geometry covering local arrays up to 256 bytes with frame overhead, 512-byte alignment, and guarded-slice rejection of short or misaligned stacks. |
| `kernel::safety::tests` | 7 | Boot-safe gating until armed, emergency stop forcing zero output, command timeout latching and requiring clear+arm, timeout wraparound, fatal reasons latching until an explicit new boot state, reason round trips with unknown values mapping to `Fault`, and snapshot/restore of armed, latched, and last-command-tick state. |
| `kernel::robot::tests` | 6 | Simulated drivers starting off/clamping/stopping, two-wheel plant encoder and distance updates, boot-safe deterministic controller commands, emergency-stop/sensor-fault/timeout latching, sensor fault stopping a running loop, and repeatable closed-loop convergence. |
| `kernel::blackbox::tests` | 9 | Ring chronological order and wraparound, record/input conversion, checksum corruption detection for records/header/geometry and pre-step safety state, freeze latching the first failure and rejecting further pushes, failure-only freeze mapping for boot/reset, `.uninit`/reset preservation and corruption clearing, clearing to unfreeze and record again, bounded RAM/CRC cost reporting, and stable complete dump formatting. |
| `kernel::replay::tests` | 8 | Exact recorded output replay, command/output/safe-state checks, changed gain and changed timeout reporting the first differing decision, handling fault/freeze records, wrapped rings replaying exactly after several wraps and with a latched safe state/last command tick, and driving steps with changing outputs before a sensor failure replaying exactly. |
| `kernel::scheduler::tests` | 9 | Running state until apply, no double selection, capacity exhaustion, invalid slot/state errors, zero-tick sleep as yield, pending notification preserved across sleep, oversized sleep clamping and deadline ordering. |
| `kernel::time::tests` | 5 | Tick units, clamping to `MAX_SLEEP_TICKS`, wraparound ordering, exact deadline, maximum sleep not immediately expired. |
| `kernel::watchdog::tests` | 5 | Register/check-in deadline refresh and expiry, invalid timeout/duplicate/capacity rejection, unregister/check-in/info missing-entry errors, slot-order polling with `u32` tick wraparound, and clear. |
| `kernel::motor::tests` | 7 | Simulated encoder/plant stepping, command clamping, and delta reporting; saturating proportional controller output and limits; extreme-error overflow safety; latched emergency stop forcing zero output until cleared; fixed-rate loop scheduling, lateness, and missed deadlines; unstarted and wrapped-deadline behavior; and the full progress/latch/coast-to-rest demo scenario. |

The 7 `tools/replay` unit tests cover dump parsing and exact replay, detecting a
recorded output mismatch in a checksum-valid dump, rejecting truncated or
inconsistent dumps, rejecting altered dumps through header and record checksums
(including pre-step fields), accepting a dump inside a full terminal transcript,
and parsing what-if overrides to report the first difference.

`tests/runtime/tests/common/mod.rs` provides:

- `SimClock`: a deterministic simulated monotonic tick counter. Clones share
  the same counter, so a test can keep one handle for assertions and move
  another into the simulated interrupt callback.
- `TestPlatform`: counts critical sections, records the `next_deadline`
  argument of every idle wait, and invokes an optional `on_wait` callback on
  each idle wait. The callback plays the role of an interrupt source: it can
  advance `SimClock`, call `IrqSignal::notify`, or both. It must not poll tasks.

Tests are single-threaded and deterministic; no test sleeps on wall-clock time.
A test that calls `Executor::step` while all tasks are blocked must install an
`on_wait` callback that makes progress, because the executor otherwise enters
idle waiting for an interrupt (the correct firmware behavior).

The host tests verify kernel logic only. They do not verify Cortex-M exception
entry/exit, `PendSV`/`SVCall` switching, `BASEPRI`/`PRIMASK` save/restore,
`WFI`, NVIC priorities, SysTick/Timer0/Timer1 registers, UART0, fault
handlers, or semihosting.

## Firmware startup self-tests

The self-test framework is `kernel::selftest` (`SelfTestId`, `SelfTestStatus`,
`SelfTestResult`, `SelfTestReport`, `SelfTestRunner`; see
[ARCHITECTURE.md](../ARCHITECTURE.md#self-tests)). The report prints
`Tests Passed`, `Tests Failed`, and `System Status` as `READY`, `DEGRADED`, or
`FAULT`. A boot is `READY` only when at least one test ran, nothing failed, the
fixed 16-entry report did not overflow, and no required test was skipped. A
failure or overflow prints `FAULT`; no passes or a required skip prints
`DEGRADED`. In either non-`READY` case no scheduler is started.

### Kernel cases (`KERNEL_CASES`)

Run on the MPS2 target by all twenty-three images; also run by
`kernel::selftest::tests::kernel_cases_pass_on_host`.

| Case | Focus |
| --- | --- |
| `kernel.empty_executor` | Empty executor returns `NoTasks`, no idle wait. |
| `kernel.task_lifecycle` | Registration IDs, capacity full, round-robin polls, completion, `AllComplete`, completed slots not reused. |
| `kernel.round_robin` | Three yielding tasks run `[0, 1, 2, 0, 1, 2]` with no idle wait. |
| `kernel.notifications` | `IrqSignal` wake, coalescing, thread-context notify, rejected notification for empty slot. |
| `kernel.sleep_semantics` | Zero-tick sleep yields; pending notification does not veto sleep, is preserved, and is consumed after waking. |
| `kernel.sleep_clamp` | `u32::MAX` sleep clamps to `MAX_SLEEP_TICKS` and wakes at the clamped deadline. |

### MPS2 platform cases (`mps2_an386::selftest::CASES`)

Run by all twenty-three images after the kernel cases. They touch real core
registers, UART0, SysTick, and Timer0/NVIC. The `arch.critical_section` and
`interrupt.timer0_nvic` cases intentionally test the cooperative-compatibility
`PRIMASK` primitives, not the preemptive kernel's `BASEPRI` critical sections.

| Case | Focus |
| --- | --- |
| `arch.vtor_stack_fpu` | VTOR equals linked vector table, 128-byte aligned, in code region; MSP within RAM; FPU CP10/CP11 full access. |
| `arch.critical_section` | PRIMASK clear on entry, nested critical sections, restore preserves an already-masked state. |
| `memory.layout` | `_stack_start`, `__sidata`/`__sdata`/`__edata`/`__sbss`/`__ebss` ranges and ordering, >= 1 KiB stack headroom, vector table SP word, Reset vector, VTOR at code base. |
| `platform.uart` | UART0 TX_EN/RX_EN set, BAUDDIV >= 16. |
| `timer.systick` | SysTick ENABLE/TICKINT/CLKSOURCE, reload value, real SysTick interrupt advances time by at least 3 ticks. |
| `interrupt.timer0_nvic` | Timer0 IRQ 8 is held pending while PRIMASK is set, then delivered exactly once after unmasking; handler clears the source; status not stuck. |

Every image runs all 12 cases (6 kernel + 6 MPS2) and checks the report is 12
passed, 0 failed, 0 skipped before running its scenario.

## Scenario tests in the firmware images

- `qemu-m3`: six-task cooperative round-robin/sleep/notification/idle/
  diagnostics scenario; final marker `QEMU-M3 RESULT: PASS`.
- `qemu-preempt-yield`: two tasks on static 4 KiB stacks alternate for 16
  yields; integer (`r4`..`r11`) and FPU (`s16`..`s31`) patterns are checked
  across every switch; final marker `QEMU-PREEMPT-YIELD RESULT: PASS`.
- `qemu-preempt-slice`: two tasks that never yield each complete 4 spinning
  probes while SysTick pends `PendSV` every 1 ms; progress, at least one slice
  request, and integer/FPU pattern preservation are checked; final marker
  `QEMU-PREEMPT-SLICE RESULT: PASS`.
- `qemu-preempt-sleep`: two tasks sleep for 5 then 3 ticks (A) and 9 then 2
  ticks (B); each wake delta must be in `requested..=requested+3` ticks, wake
  order is checked, and the runtime must enter its built-in idle task (`WFI`
  loop) while both sleep; final marker `QEMU-PREEMPT-SLEEP RESULT: PASS`.
- `qemu-preempt-overflow`: task A overwrites the canary at word 128 (the first
  usable word immediately above its 512-byte MPU guard) and yields; `PendSV`
  must report `FaultCode::StackOverflow` with task A's ID and halt before task
  B runs. The image's overflow reporter validates the report, the diagnostics
  record, and the self-tests before printing
  `QEMU-PREEMPT-OVERFLOW RESULT: PASS` and exiting 0; if task B runs, it prints
  `FAIL` and exits 1. This preserves after-the-fact canary detection; the
  separate `qemu-mpu-guard` image exercises the MPU guard fault.
- `qemu-preempt-priority`: four tasks at priorities HIGH (2), MID_A (1), MID_B
  (1), and LOW (0) must produce the event order `HIGH, MID_A, MID_B, MID_A,
  MID_B, LOW, HIGH, LOW, LOW, HIGH`. HIGH is registered last but starts first;
  the equal-priority mids alternate on explicit yields; LOW busy-loops until
  HIGH's 4-tick sleep deadline, when the next tick's `PendSV` must preempt LOW.
  The image checks the wake delta (`4..=7` ticks), that idle did not run while
  LOW was ready (`idle_before == 0`), that idle ran once all four tasks slept
  (`idle_after > 0`), and the self-tests, then prints
  `QEMU-PREEMPT-PRIORITY RESULT: PASS` and exits 0; a 300-tick watchdog fails
  a hang. The cooperative executor is not involved.
- `qemu-preempt-mutex`: HIGH (3), NOISE (2), MID (1), and LOW (0) share two
  mutexes in two phases. Phase 1 has LOW hold a mutex while HIGH sleeps; MID
  wakes first and stays runnable, then HIGH wakes and blocks on the mutex;
  priority inheritance boosts LOW so LOW unlocks and hands ownership to HIGH
  before MID runs. Phase 2 forms a nested chain (LOW owns outer, MID owns inner
  and waits on outer, HIGH waits on inner) with NOISE spinning ready; HIGH's
  priority must propagate through MID to LOW so LOW outranks NOISE, and LOW
  snapshots `task_info` to require effective priority 3 for LOW/MID/HIGH and
  NOISE Ready at priority 2 before unlocking. The image checks the 9-event
  phase-1 order, recursive-lock rejection and nested-lock success, non-owner
  errors, lock/unlock from the SysTick interrupt returning `InterruptContext`,
  loop counters, phase-2 completion flags, and the self-tests; final marker
  `QEMU-PREEMPT-MUTEX RESULT: PASS`.
- `qemu-preempt-queue`: HIGH (2) receives and LOW (0) sends through a fixed
  2-message queue. The scenario checks blocking receive from an empty queue,
  blocking send to a full queue, highest-priority wakeups, and non-blocking
  Timer0 interrupt sends (full-queue error and waking a blocked receiver);
  final marker `QEMU-PREEMPT-QUEUE RESULT: PASS`.
- `qemu-preempt-isr-sleep`: HIGH (2) blocks on an empty queue; LOW (0), inside
  the kernel-aware `BASEPRI` critical section, pends Timer0 and calls
  `sleep(50)`. The Timer0 handler's `send_from_isr` wakes HIGH but must only
  pend `PendSV` and preserve LOW's recorded sleep, so LOW must resume at least
  50 ticks later; final marker `QEMU-PREEMPT-ISR-SLEEP RESULT: PASS`. Fails
  before the `try_send` fix and passes after it.
- `qemu-capi`: Rust runs boot self-tests, SysTick/Timer0/Timer1/NVIC setup, and
  the final report; five C tasks and C Timer0 (kernel-aware) and Timer1
  (urgent) hooks in `firmware/csrc/qemu_capi_demo.c` use every function in
  `include/nano_rx.h` (ABI version 5): task create/start/exit, sleep, yield,
  mutex init/lock/unlock/lock_timeout (including recursive-lock rejection,
  nested second-mutex locking, non-owner errors, and a bounded wait against a
  holder task), queue init/send/receive/send_timeout/receive_timeout, event
  init/set/clear/wait/wait_timeout with Any/All and timeout checks,
  one-shot/periodic timer init/start/stop/is_active with callback counts,
  watchdog register/kick/unregister/info, and `send_from_isr` from Timer0
  (full-queue error, interrupt-context rejection of all task-only functions,
  event set/clear, and waking a blocked receiver). The urgent Timer1 hook
  checks that every ABI kernel call except `nano_rx_abi_version()` returns
  `NANO_RX_ERR_URGENT_CONTEXT`. Before `nano_rx_start`, yield and sleep must
  return `INVALID_TASK` without pending PendSV (tested before any task exists
  and after tasks are created). One task runs on the minimum 208-word stack
  (128 MPU guard words + 80 usable words) and spins with no stack frame so periodic
  SysTick/PendSV switches exercise the minimum-stack save/restore; a flag
  proves it ran. A short-lived task proves `nano_rx_task_exit` succeeds, and
  the holder task holds a mutex across the bounded lock check. It also checks
  NULL/misaligned pointer rejection for every pointer-taking function, invalid
  stack sizes, a non-Thumb entry address, and `NO_READY_TASK` from
  `nano_rx_start` on an empty task table. Final marker `QEMU-CAPI RESULT:
  PASS`; any failed check prints `FAIL (stage 0x...)` and exits 1; a 300-tick
  watchdog fails a hang. The Rust finish path also requires zero kernel errors,
  the urgent-context check flag, the Timer0 event-set and timer-callback flags,
  the ephemeral-task flag, and `urgent_phase == 0`.
- `qemu-irq-priority`: Timer1 is configured urgent (`0x40`) and Timer0
  kernel-aware (`0x80`). A task enters the preemptive kernel's `BASEPRI`
  critical section (`0x80`) and pends both. Timer1 must run inside the section
  while `BASEPRI` still reads `0x80`, before Timer0 runs, and must get
  `UrgentContext` errors from every fallible kernel call plus neutral read-only
  values. Timer0 must remain pending until the section ends, then run with
  `BASEPRI == 0` in kernel-aware context, reject blocking calls with
  `InterruptContext`, and deliver a message with `send_from_isr`; final marker
  `QEMU-IRQ-PRIORITY RESULT: PASS`. This checks ordering and masking behavior
  only; no real-time latency is claimed from QEMU.
- `qemu-events-timeouts`: HIGH (1) verifies latched event bits, `Any`/`All`
  waits, `InvalidMask` errors, event/queue/mutex timeout waiter cleanup, and
  event wake-up from kernel-aware Timer0 `set`/`clear`; LOW (0) holds a mutex
  while HIGH's `lock_timeout` expires, so the image also checks that the owner's
  inherited priority returns to base. Final marker
  `QEMU-EVENTS-TIMEOUTS RESULT: PASS`.
- `qemu-timers-exit`: HIGH (1) starts one-shot and periodic software timers,
  sleeps while LOW (0) verifies `try_exit` rejects a mutex owner and then exits
  with `preempt::exit()`, checks timer callback counts and stop/restart slot
  reuse, and spawns two replacement tasks that reuse the freed task slot with
  clean priority/CPU state. Final marker `QEMU-TIMERS-EXIT RESULT: PASS`.
- `qemu-mpu-guard`: two tasks on 512-byte-aligned 4 KiB stacks verify that the
  MPU is enabled and region 0 matches the running task's 512-byte no-access
  guard. Task B (priority 2) verifies its guard and yields; task A (priority 1)
  verifies that `PendSV` switched region 0 to task A's guard, then stores to the
  guard base. The store must raise `MemManage` (`FaultCode::HardFault` /
  `ErrorCode::FaultMemManage`, `MMFAR` at the guard base, `CFSR` `DACCVIOL` and
  `MMARVALID`) before modifying memory. The custom reporter validates the fault
  fields, active guard, diagnostics record, and self-tests, prints
  `QEMU-MPU-GUARD RESULT: PASS`, and exits 0; an unblocked store prints `FAIL`
  and exits 1. The guard protects only the 512-byte region below the stack, and
  a very large local frame can skip over that guard in one stack-pointer
  adjustment; `PendSV` still has the after-the-fact canary/bounds fallback.
- `qemu-mpu-recursion`: one task on a 512-byte-aligned 4 KiB stack recurses
  with a small frame until PSP is within 64 bytes above its 512-byte no-access
  guard, then sets PSP 16 bytes above the guard and waits in `WFI`. The next
  SysTick exception frame overlaps the guard, so hardware exception stacking
  must fail with `CFSR.MSTKERR`; the raw-pointer fault trampolines and capture
  path must not read the missing frame, must report `MemManage` /
  `ErrorCode::FaultMemManage` with zeroed stacked-register fields, and the
  custom reporter validates the active guard, `MSTKERR`, diagnostics,
  self-tests, and that a 128-word (512-byte) sentinel region below the guard is
  unchanged. It prints `QEMU-MPU-RECURSION RESULT: PASS` and exits 0 only if
  every check passes.
- `qemu-mpu-local-arrays`: one task on a 512-byte-aligned 4 KiB stack recurses
  with local byte arrays of 8, 16, 32, 64, 128, 192, or 256 bytes at each level,
  writing every array. A 4-byte `.uninit` stage word resets into each next
  stage; the fault reporter requires a `MemManage` data-access fault
  (`DACCVIOL`/`MMARVALID`) with `MMFAR` inside the active 512-byte guard,
  diagnostics/self-tests intact, and the 128-word (512-byte) sentinel below the
  guard unchanged. It prints `QEMU-MPU-LOCAL-ARRAYS RESULT: PASS` and exits 0
  after the 256-byte stage.
- `qemu-safe-state`: four boots connected by `.uninit` stage/reason words
  verify the safe-state hook and zero motor output at boot, after emergency
  stop, command timeout, a real UsageFault, a panic, a watchdog expiry, and
  reset. It prints `QEMU-SAFE-STATE RESULT: PASS` and exits 0.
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
  observes the latch, calls `MotorController::emergency_stop`, commands zero
  output for the remaining iterations, and verifies closed-loop progress,
  fixed-rate intervals, urgent execution inside the critical section, a single
  latched stop, zero post-stop output, and coasting to zero velocity. Final
  marker `ROBOT-MOTOR RESULT: PASS`; a hang hits the 300-tick watchdog.
- `qemu-watchdog`: a higher-priority keeper task registers a 50-tick watchdog
  timeout and checks in every 3 ticks; a lower-priority critical task registers
  a 12-tick timeout, checks in once after 2 ticks, then stops checking in. On
  the next tick after its deadline the tick hook must record
  `FaultCode::WatchdogTimeout` / `ErrorCode::WatchdogTimeout` with the critical
  task's ID and report `[WATCHDOG]` with matching timeout, last check-in,
  deadline, and detection tick. The custom reporter validates those fields,
  diagnostics, the healthy keeper entry, and the self-tests, writes a marker to
  a 4-byte `.uninit` word that survives reset, and returns so the default path
  requests `SYSRESETREQ`. On the second boot the image observes the marker,
  prints `QEMU-WATCHDOG RESULT: PASS`, and exits 0; invalid fields or a missing
  reset print `FAIL` and exit 1.
- `qemu-async-exec`: one preemptive task runs `AsyncExecutor<2>` with two
  pinned `async` futures, each waiting for a Timer0 interrupt event. The task
  blocks in `preempt::wait_async_wake()` while both are pending, so idle runs
  `WFI` instead of busy-polling. Each Timer0 interrupt stops the timer, sets its
  event flag, and wakes the matching static `AsyncWakerData` (marking a
  `WakeSet` bit and signaling the one-message wake queue). The image checks
  each future was polled exactly twice, exactly two waits and two Timer0
  interrupts occurred, both events were consumed, `idle_switches() > 0`, all 12
  boot self-tests passed, and zero kernel errors were recorded; final marker
  `QEMU-ASYNC-EXEC RESULT: PASS`, a hang hits the 300-tick watchdog.
- `nano-rx`: the product image. It prints a compact two-line identification,
  runs the 12 boot self-tests silently, prints one summary line
  (`Boot self-tests: 12 passed, 0 failed`), then `NANO-RX READY` and the
  `nano-rx> ` prompt. It enables the UART0 RX interrupt and spawns six tasks:
  shell (ID 0, priority 3), heartbeat (ID 1, priority 2), worker (ID 2,
  priority 1), demo producer/consumer (IDs 3 and 4, priority 2), and the robot
  task (ID 5, priority 1, period 5 ticks). `UART0RX`
  queues each byte with `send_from_isr` into a 64-entry queue, counts full-queue
  drops and UART overruns, and clears the latched RX status. The shell blocks on
  the queue and uses the 64-byte `kernel::shell::LineEditor` for echo,
  backspace, CR/LF/CRLF, overlong-line, and unknown-command handling; echo stops
  at 64 bytes (excess bytes are counted, not echoed), and backspace discards
  excess bytes before erasing visible text. Commands are `help`, `version`,
  `uptime`, `tasks` (every task's ID, state, priority, CPU ticks/percentage, and
  peak stack use via `preempt::task_info`, plus idle CPU usage), `errors`
  (kernel diagnostics plus UART loss counters), `demo start|stop|status`,
  `events`/`event set|clear|wait|status`, `timers`/`timer start <ticks>
  [periodic]|stop`, `watchdog register|kick|unregister`, `blackbox`/`blackbox
  dump`, `blackbox clear`, `blackbox demo`, `reboot`, and `shutdown`. The robot
  task records each step and its pre-step safety state into the persistent
  `.uninit` `BlackBox<64>` and freezes it on failure; boot and normal reset do
  not freeze it, and `blackbox clear` clears records and a latched failure so
  the robot runs and records again. `blackbox demo` drives with changing
  outputs, injects a sensor fault, freezes as `SensorFailure`, crashes/resets,
  and dumps after reboot. The producer/consumer demo uses a `Queue<8>` and a `Mutex`; the demo
  tasks never write to UART. `reboot` resets the Cortex-M and
  returns to a fresh prompt; `shutdown` exits QEMU with semihosting status 0.
  MPS2 `timer::init` resets both the platform tick counter and the preemptive
  kernel tick baseline on every timer restart, and CPU accounting rejects
  backwards wrapped deltas. The serial harness checks the short boot, commands,
  `blackbox clear`, a long run that wraps the ring and is replayed with
  `nano-replay` (64 records required), demo progress, reboot (with the black box
  still unfrozen), and shutdown, including `tasks` immediately after boot and
  after reboot followed by `uptime` to verify percentages and tick totals. The
  harness also runs `tools/blackbox_demo.ps1` and replays the real demo dump
  with every record matching.

## Host-side image verification

`tests/verify_image.ps1` is a structural check on a generated firmware image.
It is a guard against linker-map, vector-table, and packaging mistakes; it is
not a substitute for QEMU.

### Running

Build and verify all twenty-three images:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build.ps1
```

Or run the verifier directly on one image:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\verify_image.ps1 `
  -Elf .\target\firmware\qemu-m3.elf `
  -Bin .\target\firmware\qemu-m3.bin
```

Optional parameter:

- `-ExpectedStackTop <hex>` overrides the MPS2 default (`0x20400000`).

The script exits with a non-zero status and a `FAIL:` message on the first
failed check. On success it prints `PASS` lines for the vector table, flash
image, static RAM sections, and ELF section bounds.

### Platform expectations

| Property | `mps2-an386` |
| --- | --- |
| Code base / size | `0x0000_0000` / 4 MiB |
| RAM base / size | `0x2000_0000` / 4 MiB |
| External IRQs | 32 |
| Vector table entries | 48 |
| `.vector_table` size | `0x00c0` |
| Default initial MSP | `0x2040_0000` |

The map is explicit data in the script, not inferred from the ELF, so a wrong
`memory.x` or a stray address fails verification.

### What is checked

1. The flat binary contains at least the full vector table.
2. Word 0 (initial MSP) equals the expected stack top.
3. Reset and HardFault vectors are non-zero Thumb addresses in the code region.
4. Core exception vectors (Reset, NMI, HardFault, MemManage, BusFault,
   UsageFault, SVCall, PendSV, SysTick) are non-zero Thumb addresses in the
   code region.
5. Every non-zero vector among all 48 entries is a Thumb address in the code
   region. Zero entries for reserved vectors are allowed.
6. `.vector_table` exists, starts at `0x0000_0000`, and has size `0x00c0`.
7. Code sections (`.vector_table`, `.text`, `.rodata`, `.gnu.sgstubs`) fit in
   the 4 MiB code region.
8. RAM sections (`.data`, `.bss`, `.uninit`) fit in the 4 MiB RAM region.
9. `.data`'s load address (LMA) lies in the code region.
10. The `.bin` length equals the span from the code base to the end of the
    highest non-empty code-region section, including `.data`'s load image.
11. The binary is no larger than the code region.

The verifier sums `.data` + `.bss` + `.uninit` and reports it as static RAM.
Runtime stack use (including task objects, executor tables, and call frames) is
not included because it is not known statically; the preemptive images' static
task stacks and the runtime's idle stack are included in `.bss`. The script
accepts both the 5-column and
6-column forms of `llvm-objdump -h` output.

### What is not checked

- No instruction is executed, so a valid-looking image can still fail at
  runtime.
- The Cortex-M4 reset sequence, FPU enable, `WFI`, SysTick, Timer0/Timer1/NVIC
  priorities, `BASEPRI`/`PRIMASK` behavior, `PendSV`/`SVCall` context
  switching, and exception behavior are not emulated.
- UART0 output is not produced or checked.
- Stack depth, interrupt latency, and timing are not measured.
- Fault handlers and semihosting exit are not executed.
- QEMU was not used.

## QEMU regression harness

`tools/test_qemu.ps1` is the automated MPS2 regression harness. It requires
`qemu-system-arm` on `PATH` or passed with `-Qemu <path>`.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\test_qemu.ps1
```

Options: `-Qemu <path>`, `-SkipBuild` (alias `-NoBuild`), `-FirmwareDir <dir>`
(default `target\firmware`), `-LogPath <file>` (default
`target\qemu-results.log`), `-TimeoutSeconds <n>` (default 30). Passing an
explicit `-FirmwareDir` uses the ELF files already in that directory without
building, so a copied directory of ELF files can be tested directly.

The harness runs each image ELF with:

```text
qemu-system-arm -machine mps2-an386 -cpu cortex-m4 -display none -serial stdio
  -monitor none -semihosting-config enable=on,target=native
  -icount shift=0,sleep=off -kernel <image>.elf
```

A per-image timeout kills a stuck run, the harness continues to the next
image, and all build output plus captured image output and statuses are written
to the single log (`target/qemu-results.log` by default). The harness exits
with failure if any image timed out, exited non-zero, or missed its marker.

| Image | Expected result | Checks |
| --- | --- | --- |
| `qemu-m3.elf` | Exit 0 | Output contains `NANO-RX OPERATING SYSTEM`, `Tests Failed : 0`, `System Status: READY`, and `QEMU-M3 RESULT: PASS`. |
| `qemu-preempt-yield.elf` | Exit 0 | Same boot checks plus `QEMU-PREEMPT-YIELD RESULT: PASS`. |
| `qemu-preempt-slice.elf` | Exit 0 | Same boot checks plus `QEMU-PREEMPT-SLICE RESULT: PASS`. |
| `qemu-preempt-sleep.elf` | Exit 0 | Same boot checks plus `QEMU-PREEMPT-SLEEP RESULT: PASS`. |
| `qemu-preempt-overflow.elf` | Exit 0 | Same boot checks plus `QEMU-PREEMPT-OVERFLOW RESULT: PASS` after a validated `StackOverflow` report with the damaged task's ID. |
| `qemu-preempt-priority.elf` | Exit 0 | Same boot checks plus `QEMU-PREEMPT-PRIORITY RESULT: PASS` after the fixed-priority ordering, preemption, idle, and timing checks. |
| `qemu-preempt-mutex.elf` | Exit 0 | Same boot checks plus `QEMU-PREEMPT-MUTEX RESULT: PASS` after the phase-1 priority-inheritance, handoff, error, and event-order checks and the phase-2 nested-mutex transitive-inheritance snapshot checks. |
| `qemu-preempt-queue.elf` | Exit 0 | Same boot checks plus `QEMU-PREEMPT-QUEUE RESULT: PASS` after the blocking send/receive and Timer0 interrupt-send checks. |
| `qemu-preempt-isr-sleep.elf` | Exit 0 | Same boot checks plus `QEMU-PREEMPT-ISR-SLEEP RESULT: PASS` after verifying the ISR send preserved LOW's recorded sleep for at least 50 ticks. |
| `qemu-capi.elf` | Exit 0 | Same boot checks plus `QEMU-CAPI RESULT: PASS` after the C tasks pass pre-start yield/sleep rejection, pointer/argument validation, task create/start/exit (including a minimum 208-word stack task, an ephemeral exiting task, and a mutex holder), sleep, yield, mutex lock/timeout, queue send/receive/timeout, events with Any/All and timeout, one-shot/periodic software timers, watchdog lifecycle, kernel-aware Timer0 interrupt-context, full-queue, event set/clear, and wakeup checks, plus the urgent Timer1 `NANO_RX_ERR_URGENT_CONTEXT` checks, with zero kernel errors. |
| `qemu-irq-priority.elf` | Exit 0 | Same boot checks plus `QEMU-IRQ-PRIORITY RESULT: PASS` after verifying urgent Timer1 runs inside the kernel `BASEPRI` critical section, gets urgent-context errors, and kernel-aware Timer0 waits until the section ends and then sends from ISR. |
| `qemu-async-exec.elf` | Exit 0 | Same boot checks plus `QEMU-ASYNC-EXEC RESULT: PASS` after verifying each async future is polled exactly twice, Timer0 interrupts wake the executor task through static wakers, the task blocks instead of busy-polling (`idle_switches() > 0`), and zero kernel errors occurred. |
| `qemu-events-timeouts.elf` | Exit 0 | Same boot checks plus `QEMU-EVENTS-TIMEOUTS RESULT: PASS` after verifying event latches, `Any`/`All` waits, Timer0 event set/clear, and event/queue/mutex timeout waiter cleanup. |
| `qemu-timers-exit.elf` | Exit 0 | Same boot checks plus `QEMU-TIMERS-EXIT RESULT: PASS` after verifying one-shot/periodic software timers, stop/restart handle reuse, mutex-owner exit rejection, and task-slot reuse by replacement tasks. |
| `qemu-mpu-guard.elf` | Exit 0 | Same boot checks plus `QEMU-MPU-GUARD RESULT: PASS` after verifying per-task MPU guard switching in `PendSV`, a `MemManage` fault (`DACCVIOL`/`MMARVALID`, `MMFAR` at task A's guard base) on a guard write before corruption, the active guard, diagnostics record, and self-tests. |
| `qemu-mpu-recursion.elf` | Exit 0 | Same boot checks plus `QEMU-MPU-RECURSION RESULT: PASS` after verifying real recursive stack growth to the guard, `CFSR.MSTKERR` on SysTick exception stacking, a `MemManage`/`FaultMemManage` report with zeroed frame fields and no read of the missing frame, the active guard, diagnostics record, self-tests, and unchanged 128-word sentinel below the guard. |
| `qemu-mpu-local-arrays.elf` | Exit 0 | Same boot checks plus `QEMU-MPU-LOCAL-ARRAYS RESULT: PASS` after verifying local byte arrays 8, 16, 32, 64, 128, 192, and 256 bytes each fault in `MemManage` (`DACCVIOL`/`MMARVALID`, `MMFAR` inside the 512-byte guard) with the 128-word sentinel unchanged. |
| `qemu-watchdog.elf` | Exit 0 | Same boot checks plus `QEMU-WATCHDOG RESULT: PASS` on the second boot after verifying the critical task's missed check-in produced a `WatchdogTimeout` report/diagnostics record with the expected task ID, timeout, check-in, and deadline, the keeper task stayed healthy, the reporter wrote the `.uninit` reset marker, and the core reset via `SYSRESETREQ`. |
| `robot_motor.elf` | Exit 0 | Same boot checks plus `ROBOT-MOTOR RESULT: PASS` after verifying the fixed-rate 5-tick control loop, closed-loop progress before the stop, urgent Timer1 execution inside the kernel `BASEPRI` critical section with `BASEPRI` still `0x80`, a single latched emergency stop, zero post-stop commands, and the simulated plant coasting to zero velocity. |
| `qemu-safe-state.elf` | Exit 0 | Same boot checks plus `QEMU-SAFE-STATE RESULT: PASS` after verifying boot-safe zero output and safe-state latching after emergency stop, command timeout, UsageFault, panic, watchdog expiry, and reset across four boots. |
| `qemu-robot.elf` | Exit 0 | Same boot checks plus `QEMU-ROBOT RESULT: PASS` after verifying the deterministic 30-step checksum (`0x3A67_8A06`), distance 505 mm, left position 295, non-zero outputs, and sensor-fault `Fault` with zero outputs. |
| `qemu-blackbox.elf` | Exit 0 | Same boot checks plus `QEMU-BLACKBOX RESULT: PASS` after verifying `.uninit` reset preservation, recorded pre-step safety state, frozen-record rejection, exact replay, changed-gain first difference at index 0, and dump formatting. |
| `nano-rx.elf` | Product run; exits 0 on `shutdown` | Short boot checks (`NANO-RX 1.1.0 (2026)`, `Boot self-tests: 12 passed, 0 failed`, `NANO-RX READY`, prompt, no per-test `[PASS]` lines), then `tasks` immediately after boot and after reboot followed by `uptime`; fail if any of the seven percentages exceeds 100% or task plus idle ticks exceed uptime. Serial-driven replies for backspace-edited `help`, `version`, `errors` (0 kernel errors, 0 dropped/overrun), `demo` usage, `events`/`event set|clear|wait` (including a timeout), `timers`/`timer start` one-shot and periodic/`timer stop`, `watchdog register|status|kick|unregister`, `blackbox` dump, `blackbox clear`, `bogus` (unknown), and an 80-character line (too long). A long run wraps the 64-record ring, saves `target\qemu-long-run-dump.txt`, and must replay with all 64 records matching. `demo start` must be acknowledged; polling `demo status` must show running, nonzero produced/consumed, and a checksum; `demo stop` then status must show stopped with nonzero counters. `reboot` must return to a fresh banner and prompt with the black box still unfrozen; `shutdown` must exit QEMU with status 0. Echo stops at 64 bytes; excess characters are not echoed. After the product run the harness executes `tools/blackbox_demo.ps1` (saving `target\qemu-demo-dump.txt`), replays that real dump requiring every record to match, and requires `BLACKBOX DEMO: PASS`. |

The harness starts `nano-rx` with stdin/stdout pipes, sends commands one
byte at a time with a short delay (QEMU's Windows stdio backend can drop input
while the UART receive buffer is full), and waits for each reply up to the
overall timeout. Unlike the earlier shell image, the product image terminates
QEMU through `shutdown` and semihosting, so a passing run ends with exit code 0
rather than a harness kill.

**Current status:** QEMU is not installed in this environment, so the harness
has been run only through its missing-executable paths (default `target/firmware`,
an explicit copied `-FirmwareDir` with `-LogPath`, `-SkipBuild`, and the
`-NoBuild` alias); each writes a log with
`overall: NOT RUN (QEMU executable not found)` and exits with an error, and the
copied-directory and no-build paths record `skip build: True` without
building. The script syntax is checked and its long-run/demo `nano-replay`
checks are structurally present, but it has not run any image or replay. Final static flash/RAM/stack measurements for all 23 images are
in [MEMORY.md](../MEMORY.md) and [BENCHMARKS.md](../BENCHMARKS.md); they are
host-side ELF measurements with no runtime or real-time claim. The user
reported that an external QEMU 8.2.2 run on the
previous stage (commit `d4fe6db`) passed all ten exit-based images then present
(`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`,
`qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`,
`qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and `qemu-capi`) three runs
each. That run predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0, including the
BASEPRI priority model, ABI v2/v3/v4/v5, events/timeouts, software timers/task
exit, MPU guards, watchdog reset, robot motor demo, safe state, simulated robot,
black box, async executor, and shell commands. The current v1.1.0 images are
**NOT RUN** here or externally. See
[DEVELOPMENT.md](../DEVELOPMENT.md#qemu-regression) for the exact command, flags,
and expected output.
