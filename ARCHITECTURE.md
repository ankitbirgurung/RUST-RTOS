# NANO-RX Architecture (v1.1.0)

## Purpose and scope

NANO-RX is a minimal `#![no_std]` RTOS. The repository contains one firmware
target built for the QEMU **MPS2 AN386** machine (an Arm Cortex-M4 board model,
not an x86 386), with twenty-three images from the `firmware` package:
`nano-rx` (product image: interrupt-driven UART shell, task/CPU diagnostics,
producer/consumer demo, reboot, and shutdown),
`qemu-preempt-priority` (fixed-priority preemption test),
`qemu-preempt-mutex` (blocking mutex priority-inheritance test),
`qemu-preempt-queue` (blocking queue and ISR-safe send test),
`qemu-preempt-isr-sleep` (ISR send preserves a recorded sleep test),
`qemu-preempt-sleep` (preemptive sleep/wake and idle-WFI test),
`qemu-preempt-slice` (SysTick time-slicing test), `qemu-preempt-yield`
(preemptive yield/register test), `qemu-preempt-overflow` (stack-overflow
canary-detection test), `qemu-capi` (C ABI tasks using every `nano_rx_*`
function), `qemu-irq-priority` (urgent vs kernel-aware interrupt priority
behavior), `qemu-async-exec` (no-heap async executor with Timer0 interrupt
wake-ups), `qemu-events-timeouts` (event flags and bounded event/queue/mutex
waits with Timer0 event set/clear), `qemu-timers-exit` (one-shot/periodic
software timers and task exit with safe slot reuse), `qemu-mpu-guard` (per-task
MPU stack-guard switching and `MemManage` fault before corruption),
`qemu-mpu-recursion` (real recursive stack growth, `MSTKERR` exception-stacking
fault, and unchanged memory below the guard),
`qemu-mpu-local-arrays` (local byte arrays 8-256 bytes each hit the 512-byte
guard across resets with an unchanged sentinel), `qemu-watchdog` (critical-task
watchdog timeout report and system reset), `robot_motor` (simulated encoder,
fixed-rate control loop, and urgent latched emergency stop), `qemu-safe-state`
(motor safe state at boot and after emergency stop, timeout, fault, panic,
watchdog expiry, and reset), `qemu-robot` (deterministic two-wheeled robot
simulation and sensor-fault safe state), `qemu-blackbox` (persistent black-box
reset preservation, replay, what-if, and dump formatting), and the cooperative
compatibility image `qemu-m3`.
The earlier STM32F446RE examples, hardware crate, and auxiliary test images
were removed.

The kernel, UART shell, C ABI, and v1.1.0 product stages provide:

1. A hardware-independent `kernel` crate with no `unsafe`, no heap, and no
   MCU/PAC dependencies.
2. A separate `cortex-m-arch` crate (`arch/cortex-m`) that owns all Cortex-M
   architecture code: VTOR setup, `BASEPRI` critical sections, priority and
   urgent-context detection, `WFI`, fault capture, panic handling, trampolines,
   and `PendSV`/`SVCall` context switching.
3. A separate `platforms/mps2-an386` crate with its own linker map, vector
   table, UART0, SysTick, Timer0/Timer1, explicit external interrupt priority
   configuration, semihosting exit, and platform self-tests.
4. A preemptive task API as the **main scheduling API**: `PreemptScheduler`
   with fixed task priorities, `cortex_m_arch::preempt` task registration and
   runtime, and an initial stack-frame builder (`kernel::context`). The
   cooperative round-robin `Executor` (`Task`/`Scheduler`/`Executor`) with
   corrected sleep/notification semantics remains supported and unchanged as a
   compatibility path; it receives no new features.
5. Preemptive Cortex-M tasks running on PSP with static per-task stacks,
   fixed per-task priorities (highest ready priority first, equal priorities
   round-robin, idle below every task), `PendSV` context switching, FPU context
   preservation, SysTick time slicing, tick-based sleep, and a built-in idle
   task that runs `WFI` when no task is ready. Every task stack and the idle
   stack is 512-byte aligned and starts with a 512-byte (128-word) no-access
   MPU guard region, followed by a canary word at word 128 and the usable
   stack; the 512-byte guard is large enough to contain a worst-case hardware
   exception frame (up to 108 bytes including alignment padding) and local
   frames up to 256 bytes plus compiler overhead. `PendSV` reprograms the
   active guard for the incoming task (or idle) on every switch, and the MPU
   is enabled before the first task starts. A downward overflow into the guard
   faults in `MemManage` (`DACCVIOL`/`MMARVALID`, `MMFAR` inside the guard)
   before it can corrupt
   memory below the stack. Exception stacking that reaches the guard sets
   `CFSR.MSTKERR` and is reported as `MemManage` without reading the failed
   stacked frame; the fault trampolines pass a raw frame pointer so no invalid
   frame reference is formed. The switch-time canary/bounds check remains as an
   after-the-fact detector for deliberate canary damage, an out-of-bounds saved
   PSP, or a very large local frame that skips over the guard in one
   stack-pointer adjustment, and reports `FaultCode::StackOverflow` with the
   task ID.
6. A blocking preemptive mutex with priority inheritance: owner-only unlock,
   highest-priority waiter handoff, nested locking of up to four distinct
   mutexes per task with transitive priority inheritance through the ownership
   chain, and errors for recursive locking, exceeding the nesting limit,
   non-owner unlock, interrupt-context use, and urgent-context use.
7. A fixed-capacity preemptive message queue with blocking send/receive and a
   non-blocking send that is safe from a kernel-aware interrupt; all scheduler
   access (thread, kernel-aware interrupt, and PendSV) is serialized with a
   kernel-aware `BASEPRI` critical section that never masks urgent interrupts.
8. Structured diagnostics, a non-destructive self-test framework with 12
   kernel/platform cases, and structured `[FAULT]`/`[STACK OVERFLOW]`/`[PANIC]`
   reporting with semihosting exit.
9. Safe read-only task inspection: `preempt::spawn` fills each task stack with
   `STACK_FILL_PATTERN`, and `preempt::task_count`/`preempt::task_info` report
   ID, state, base/effective priority, per-task CPU ticks, and fill-pattern peak
   stack use without mutating scheduler state. The Cortex-M `PendSV` path
   attributes elapsed ticks to the outgoing task or to idle, rejects backwards
   or wrapped deltas, and `preempt::idle_cpu_ticks()` exposes idle ticks. The
   MPS2 `timer::init` resets both the platform tick counter and the kernel tick
   baseline through `preempt::reset_tick()`, so restarting the timer before the
   scheduler starts cannot leave stale boot self-test ticks in the accounting
   baseline.
10. An interrupt-driven UART0 receive path and a no-heap product shell:
    the `UART0RX` handler queues bytes with `Queue::send_from_isr` and counts
    drops/overruns; the shell task blocks on that queue and serves `help`,
    `version`, `uptime`, `tasks` (per-task and idle CPU usage), `errors`,
    `demo start|stop|status`, `events`/`event set|clear|wait|status`,
    `timers`/`timer start|stop`, `watchdog`/`watchdog register|kick|unregister`,
    `blackbox`/`blackbox dump`/`blackbox clear`/`blackbox demo`, `reboot`, and
    `shutdown`. Echo stops once the
    64-byte line buffer is full; excess bytes are counted but not echoed, and
    backspace discards excess bytes before erasing visible text. The product
    image prints a compact boot banner, runs the 12 boot self-tests silently,
    and prints one summary line before `NANO-RX READY` and the prompt.
11. A versioned C ABI (`capi` crate, library `nano_rx_capi`, public header
    `include/nano_rx.h`, `NANO_RX_ABI_VERSION = 5`): thirty `extern "C"`
    functions covering task creation/start/exit, sleep/yield, mutex/queue
    operations and bounded timeouts, event groups, one-shot/periodic software
    timers, and critical-task watchdog registration. Every function returns an
    `int32_t` status, validates NULL/misaligned pointers and stack/entry
    arguments, rejects disallowed interrupt-context calls (distinguishing
    kernel-aware `NANO_RX_ERR_INTERRUPT_CONTEXT` from urgent
    `NANO_RX_ERR_URGENT_CONTEXT`), and never lets a Rust panic cross into C. A
    C11 `_Static_assert` probe checks C object layouts against Rust at build
    time. `qemu-capi` runs five tasks (including one on the 208-word minimum
    stack: a 128-word MPU guard plus 80 usable words, one short-lived task that
    exits through `nano_rx_task_exit`, and one mutex holder) plus kernel-aware
    Timer0 and urgent Timer1 hooks written in C that call every ABI function
    and check that yield and sleep are rejected before the scheduler starts.
12. Explicit interrupt priority levels: `urgent` (priority `0x40` on MPS2,
    Timer1) is never masked by kernel critical sections and must not call
    kernel functions; `kernel-aware` (`0x80`, SysTick/UART0/Timer0) is masked
    by `BASEPRI` and may call non-blocking `*_from_isr` APIs. Core faults and
    `SVCall` run at `0x00`, `PendSV` at `0xFF`. Kernel calls from urgent
    context return errors in Rust and C.
13. A critical-task software watchdog (`kernel::watchdog`): up to eight fixed
    entries store a task ID, timeout, last check-in, and deadline using
    wraparound-safe tick comparisons. The Cortex-M runtime evaluates the table
    from the SysTick tick hook, records `FaultCode::WatchdogTimeout` /
    `ErrorCode::WatchdogTimeout`, reports `[WATCHDOG]`, and resets the core via
    `SYSRESETREQ` by default; task exit and slot reuse clear stale entries.
14. A small no-heap Rust async executor (`kernel::async_exec`): a fixed
    capacity `AsyncExecutor<'a, N>` holds pinned futures and their `Waker`s, and
    polls only newly registered or woken tasks using an atomic `WakeSet`
    bitmask. When all futures are pending it returns `PollOutcome::Pending`;
    the preemptive task blocks in `preempt::wait_async_wake()` (a one-message
    queue receive) so the idle task runs `WFI` instead of busy-polling. The
    Cortex-M `AsyncWakerData` static descriptor supplies the heap-free `Waker`
    that marks the wake bit and signals the executor task from thread context
    or a kernel-aware interrupt. The kernel remains `#![forbid(unsafe_code)]`;
    the raw `Waker` vtable boundary is confined to `arch/cortex-m/src/waker.rs`.
15. A hardware-independent motor-control demo module (`kernel::motor`): a
    deterministic integer simulated motor/encoder plant, a saturating
    proportional controller with a latched emergency stop, and a fixed-rate
    tick-deadline loop helper. The `robot_motor` image runs a fixed-rate
    closed-loop control task and pends urgent Timer1 from inside a kernel
    `BASEPRI` critical section as an emergency-stop button; the urgent handler
    calls no kernel code and only stops/clears Timer1, records `BASEPRI`, and
    sets static atomics. The control task latches the stop, commands zero
    output, and verifies the simulated plant coasts to rest.
16. Motor safe-state supervision (`kernel::safety`): a hardware-independent
    `SafeState` latches `Boot`, `EmergencyStop`, `Fault`, `Panic`,
    `WatchdogExpiry`, `Reset`, or `CommandTimeout`, gates every motor command
    to zero while latched, only arms from `Boot`, and only clears
    operator-recoverable `EmergencyStop`/`CommandTimeout` latches. Cortex-M
    fatal paths, watchdog expiry, and reset call an installed safe-state hook
    before reporting/resetting. `qemu-safe-state` exercises all reasons across
    four boots via `.uninit` stage/reason words.
17. Simulated two-wheeled robot (`kernel::robot`): motor, encoder, and
    distance-sensor driver traits with deterministic simulated implementations,
    a two-wheel plant, and an integer `RobotController` shared by target and
    host (default target 500 mm, gain 2, damping 1, balance 1, timeout 25
    ticks, max command 1000). The product image runs a robot task every 5 ticks;
    sensor faults and command timeouts latch the safe state. `qemu-robot`
    verifies a deterministic 30-step checksum (`0x3A67_8A06`, distance 505 mm,
    left position 295).
18. Persistent robot black box (`kernel::blackbox` and `kernel::replay`): a
    fixed `BlackBox<N>` ring with a CRC-32-protected header (52 bytes) and
    record stream (52 bytes per record), `.uninit` reset preservation through
    `init`, and failure-only freezing that preserves evidence and rejects
    further pushes. Each record stores the controller safety state immediately
    before the step (armed flag, latched reason, last command tick) so replay
    can be seeded from the oldest surviving record after the ring wraps. Boot
    and normal reset keep the motors gated without freezing the recorder. The
    product image uses `BlackBox<64>` (3,380 bytes) plus a 4-byte demo stage
    word in `.uninit`, records the robot every 5 ticks, and freezes on failure
    through the safe-state hook; `blackbox clear` clears records and a latched
    failure and restarts the robot task. `qemu-blackbox` records eight normal
    steps plus a sensor-fault step into a capacity-16 box (888 bytes `.uninit`)
    and verifies reset preservation, recorded pre-step state, exact replay,
    changed-gain first difference at index 0, and dump formatting.
19. Shell dump, host replay, what-if, and one-command demo: `blackbox`/`blackbox
    dump` print the stable `BLACKBOX v2` text dump; `blackbox clear` clears
    records and a latched failure so the robot runs and records again;
    `blackbox demo` drives with changing nonzero outputs, injects a sensor
    failure, freezes the box as `SensorFailure`, crashes/resets, and dumps
    automatically after reboot. The host `nano-replay` CLI (`tools/replay`)
    verifies both header and record CRC-32 checksums, rejects altered dumps,
    accepts a dump embedded in a full terminal transcript, prints the timeline,
    replays recorded inputs through the shared controller from the oldest
    record's pre-step safety state and requires every decision to match, and
    runs what-if mode with overridden settings (`--gain`, etc.) reporting the
    first differing decision without predicting subsequent motion.
    `tools/blackbox_demo.ps1` runs the full driving/failure, reboot, dump, and
    replay sequence in one command.

v1.1.0 does **not** include priority aging, recursive mutex ownership,
notification-based preemptive blocking, SMP, dynamic allocation, filesystems,
networking, a bootloader, or a general-purpose motor-control framework beyond
the simulated robot demonstration. MPU protection is limited to one
512-byte stack-guard region per running task; tasks are not otherwise isolated
from each other or from kernel memory. The black box is a fixed 64-step ring in
persistent RAM; it does not survive power loss, boot and normal reset do not
freeze it, and after a failure it rejects new records until `blackbox clear` or
a fresh run.

**Verification status:** host tests (180: 131 kernel unit + 7 replay unit + 42
integration), formatting, host clippy, target clippy, target compilation,
host-side image verification, the C ABI layout checks, packaging checks, and
the final static flash/RAM/stack measurements for all 23 images pass. The
v1.1.0 images have
**not** been executed in QEMU in this environment because
`qemu-system-arm` is not installed. The measurement tables in `MEMORY.md` and
`BENCHMARKS.md` are static ELF measurements and make no runtime or real-time
claim. Separately, the user reported that an external QEMU 8.2.2 run on the
prior stage (commit `d4fe6db`) passed all ten exit-based images then present
(`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`,
`qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`,
`qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and `qemu-capi`) three runs
each. That run predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0, including the BASEPRI priority
model, ABI v2/v3/v4/v5, events/timeouts, software timers/task exit, MPU guards,
watchdog reset, robot motor demo, safe state, simulated robot, persistent black
box, async executor, and shell commands; the current v1.1.0 images are
**NOT RUN** here or externally.

## Layers

| Layer | Crate / module | Hardware-independent? | Responsibility |
| --- | --- | --- | --- |
| Kernel core | `kernel::{preempt, mutex, queue, event, timer, stack, shell, context, task, time, platform, notification, scheduler, executor, async_exec, watchdog, motor, safety, robot, blackbox, replay, diag, selftest}` | Yes | Main preemptive scheduler state (`PreemptScheduler`) with fixed priorities, blocking mutex handoff/priority inheritance, fixed-size queue blocking/wakeups, latched event groups, and fixed-slot software timers; `ExecutionContext::Urgent` rejection for mutex/queue/event operations; read-only task snapshots with per-task CPU ticks and fill-pattern stack high-water marks; stack bounds/canary checks, MPU guard geometry, and initial frame layout; fixed-buffer shell line editor/parser for all product commands; compatibility cooperative executor with round-robin scheduling, notifications, sleep/wake; no-heap fixed-capacity async executor (`AsyncExecutor`, `WakeSet`, `PollOutcome`) that polls only newly registered or woken tasks; fixed-capacity critical-task watchdog registry with wraparound-safe deadlines; simulated motor/encoder plant, saturating controller with latched emergency stop, and fixed-rate loop helper; safe-state supervisor; deterministic two-wheeled robot/drivers/controller; checksummed persistent black-box ring, dump writer, and replay/what-if logic; diagnostics; self-tests. |
| Cortex-M architecture | `cortex_m_arch::{boot, interrupt, idle, context, mpu, preempt, waker, fault}` in `arch/cortex-m` | No (bare-metal ARM only) | VTOR setup, explicit core exception priorities, kernel-aware `BASEPRI` critical sections (`0x80`), urgent-context detection via IPSR and active exception priority, `WFI`, `PendSV`/`SVCall` switching, main preemptive task runtime (`spawn`/`start`/`sleep`/`yield_now`/`on_tick`, `Mutex`, `Queue`, task snapshots, per-task/idle CPU tick accounting, idle task, stack checks), MPU region-0 stack-guard configuration/enable on task start and every switch, critical-task watchdog registration/check-in and tick-hook polling with `[WATCHDOG]` reporting and system reset, heap-free static `Waker` descriptors (`AsyncWakerData`) and the one-message async wake channel (`signal_async_wake`/`wait_async_wake`), urgent-context errors and neutral read-only accessors, system reset, fault/panic capture, panic handler, trampolines. |
| MPS2 platform | `mps2_an386::{uart, timer, timer0, timer1, semihosting, selftest, ...}` in `platforms/mps2-an386` | No | Linker map, vector table, explicit external interrupt priorities (`UART0RX`/`UART0TX`/`Timer0` `0x80`, `Timer1` `0x40`), UART0 (polled TX plus RX interrupt primitives, kernel-aware console masking), SysTick (whose `init` also resets the preemptive kernel tick baseline), Timer0 and Timer1 drivers, semihosting, platform self-tests. |
| C ABI | `capi` (`nano_rx_capi`; `src/lib.rs`, `src/layout.rs`, `build.rs`), public header `include/nano_rx.h` | No (bare-metal ARM only) | Thirty `extern "C"` functions for task create/start/exit, sleep/yield, mutex/queue operations and bounded timeouts, events, software timers, and watchdog registration, with status codes, pointer/stack/entry validation (512-byte stack alignment and 208-word minimum including the 128-word MPU guard), kernel-aware and urgent interrupt-context rejection, compile-time layout asserts for mutex/queue/event/timer storage and watchdog snapshots, and a build-time Arm GCC C11 layout probe. ABI version 4 added timeout, event, timer, task-exit, and watchdog functions and the `NANO_RX_ERR_*` statuses `-15..-19`; version 5 raised the minimum stack to 208 words and stack alignment to 512 bytes. |
| Firmware | `firmware/` (`qemu_m3`; binaries `nano-rx`, `robot_motor`, `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, `qemu-preempt-sleep`, `qemu-preempt-slice`, `qemu-preempt-yield`, `qemu-preempt-overflow`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`, `qemu-events-timeouts`, `qemu-timers-exit`, `qemu-mpu-guard`, `qemu-mpu-recursion`, `qemu-mpu-local-arrays`, `qemu-watchdog`, `qemu-safe-state`, `qemu-robot`, `qemu-blackbox`, and compatibility image `qemu-m3`) | No | Boot preparation, compact product boot and silent self-test path, full self-test reporting for regression/demo images, interrupt-driven UART0 RX queue and counters, product shell with CPU accounting, producer/consumer queue+mutex demo, event/timer/watchdog/blackbox commands, robot task with persistent black box, reboot, and shutdown, preemptive fixed-priority/mutex/queue/ISR-sleep/sleep/time-slice/yield/overflow scenarios, C ABI demo tasks with kernel-aware Timer0 and urgent Timer1 hooks in `firmware/csrc/qemu_capi_demo.c`, urgent/kernel-aware Timer1/Timer0 priority scenario, no-heap async executor scenario with Timer0 interrupt wake-ups, event/timeout scenario with Timer0 event set/clear, software-timer/task-exit slot-reuse scenario, MPU stack-guard switching and `MemManage` fault scenario, real-recursion `MSTKERR` exception-stacking guard scenario with below-guard sentinel checks, local-array guard scenario across resets, critical-task watchdog timeout/report/system-reset scenario, simulated-encoder fixed-rate motor-control demo with urgent latched emergency stop, safe-state scenario across four boots, deterministic robot simulation scenario, persistent black-box reset/replay/what-if scenario, register probes, final checks and exit; cooperative compatibility scenario in `qemu-m3`. |

Separation rules:

- `kernel` compiles with `#![forbid(unsafe_code)]` and has no `cortex-m`,
  `cortex-m-rt`, STM32 PAC, or MPS2 register dependencies. It reaches hardware
  only through `Platform`, `Clock`, and `core::fmt::Write`.
- `cortex-m-arch` is compiled only for `target_arch = "arm"` and
  `target_os = "none"`. It contains no board peripheral addresses.
- `mps2-an386` is compiled only for bare-metal ARM. It defines the MPS2 memory
  map, 48-entry vector table, CMSDK UART0/Timer0/Timer1, SysTick timebase,
  explicit external interrupt priorities, and semihosting exit.
- `capi` is compiled only for bare-metal ARM; on the host it is an empty crate.
  It depends on `cortex-m-arch` and `kernel` but contains no board peripheral
  addresses. `kernel` remains `#![forbid(unsafe_code)]`; all `unsafe` in the ABI
  boundary is in `capi` and is confined to validated pointer conversions and
  `extern "C"` calls.
- `firmware` contains only the twenty-three QEMU images described here. There are no
  other firmware binaries. `firmware/build.rs` compiles `csrc/
  qemu_capi_demo.c` with the Arm GNU Toolchain using the same Cortex-M4
  hard-float ABI as Rust and archives it; without `--whole-archive` the linker
  pulls the C object only into images that reference the C demo entry point.

## Main API: preemptive scheduler

The preemptive scheduler is the main task API of NANO-RX. Firmware builds
tasks as plain `extern "C" fn(u32) -> !` functions with static stacks and uses
`cortex_m_arch::preempt`:

```rust
use cortex_m_arch::preempt;

#[repr(align(128))]
struct Stack([u32; 1024]);
static mut WORKER: Stack = Stack([0; 1024]);

extern "C" fn worker(_arg: u32) -> ! {
    loop {
        preempt::sleep(10);
    }
}

// In main, after timer::init():
// SAFETY: this image runs once and borrows the static stack exactly once.
let stack = unsafe { &mut *core::ptr::addr_of_mut!(WORKER.0) };
preempt::spawn(stack, worker, 7, 2).expect("spawn worker");
preempt::start();
```

| API | Purpose |
| --- | --- |
| `preempt::spawn(stack, entry, arg, priority)` | Reserve the first 128 words of the stack as a no-access MPU guard, fill the remaining usable stack with `STACK_FILL_PATTERN`, write the canary at word 128 and build the initial frame, and register a task on a `&'static mut [u32]` stack (at least 208 words, base 512-byte aligned) with a fixed `u8` priority; the usable stack top is rounded down to 8 bytes before the frame is written, so odd-word stacks leave at most one alignment word unused at the top. Larger priorities run first, equal priorities rotate round-robin, priority 0 still runs ahead of idle. Returns `SpawnError::UrgentContext` from an urgent handler before touching the stack. |
| `preempt::start()` / `preempt::try_start()` | Initialize the idle stack (with its own MPU guard), select the highest-priority ready task, enable the MPU with that task's guard, and enter it through `SVCall`; `start` panics on failure, while `try_start` returns `StartError::NoReadyTask`, `StartError::InvalidIdleStack`, or `StartError::UrgentContext` without entering a task. `try_start` holds the kernel-aware `BASEPRI` critical section (`0x80`, or a stronger pre-existing mask) across selection and the start-first-task assembly; the assembly never raises `PRIMASK`, ensures `BASEPRI >= 0x80`, clears `PRIMASK` with `cpsie i` (required because `svc 0` with `PRIMASK` set escalates to `HardFault`), and executes `svc 0`. `SVCall` clears `BASEPRI` before returning to the first task, while urgent interrupts remain enabled throughout. |
| `preempt::yield_now()` / `preempt::sleep(ticks)` | Return `Result<(), TaskContextError>`. With a running task, pend `PendSV` to yield or sleep for `ticks` (clamped to `MAX_SLEEP_TICKS`; zero acts as yield). Before the scheduler has selected a task (including all calls before `start`/`try_start`), return `Err(TaskContextError::NoRunningTask)` without pending `PendSV` or changing the pending action. From urgent context return `Err(TaskContextError::UrgentContext)` without touching kernel state. |
| `preempt::on_tick(now)` | Single SysTick hook: record the tick for deadlines/`preempt::now()` and pend `PendSV`; ticks before the first task starts only record the tick. Returns `Result<(), TaskContextError>`; from urgent context returns `Err(TaskContextError::UrgentContext)` without recording the tick or pending `PendSV`. |
| `preempt::reset_tick()` | Reset the recorded kernel tick and CPU-accounting baseline to zero; called by platform timer initialization before the scheduler starts so restarted timer ticks and kernel ticks stay synchronized. Returns `Result<(), TaskContextError>`; from urgent context returns `Err(TaskContextError::UrgentContext)` without touching state. |
| `preempt::Mutex` | Blocking mutex with priority inheritance and owner-only unlock; a task may hold up to `MAX_NESTED_MUTEXES` (4) distinct mutexes nested, with inheritance propagating through the ownership chain. Recursive lock, exceeding the nesting limit, non-owner unlock, and kernel-aware interrupt-context operations return `MutexError` values; urgent context returns `MutexError::UrgentContext` without changing state. |
| `preempt::Queue<CAP>` | Fixed-capacity `u32` message queue: blocking `send`/`receive`, bounded `send_timeout`/`receive_timeout` returning `QueueError::Timeout` and removing the timed-out waiter, non-blocking ISR-safe `send_from_isr`/`try_send` (`QueueError::Full` when full); blocking calls from kernel-aware interrupt context return `QueueError::InterruptContext`, and all queue calls from urgent context return `QueueError::UrgentContext`. |
| `preempt::Mutex::lock_timeout(ticks)` | Bounded lock wait; returns `MutexError::Timeout` after removing the waiter and undoing priority inheritance, while a handoff before the deadline still acquires ownership. |
| `preempt::Event` | Latched 32-bit event flag group over `kernel::EventState`: `set`/`clear` are non-blocking and safe from thread or kernel-aware interrupt context (urgent returns `EventError::UrgentContext`); `wait(mask, Any|All)` and `wait_timeout(mask, Any|All, ticks)` block task context, wake all satisfied waiters on `set`, and return `EventError::Timeout` with waiter cleanup. |
| `preempt::now()`, `preempt::idle_switches()` | Latest recorded tick and count of entries into the built-in idle `WFI` task; `idle_switches`/`idle_cpu_ticks` return `0` from urgent context without borrowing the runtime. |
| `preempt::task_count()`, `preempt::task_info(TaskId)` | Safe read-only task snapshots: ID, state, base/effective priority, and peak stack words/bytes scanned from the fill pattern; never mutates the scheduler or task stack. In urgent context they return neutral values (`0`/`None`) without borrowing the runtime. |
| `preempt::signal_async_wake()` / `preempt::wait_async_wake()` | One-message coalescing async wake channel. `signal_async_wake` is a non-blocking `Queue<1>::try_send` safe from thread context and kernel-aware interrupt handlers (urgent context returns `QueueError::UrgentContext`); `wait_async_wake` blocks the calling preemptive task on a queue receive so idle runs `WFI` until a wake arrives. |
| `preempt::in_interrupt()`, `preempt::in_urgent_interrupt()` | Read IPSR to report Handler mode and whether the active exception's priority is numerically lower (higher urgency) than `BASEPRI_THRESHOLD` (`0x80`). |
| `kernel::shell::{LineEditor, parse_command}` | Hardware-independent, no-heap line editor (echo, backspace, CR/LF/CRLF, 64-byte limit) and parser for `help`, `uptime`, `tasks`, `errors`, `demo`, `events`/`event`, `timers`/`timer`, and `watchdog`. |

### Interrupt priority levels and critical sections

Every interrupt priority in use is set explicitly at boot:

| Interrupt / exception | Priority | Class | Rules |
| --- | ---: | --- | --- |
| Configurable faults, `DebugMonitor` | `0x00` (`PRIORITY_FAULT`) | Higher than urgent | Fatal reporting paths. |
| `SVCall` | `0x00` (`PRIORITY_SVCALL`) | Higher than urgent | Only performs the start transition; clears `BASEPRI` on return to the first task. |
| `Timer1` | `0x40` (`PRIORITY_URGENT`) | **Urgent** | Never masked by the preemptive kernel's `BASEPRI` critical sections. Must not call kernel functions, touch scheduler state, or write to the console; must do its own urgent work only. Kernel entry points reject urgent context with `UrgentContext`/`NANO_RX_ERR_URGENT_CONTEXT`. |
| `SysTick`, `UART0RX`, `UART0TX`, `Timer0` | `0x80` (`PRIORITY_KERNEL_AWARE`) | **Kernel-aware** | Masked by `BASEPRI = 0x80` critical sections. May call only non-blocking `*_from_isr` kernel APIs (and `on_tick` from SysTick); blocking calls return `InterruptContext`. |
| `PendSV` | `0xFF` (`PRIORITY_PENDSV`) | Lowest | Context switches run after all interrupt work; masked by `BASEPRI` during critical sections. |

The preemptive runtime serializes all shared scheduler state (thread context,
kernel-aware interrupt queue sends, `PendSV`, CPU accounting, and task
snapshots) with `cortex_m_arch::interrupt::critical_section`, which raises
`BASEPRI` to `BASEPRI_THRESHOLD = 0x80` and restores the previous value on
drop, followed by an `ISB` so the restored mask takes effect before the caller
continues. The guard is nested-safe: it never weakens an already stronger mask
(`BASEPRI` nonzero and `<= 0x80`), and `KernelCriticalSection::keep_masked()`
hands the mask to the start-first-task assembly. Because urgent interrupts
(`0x40`) remain enabled during these sections, urgent handlers must not enter
the runtime; every fallible entry point checks `in_urgent_interrupt()` before
taking the runtime lock, and `with_runtime` has a debug assertion guarding the
same invariant. `PendSV` reads the tick and consumes the pending action inside
the same `BASEPRI` critical section.

The built-in preemptive idle task executes `WFI` in Thread mode with `BASEPRI`
restored to `0` (the `SVCall`/`PendSV` return path leaves no critical section
held), so any enabled interrupt (SysTick, kernel-aware, or urgent) wakes it.
The cooperative compatibility executor's `CortexMPlatform` intentionally keeps
its original `PRIMASK` critical section and `WFI`-with-`PRIMASK` idle path
unchanged; its platform self-tests still exercise `PRIMASK`. The preemptive
kernel does not use `PRIMASK` for critical sections. `uart::with_console` uses
the kernel-aware `BASEPRI` critical section so urgent interrupts are not
delayed by console formatting while task output still cannot interleave.

## C ABI (`capi` and `include/nano_rx.h`)

The `capi` crate exports a versioned (`NANO_RX_ABI_VERSION = 5`) C ABI with
library name `nano_rx_capi`, compiled only for `target_arch = "arm"` and
`target_os = "none"`. `include/nano_rx.h` is the public contract; it documents
storage/lifetime rules, stack size/alignment, status codes, the urgent and
kernel-aware priority levels, and which calls are allowed from interrupt
handlers. ABI version 5 raises the minimum task stack to
`NANO_RX_MIN_STACK_WORDS = 208` (128-word guard + 80 usable words) and requires
`NANO_RX_STACK_ALIGNMENT = 512`; version 4 added task exit, bounded
mutex/queue/event waits, latched event groups, one-shot/periodic software
timers, and critical-task watchdog registration; it returns
`NANO_RX_ERR_TIMEOUT` (`-15`),
`NANO_RX_ERR_ALREADY_REGISTERED` (`-16`), `NANO_RX_ERR_NOT_FOUND` (`-17`),
`NANO_RX_ERR_INVALID_TIMER` (`-18`), and `NANO_RX_ERR_HOLDS_MUTEX` (`-19`).

| ABI symbol | Behavior |
| --- | --- |
| `uint32_t nano_rx_abi_version(void)` | Returns `NANO_RX_ABI_VERSION`; callable from Thread or Handler mode, including urgent interrupts. |
| `nano_rx_status_t nano_rx_task_create(entry, stack, stack_words, arg, priority, out_id)` | Thread mode only. Rejects urgent/kernel-aware interrupt context. Validates non-NULL entry/stack/out_id, 512-byte stack alignment, 4-byte `out_id` alignment, at least `NANO_RX_MIN_STACK_WORDS` (208) words, byte count `<= INT32_MAX`, no address wrap, and an odd (Thumb) entry address; maps `SpawnError` to `NANO_RX_ERR_FULL`/`INVALID_STACK`/`URGENT_CONTEXT`. |
| `nano_rx_status_t nano_rx_start(void)` | Thread mode only. Calls `preempt::try_start()`; returns `NANO_RX_ERR_NO_READY_TASK` when no task exists, `NANO_RX_ERR_INTERNAL` for an invalid idle stack, and does not return on success. |
| `nano_rx_status_t nano_rx_task_exit(void)` | Task context only. On success never returns and releases the scheduler slot for reuse; returns `NANO_RX_ERR_HOLDS_MUTEX` if the task still owns a mutex, `INVALID_TASK` with no running task, or the interrupt/urgent context error. |
| `nano_rx_status_t nano_rx_sleep(uint32_t ticks)` / `nano_rx_yield(void)` | Thread mode only; reject interrupt context and return `NANO_RX_ERR_INVALID_TASK` before the scheduler has selected a running task (without pending PendSV). Otherwise record the action and pend `PendSV`, returning `NANO_RX_OK`. |
| `nano_rx_status_t nano_rx_mutex_init(mutex)` / `nano_rx_queue_init(queue)` / `nano_rx_event_init(event)` / `nano_rx_timer_init(timer)` | Thread mode only. Reject interrupt context, validate NULL/alignment, and initialize caller-owned opaque storage with `ptr::write`. |
| `nano_rx_status_t nano_rx_mutex_lock(mutex)` / `nano_rx_mutex_lock_timeout(mutex, ticks)` / `nano_rx_mutex_unlock(mutex)` | Reject interrupt context, validate NULL/alignment, then call `Mutex::lock`/`lock_timeout`/`unlock`. The timeout variant returns `NANO_RX_ERR_TIMEOUT` after removing the waiter and unwinding priority inheritance. |
| `nano_rx_status_t nano_rx_queue_send(queue, value)` / `nano_rx_queue_send_timeout(queue, value, ticks)` / `nano_rx_queue_receive(queue, out_value)` / `nano_rx_queue_receive_timeout(queue, out_value, ticks)` | Reject interrupt context, validate queue/out-pointer NULL and alignment, then call blocking `Queue` operations; bounded variants return `NANO_RX_ERR_TIMEOUT`. |
| `nano_rx_status_t nano_rx_queue_send_from_isr(queue, value)` | Returns `NANO_RX_ERR_URGENT_CONTEXT` from an urgent handler without touching state. Otherwise validates NULL/alignment and calls non-blocking `Queue::send_from_isr`; safe from Thread or kernel-aware Handler mode; returns `NANO_RX_ERR_FULL` when full. |
| `nano_rx_status_t nano_rx_event_set(event, mask)` / `nano_rx_event_clear(event, mask)` | Non-blocking; safe from Thread or kernel-aware Handler mode. Reject urgent context, validate pointer/alignment, and return `NANO_RX_ERR_INVALID_ARGUMENT` for a zero mask. `set` wakes every satisfied waiter. |
| `nano_rx_status_t nano_rx_event_wait(event, mask, mode, out_bits)` / `nano_rx_event_wait_timeout(event, mask, mode, ticks, out_bits)` | Task context only. `mode` is `NANO_RX_EVENT_ANY` or `NANO_RX_EVENT_ALL`; `out_bits` must be non-NULL and 4-byte aligned. The bounded variant returns `NANO_RX_ERR_TIMEOUT` after waiter cleanup. |
| `nano_rx_status_t nano_rx_timer_start_one_shot(timer, ticks, callback)` / `nano_rx_timer_start_periodic(timer, ticks, callback)` / `nano_rx_timer_stop(timer)` / `nano_rx_timer_is_active(timer, out_active)` | Thread mode only. Validate pointer/alignment and non-NULL callback; `ticks == 0` returns `NANO_RX_ERR_INVALID_ARGUMENT`, an unbound/invalid handle returns `NANO_RX_ERR_INVALID_TIMER`, and a full timer table returns `NANO_RX_ERR_FULL`. Callbacks run inside the kernel runtime lock and must not call ABI functions. |
| `nano_rx_status_t nano_rx_watchdog_register(timeout_ticks)` / `nano_rx_watchdog_kick(void)` / `nano_rx_watchdog_unregister(void)` / `nano_rx_watchdog_info(task_id, out_info)` | Register/unregister/info are thread-only; `kick` is also safe from kernel-aware Handler mode and rejects urgent context. Register validates non-zero timeout in the wraparound-safe range and returns `ALREADY_REGISTERED`/`FULL`; missing entries return `NOT_FOUND`. `out_info` must be non-NULL and 4-byte aligned. |

Storage and layout:

- `nano_rx_mutex_t` is `uint32_t[2]` (8 bytes, align 4), `nano_rx_queue_t` is
  `uint32_t[13]` (52 bytes, align 4, capacity 8), `nano_rx_event_t` is
  `uint32_t[2]` (8 bytes, align 4), and `nano_rx_timer_t` is `uint32_t[1]`
  (4 bytes, align 4). `nano_rx_watchdog_info_t` is 16 bytes (align 4).
  `capi/src/lib.rs` asserts with `const` checks that the opaque C storage has
  exactly the size and alignment of `cortex_m_arch::preempt::Mutex`,
  `Queue<8>`, `Event`, and `Timer`, and that scalar/pointer types match
  `layout.rs`. The C header carries its own C11 `_Static_assert` block.
- `capi/build.rs` includes `src/layout.rs` as a module and generates a C11
  source that `_Static_assert`s every header constant, status value, and type
  size/alignment against those Rust constants; it compiles that probe with
  `arm-none-eabi-gcc` (`-std=c11 -mcpu=cortex-m4 -mthumb -mfloat-abi=hard
  -mfpu=fpv4-sp-d16 -fsyntax-only`) for bare-metal ARM targets. The probe fails
  the build if the header and Rust layout drift apart.
- All ABI functions validate raw pointers before dereferencing and return a
  status instead of panicking; `#![allow(clippy::not_unsafe_ptr_arg_deref)]` is
  set with a comment because C callers cannot mark calls `unsafe`. Every
  `unsafe` block has a `SAFETY:` comment.
- `firmware/build.rs` compiles `firmware/csrc/qemu_capi_demo.c` with the same
  Cortex-M4 hard-float ABI (`-ffreestanding -fno-builtin -fno-common
  -fno-stack-protector -fno-unwind-tables -fno-asynchronous-unwind-tables
  -fdata-sections -ffunction-sections -Os -Wall -Wextra -Werror`) and archives
  it as `libnano_rx_capi_demo.a`. The archive is linked without
  `--whole-archive`, so only `qemu-capi` (which references
  `qemu_capi_demo_run`/`qemu_capi_timer0_isr`/`qemu_capi_timer1_isr`) pulls in
  the C object; the other twenty-two images contain no `qemu_capi_*` or C ABI
  `nano_rx_*` symbols (only the architecture's assembly `nano_rx_*` symbols).

### `qemu-capi` scenario

`qemu-capi` boots through the shared preparation and 12 self-tests, then calls
the C entry point `qemu_capi_demo_run()` after checking the ABI version from
Rust (which also forces the `nano_rx_capi` rlib to link before the C archive).
The Rust harness owns SysTick/watchdog, Timer0/Timer1/NVIC setup, and the
final PASS/FAIL report; the Timer0 handler clears the timer and calls the C
hook `qemu_capi_timer0_isr()`, and the urgent Timer1 handler clears the timer
and calls `qemu_capi_timer1_isr()` while the scenario is active.

The C demo (`firmware/csrc/qemu_capi_demo.c`) does all scenario work through
the public ABI:

- Initializes two mutexes, a third timeout-probe mutex, an 8-entry queue, an
  event group, and a timer handle, then runs pointer/argument validation
  checks: NULL/misaligned stack/out_id/object/value/watchdog-info pointers,
  stack too small, `0xFFFFFFFF` words, `0x30000000` words (byte count exceeds
  `INT32_MAX`), an even (non-Thumb) entry address, and NULL timer callbacks.
- Calls `nano_rx_start()` with no tasks and requires
  `NANO_RX_ERR_NO_READY_TASK`; then creates LOW (priority 1), HIGH
  (priority 3), MIN (priority 0, minimum 208-word stack), EPHEMERAL
  (priority 2, exits through `nano_rx_task_exit`), and HOLDER (priority 1,
  holds the timeout-probe mutex for 500 ticks) on static 512-byte-aligned
  stacks and starts them.
- HIGH sleeps, blocks on a mutex held by LOW, yields, and drains the queue.
  LOW locks the mutex, verifies recursive locking is rejected, nests a second
  mutex lock and unlocks it, holds both mutexes across a sleep so HIGH blocks
  and priority inheritance boosts LOW, then unlocks and hands ownership to
  HIGH. LOW fills the queue and arms Timer0 phase 1; the Timer0 hook checks
  interrupt-context rejection for every task-only ABI function (including the
  new timeout, event-wait, timer, task-exit, and watchdog calls), checks
  invalid event masks, and exercises non-blocking event set/clear. LOW also
  pends urgent Timer1, whose hook checks that every ABI function except
  `nano_rx_abi_version()` returns `NANO_RX_ERR_URGENT_CONTEXT`.
- After draining the queue, HIGH runs the ABI v4/v5 checks: event timeout, Any/All
  wait, invalid mode, zero-mask rejection and clear; bounded queue receive/send
  timeouts and zero-timeout success; bounded mutex timeout against HOLDER plus
  a successful timeout lock on a free mutex; one-shot and periodic software
  timers with callback counts, stop, and `is_active`; Timer0 phase 3 setting an
  event bit to wake HIGH's bounded event wait; watchdog register/kick/info/
  unregister/not-found/duplicate/invalid-timeout checks; `task_exit` rejection
  while holding a mutex; and verification that EPHEMERAL ran and exited.
- `finish_and_exit()` checks all earlier mutex, yield, queue, interrupt, urgent,
  timer, event, and ephemeral flags before calling `qemu_capi_finish(1)`. The
  Rust side additionally requires the 12 boot self-tests and zero kernel
  errors, prints `QEMU-CAPI RESULT: PASS`, and exits 0; any failed C check calls
  `qemu_capi_fail(stage)`, prints `QEMU-CAPI RESULT: FAIL (stage 0x...)`, and
  exits 1. A 300-tick SysTick watchdog fails a hang.
## Preemptive context switch (Milestone 4, Stage 2)

`kernel::preempt::PreemptScheduler<N>` reuses `Schedule<N>` for task
lifecycle, sleep deadlines, notifications, and readiness, adding a saved stack
pointer, recorded `StackBounds`, fixed base and effective `Priority` (`u8`,
larger value is higher priority) per task, mutex ownership state, and the
current task ID.
`Schedule::pick_next_with_priority` selects the highest-priority `Ready` slot
and uses the round-robin cursor to break ties among equal priorities;
`PreemptScheduler` uses it for `start`, `switch`, and `switch_from_idle`. The
cooperative `Schedule::pick_next` and `Executor` remain unchanged round-robin.
`LOWEST_PRIORITY` is 0 and `DEFAULT_PRIORITY` equals it, but even priority 0 is
above idle: selection returns `None` only when no task is ready, so idle runs
only when every task is sleeping, waiting, or completed. A task woken during a
tick-driven `PendSV` preempts a lower-priority running task immediately on that
switch.

`kernel::context::write_initial_frame` builds a task's initial extended
exception frame in safe Rust at the top of a caller-provided stack slice (52
words / 0xD0 bytes, 8-byte aligned): saved `EXC_RETURN` (`0xFFFF_FFED`),
padding, zeroed `s16`..`s31`, zeroed `r4`..`r11`, and the ARMv7-M extended
hardware frame. In the hardware frame the basic registers come first at the
lowest addresses (`r0` = task argument, `r1`..`r3` = 0, `r12` = 0, `lr` = 0,
`pc` = entry with Thumb bit, `xPSR` = `0x0100_0000`), followed by `s0`..`s15`,
`FPSCR`, and the reserved word. Relative to the stack top, `r0` is at `-0x68`,
`lr` at `-0x54`, `pc` at `-0x50`, `xPSR` at `-0x4C`, `s0`..`s15` at
`-0x48`..`-0x0C`, `FPSCR` at `-0x08`, and the reserved word at `-0x04`; the
saved PSP is at top `-0xD0`.

`cortex_m_arch::preempt` holds a fixed-capacity `PreemptScheduler<8>` runtime.
`spawn(stack, entry, arg, priority)` takes a `&'static mut [u32]` stack (so the
stack cannot be dropped or reused while the task may run), requires a
512-byte-aligned base and rejects stacks shorter than
`kernel::stack::MIN_STACK_WORDS` (208 words = 128-word MPU guard + 80 usable words:
52-word initial frame + 26-word full `PendSV` save + 1 canary word + 1
alignment-slack word). The first 128 words (512 bytes) are the no-access MPU
guard region, large enough to contain a worst-case hardware exception frame (up
to 108 bytes including alignment padding) and local frames up to 256 bytes plus compiler overhead; the usable stack begins at word 128,
where `STACK_CANARY` (`0xDEAD_BEEF`) is written. A very large local frame can
still subtract more than 512 bytes from the stack pointer in one step and write
below the guard without touching it; the switch-time canary/bounds check remains
the after-the-fact fallback for that case. `spawn` records the usable bounds (excluding the guard) and fixed
priority, fills the usable stack with `STACK_FILL_PATTERN`, builds the frame,
and registers the task. `kernel::context::write_initial_frame` rounds the
usable stack top down to an 8-byte boundary before computing the frame start,
so an odd-word stack (such as 209 or 1031 total words) leaves one word unused at
the top; it rejects any frame whose start would fall below the canary plus one
full PendSV save.

`cortex_m_arch::mpu` programs MPU region 0 as a 512-byte no-access,
execute-never guard (`RASR.SIZE = 8`). `try_start` (used by `start` and the C ABI) initializes
the built-in idle stack's guard, canary, bounds, and initial frame before
checking for a ready task; it returns `StartError::NoReadyTask` if none exists
without entering any task, and a later call reuses the initialized idle stack.
From urgent context it returns `StartError::UrgentContext` without touching
state. On success it selects the highest-priority ready task (round-robin among
equal priorities), sets the started state inside the kernel-aware `BASEPRI`
critical section, enables the MPU with that task's guard (`CTRL.ENABLE` and
`PRIVDEFENA`, so only the guard overrides the privileged default memory map),
keeps the mask held across the start-first-task assembly, and enters the first
task through `SVCall`; if the assembly somehow returned it would halt, and on
failure the `BASEPRI` guard is restored by its `Drop`. This prevents a tick
arriving between selection and first-task entry from pending `PendSV` before a
task stack exists while leaving urgent interrupts unmasked.

`yield_now` and `sleep(ticks)` return `Result<(), TaskContextError>`; they pend
`PendSV` only when the scheduler has a running task, otherwise return
`NoRunningTask` without pending `PendSV` or changing the pending action, and
return `UrgentContext` from urgent handlers. The single SysTick hook
`on_tick(now)` returns `Result<(), TaskContextError>`, stores the platform's
real tick count, and pends `PendSV` so sleepers and time-sliced tasks are
rescheduled; urgent callers get `UrgentContext` without recording the tick.
`now()` returns that value. `reset_tick()` returns `Result<(), TaskContextError>`,
clears both the recorded tick and the runtime's CPU-accounting baseline, and
rejects urgent context without touching state; the MPS2 `timer::init` calls it
on every timer restart, so every image that reinitializes SysTick before
starting the scheduler resets the kernel tick automatically. `sleep` records a
pending `Sleep` action before pending `PendSV`; `PendSV` consumes the action
inside the kernel-aware `BASEPRI` critical section, reads the tick there, and
passes it to `PreemptScheduler::switch`, which applies the action, calls
`wake_expired` with that tick rather than zero, and selects the
highest-priority ready task.

When `PreemptScheduler::switch` finds no ready task it returns `None` and
clears the current task; `nano_rx_pendsv_switch` then switches to the built-in
idle task, whose entry loops on `WFI` on its own 1 KiB usable static stack (plus
its 512-byte MPU guard, 384 words / 1,536 bytes total, 512-byte aligned). The idle task runs in Thread mode with `BASEPRI == 0`
(the context return path holds no critical section), so SysTick and any enabled
interrupt wake it; it does not rely on `PRIMASK`. Each tick SysTick updates the
tick and pends `PendSV`; when `PendSV` runs from idle, `switch_from_idle(now)`
wakes expired sleepers and selects the highest-priority ready task if one
exists (round-robin among equal priorities), otherwise idle resumes.
`idle_switches()` reports how many times the runtime entered idle.

Before returning to the incoming context, `nano_rx_pendsv_switch` reprograms
MPU region 0 for the incoming task's guard (or the idle stack's guard) while
`BASEPRI` still masks kernel-aware interrupts and `PendSV`; if a guard cannot be
derived it records `SchedulerInvalidState` and parks rather than running without
a guard.

On every `PendSV` switch, before any scheduling state is changed,
`nano_rx_pendsv_switch` checks the outgoing context's stack. For a task it uses
the running task's ID and recorded usable bounds; for idle it uses
`IDLE_TASK_ID` (`u32::MAX`) and the idle stack bounds. The check performs a
volatile read of the canary word at usable `low` (word 128 of the stack storage)
and verifies the saved PSP is inside `[low + 4, high)`. A modified canary or
out-of-bounds PSP calls `fault::report_stack_overflow`, which records
`KernelError::new(ErrorCode::FaultStackOverflow, task_id)` in `DIAGNOSTICS`
(mapping to `FaultCode::StackOverflow` with the task ID as detail), prints a
`[STACK OVERFLOW]` report, and halts through the fatal-exit hook without
restoring the corrupted context. `kernel::stack::StackBounds::check`,
`StackGuard` geometry, and `PreemptScheduler::check_stack` are host-tested in
safe code.

The MPU guard **prevents** a write into the 512-byte region immediately below
the running stack's canary: it raises `MemManage` with `DACCVIOL` and
`MMARVALID` set and `MMFAR` inside the guard before the store takes effect.
Because the guard holds a worst-case hardware exception frame (up to 108 bytes
including alignment padding) and local arrays up to 256 bytes plus compiler
overhead, an interrupt taken near the bottom of the usable stack causes
exception stacking to fail inside the guard with `CFSR.MSTKERR` rather than
writing below it, and a local-array write that reaches the guard faults before
modifying memory. The fault path reports that case as `MemManage` without
reading the missing stacked frame. The switch-time canary/PSP check remains
**after-the-fact detection** for deliberate canary damage (which is in
accessible usable-stack memory), an out-of-bounds saved PSP, or a very large
local frame that skips over the guard in one stack-pointer adjustment; it
reports and halts but cannot undo an already-performed write. The guard protects
only that 512-byte region, not memory beyond it.

### Blocking mutex and priority inheritance

`kernel::mutex::MutexState` stores an owner and a fixed waiter bitmask (up to
32 task IDs, no heap). `PreemptScheduler` combines it with task priorities:

- `lock_mutex` succeeds immediately when unlocked, recording the caller as
  owner and adding the mutex address to the caller's fixed-size held list
  (up to `MAX_NESTED_MUTEXES = 4`). Locking the mutex already owned by the
  caller returns `MutexError::RecursiveLock`; locking a new distinct mutex
  after reaching the nesting limit returns `MutexError::NestedLock`; lock/unlock
  from kernel-aware interrupt context returns `MutexError::InterruptContext`;
  from urgent context they return `MutexError::UrgentContext`. All error paths
  leave mutex and scheduler state unchanged.
- When the mutex is held, the caller is moved to `Waiting`, recorded as a
  waiter, and its wait edge is stored in the scheduler (`waiting_on_mutex`).
  The scheduler recomputes effective priorities from base priorities and the
  wait-for graph until no priority changes: a waiter donates its effective
  priority to the task holding the mutex, and repeating propagates the boost
  through nested ownership chains to the outermost owner. The bounded pass
  count also makes a deadlock cycle converge. Scheduling always uses effective
  priorities, so a medium-priority ready task cannot run while the boosted
  low-priority owner holds the lock, even when the boost arrived transitively.
- `unlock_mutex` accepts only the owner (`MutexError::NotOwner` otherwise).
  It removes the mutex from the old owner's held list and recomputes priorities
  from any other mutexes the owner still holds, so unlocking an inner mutex
  does not drop inheritance that belongs to an outer held mutex. If tasks are
  waiting, ownership is handed directly to the highest-priority waiter (lowest
  task ID on ties), making that waiter `Ready` and removing it from the wait
  list; the new owner's held list and priority are updated before the scheduler
  selects the next task. Timed-out mutex waits remove the wait edge and
  recompute priorities, unwinding inheritance one level at a time.
- `cortex_m_arch::preempt::Mutex` is a static-safe handle around `MutexState`.
  Its `lock`/`unlock` methods check `in_urgent_interrupt()` and `in_interrupt()`
  to distinguish urgent from kernel-aware context, run the scheduler operation
  under the kernel-aware `BASEPRI` critical section, and pend `PendSV` with a
  `PendingAction::Block` (for a blocked lock) or `PendingAction::Task(Yield)`
  (for a handoff so the new owner runs next). `PendSV` dispatches to
  `PreemptScheduler::switch_blocked` for the former, which saves the outgoing
  stack pointer without applying a task action because the task is already
  `Waiting`.

### Fixed-size message queue and ISR-safe send

`kernel::queue::MessageQueue<CAP>` is a ring buffer of `u32` messages with a
compile-time capacity and no heap. It stores head/tail/length, the message
slots, and separate send and receive waiter bitmasks (up to 32 task IDs) as
atomics so it can live in a `static`; compound updates are serialized by the
runtime critical section.

- `PreemptScheduler::queue_send` pushes immediately when there is space, wakes
  the highest-priority blocked receiver, and otherwise moves the calling task
  to `Waiting` on the send wait list. `queue_receive` pops immediately when a
  message is available, wakes the highest-priority blocked sender, and
  otherwise blocks on the receive wait list. Blocking send/receive in
  kernel-aware interrupt context return `QueueError::InterruptContext`; every
  queue call from urgent context returns `QueueError::UrgentContext`.
- `PreemptScheduler::queue_try_send` is non-blocking: it pushes or returns
  `QueueError::Full`, and on success wakes the highest-priority blocked
  receiver. The arch `Queue::send_from_isr`/`try_send` wrappers reject urgent
  context first and otherwise call it under the same kernel-aware `BASEPRI`
  critical section as thread operations and `PendSV`; when a receiver was woken
  they only set the `PendSV` pending bit and never write `pending_action`. A
  send from a kernel-aware interrupt can therefore wake a receiver without
  overwriting a `Sleep` or `Yield` action that the interrupted task already
  recorded before `PendSV` ran. The only other interrupt-context scheduler hook,
  `on_tick`, also only sets the `PendSV` pending bit; mutex and blocking queue
  operations reject interrupt and urgent context before touching
  `pending_action`.
- `cortex_m_arch::preempt::Queue<CAP>` wraps `MessageQueue<CAP>`. Blocking
  `send`/`receive` loop: each iteration runs the scheduler operation under the
  kernel-aware `BASEPRI` critical section; a blocked attempt pends `PendSV` with
  `PendingAction::Block`, and when the task is later woken it retries. A
  successful operation that wakes a waiter pends `PendingAction::Task(Yield)`
  so the higher-priority waiter can run next.
- Every runtime access — thread context, kernel-aware interrupt-context send,
  and `PendSV` — goes through `with_runtime`, which masks kernel-aware
  interrupts and `PendSV` with `BASEPRI` while leaving urgent interrupts
  enabled. Urgent handlers never borrow the runtime: fallible entry points
  reject them before `with_runtime`, and read-only accessors return neutral
  values. A kernel-aware interrupt send therefore cannot observe or modify
  scheduler state in the middle of a thread-side or `PendSV` access.

`nano_rx_start_first_task` writes the initial PSP, ensures `BASEPRI` is at
least `0x80` without weakening a stronger pre-existing mask (masking kernel-aware
interrupts at `0x80` and `PendSV` at `0xFF`), clears `PRIMASK` with `cpsie i`,
and executes `svc 0` while Thread mode still uses MSP. It never sets `PRIMASK`,
so urgent interrupts (`0x40`) can still run during the transition. This rules
out a pending `PendSV` or kernel-aware interrupt running between enabling
interrupts and `svc 0` against the not-yet-started first task, while avoiding
`svc` with `PRIMASK` set (which would escalate to `HardFault`). `SVCall`
(priority `0x00`, higher urgency than `BASEPRI_THRESHOLD`) then loads the task
frame from PSP, clears `BASEPRI`, and returns with the task's saved
`EXC_RETURN`, which switches Thread mode to PSP and restores the extended
frame.

Cortex-M context switching lives in `arch/cortex-m/src/context.rs`:

- Tasks execute in Thread mode on **PSP**; interrupts and `PendSV` execute in
  Handler mode on **MSP**.
- `boot::init` sets every configurable core exception priority explicitly:
  configurable faults and `DebugMonitor` `0x00`, `SVCall` `0x00`, `SysTick`
  `0x80` (kernel-aware), and `PendSV` `0xFF` (lowest); it also configures
  `FPCCR` with `ASPEN = 1`, `LSPEN = 0` so exception entry always stacks an
  extended FP frame when FP context is active. Firmware preparation sets MPS2
  external interrupt priorities explicitly: `UART0RX`, `UART0TX`, and `Timer0`
  at `0x80`, `Timer1` at `0x40`.
- `PendSV` saves `r4`..`r11` on the outgoing PSP, saves `s16`..`s31` when
  `EXC_RETURN` bit 4 is clear, stores `EXC_RETURN` plus alignment padding on
  the task stack, calls `nano_rx_pendsv_switch` (which selects the next task
  through `Schedule`), then restores the incoming task's `EXC_RETURN`,
  optional `s16`..`s31`, `r4`..`r11`, and PSP before exception return.

## Preemptive QEMU image: `qemu-preempt-yield` (Stage 3)

`qemu-preempt-yield` boots through the same shared preparation and 12
self-tests as `qemu-m3`, then spawns two tasks with separate static,
512-byte-aligned 4 KiB stacks (`AlignedStack([u32; 1024])`). Task A is registered
first, so it runs first. Each task records its ID, calls `probe_yield` (which
loads known patterns into `r4`..`r11` and `s16`..`s31`, yields once through
PendSV, and checks every register), and repeats 8 times. The last task to finish
verifies:

- the order log alternates `0,1,0,1,...` for 16 entries;
- both tasks report zero integer/FPU register mismatches;
- both tasks ran with `CONTROL.SPSEL = PSP` and `CONTROL.FPCA = Active`;
- the 12 self-tests passed.

Console output from tasks uses `mps2_an386::uart::with_console`, which masks
kernel-aware interrupts with `BASEPRI` around a formatted write so preemptive
output cannot interleave while urgent interrupts stay enabled.
The image prints `QEMU-PREEMPT-YIELD RESULT: PASS` or `FAIL` and exits 0/1.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; this
image has not been run here or externally.

## Preemptive QEMU image: `qemu-preempt-slice` (Stage 4)

`qemu-preempt-slice` also boots through the shared preparation and 12
self-tests, then spawns two tasks on static, 512-byte-aligned 4 KiB stacks. The
tasks never call yield:

- SysTick still runs every 1 ms. Its handler calls `preempt::on_tick(now)`,
  which records the tick and pends `PendSV`. While `SLICING_ACTIVE` is true it
  also increments `SLICE_REQUESTS` on each tick. Because `PendSV` has the
  lowest priority, it runs after SysTick returns and switches tasks through
  `Schedule`, giving each task a 1 ms slice.
- `on_tick` does not pend `PendSV` until the first task has been selected and
  started, so ticks that arrive while the scenario is being set up cannot pend
  a switch before the first task context exists.
- Each task repeats 4 probes. `probe_spin` loads known patterns into
  `r4`..`r11` and `s16`..`s31`, spins for 3,000,000 loop iterations without
  yielding, and verifies every register afterward. `PROGRESS` counts completed
  probes per task.
- A 300-tick watchdog in `SysTick` exits with failure if both tasks have not
  completed by then.
- The last task verifies progress (`4` probes each), zero register/control
  mismatches, at least one slice request and at least 1 tick elapsed, and the
  12 self-tests. It prints `QEMU-PREEMPT-SLICE RESULT: PASS` or `FAIL` and
  exits 0/1.

Console writes from tasks and finish paths use `mps2_an386::uart::with_console`,
which masks kernel-aware interrupts with `BASEPRI` around the whole formatted
write so preemptive output cannot interleave while urgent interrupts stay
enabled.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; this
image has not been run here or externally.

## Preemptive QEMU image: `qemu-preempt-sleep`

`qemu-preempt-sleep` boots through the shared preparation and 12 self-tests,
then spawns two tasks on static, 512-byte-aligned 4 KiB stacks. Its SysTick
handler calls `preempt::on_tick(now)` every tick, which records the tick and
pends `PendSV` so expired sleepers wake and idle can leave `WFI`.

- Task A sleeps for 5 ticks and then 3 ticks; task B sleeps for 9 ticks and
  then 2 ticks. For each sleep the task reads `preempt::now()` and calls
  `preempt::sleep(ticks)` in one kernel-aware `BASEPRI` critical section (so a
  SysTick preemption cannot slip between reading the start tick and arming the
  sleep), then reads `preempt::now()` after waking and records the wake tick
  and delta.
- Each delta must be at least the requested duration and at most
  `requested + 3` ticks, allowing for the sleep deadline being armed on the
  next tick boundary.
- Wake order checks that A's first wake precedes B's first wake, B's second
  wake follows B's first, and A's second wake follows A's first.
- While both tasks sleep, the runtime switches to the built-in idle task,
  which executes `WFI`; the image requires `preempt::idle_switches() > 0`.
- A 300-tick watchdog in `SysTick` fails the run if both tasks do not finish.
- The last task verifies wake timing, wake order, idle entry, and the 12
  self-tests, prints `QEMU-PREEMPT-SLEEP RESULT: PASS` or `FAIL`, and exits 0/1.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; this
image has not been run here or externally.

## Preemptive QEMU image: `qemu-preempt-overflow`

`qemu-preempt-overflow` boots through the shared preparation and 12 self-tests,
then spawns two tasks on static, 512-byte-aligned 4 KiB stacks. It tests the
after-the-fact stack-overflow detection path:

- Before moving `STACK_A` into `preempt::spawn`, `main` records the raw address
  of the canary word (word 128, the first usable word immediately above the
  512-byte MPU guard). Task A writes `0xDEAD_BEE0` over that canary (simulating
  a write to the low end of its usable stack that did not enter the guard) and
  then calls `preempt::yield_now()`.
- The next `PendSV` saves task A's context, then checks the outgoing stack's
  canary and saved PSP. The damaged canary must produce a
  `[STACK OVERFLOW]` report with `Fault code : StackOverflow (0x0005)`,
  `Code : FaultStackOverflow (0x0905)`, and task A's ID, and must halt before
  the corrupted context or task B can run.
- `DIAGNOSTICS` must record `last_fault_code == Some(FaultCode::StackOverflow)`
  and `last_fault == Some(KernelError::new(ErrorCode::FaultStackOverflow, task_a_id))`.
- Task B only runs if detection failed; it prints
  `QEMU-PREEMPT-OVERFLOW RESULT: FAIL (stage 1)` and exits 1.
- The image overrides the stack-overflow reporter after boot preparation. Its
  reporter prints the standard report, verifies the report fields, task ID,
  diagnostics, and self-tests, then prints
  `QEMU-PREEMPT-OVERFLOW RESULT: PASS` and exits 0 only if every check passes;
  otherwise it prints `FAIL` and exits 1. The production reporter installed by
  `boot::prepare()` instead prints the report and lets the fatal-exit hook
  exit with status 1 (or parks in `WFI` without an exit hook).

Because the task deliberately damages its own canary in accessible usable
stack memory, this image preserves and proves the after-the-fact canary
detector; it does not touch the MPU guard. The separate `qemu-mpu-guard` image
exercises the MPU guard fault path.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; this
image has not been run here or externally.

## Preemptive QEMU image: `qemu-mpu-guard`

`qemu-mpu-guard` boots through the shared preparation and 12 self-tests, then
spawns two tasks on static, 512-byte-aligned 4 KiB stacks. Task B has the higher
priority and runs first; both tasks check `cortex_m_arch::mpu::is_enabled()` and
that `mpu::guard_region()` equals their own stack's 512-byte guard region.

- Task B verifies its own guard is active and yields. Task A then runs and
  verifies that `PendSV` reprogrammed MPU region 0 to task A's guard.
- Task A deliberately stores to the first word of its guard region. The MPU
  must raise `MemManage` with `DACCVIOL` and `MMARVALID` set and `MMFAR` equal
  to task A's guard base before the store modifies memory.
- The custom fault reporter validates the fault fields, the still-active task A
  guard, the `DIAGNOSTICS` record (`FaultCode::HardFault` with
  `ErrorCode::FaultMemManage` at the faulting PC), and the boot self-tests, then
  prints `QEMU-MPU-GUARD RESULT: PASS` and exits 0.
- If the store is not blocked, task A prints `FAIL` and exits 1; task B prints
  `FAIL` if it is ever scheduled again after task A faults.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** This image has not been run here or
externally.

## Preemptive QEMU image: `qemu-mpu-recursion`

`qemu-mpu-recursion` boots through the shared preparation and 12 self-tests,
then spawns one task on a 512-byte-aligned static 4 KiB stack. A static
128-word (512-byte) `below` sentinel region immediately precedes the stack
storage, so the 512-byte guard occupies the low 512 bytes of the stack slice
and the sentinel region lies strictly below the guard.

- Before moving the stack into `preempt::spawn`, `main` fills the sentinel
  region with `0xA5A5_5A5A` and records the guard base and the first usable
  stack address.
- The task verifies that the MPU is enabled and region 0 equals its own
  512-byte guard, then recurses with a small local frame (no large single
  stack-pointer adjustment). The recursion stops once the task PSP is within
  64 bytes above the guard; the task then places PSP 16 bytes above the guard
  (a small final adjustment, not a jump over the guard) and waits for SysTick.
- The SysTick exception frame (32 bytes) overlaps the guard, so hardware
  exception stacking must fail with `MemManage`/`MSTKERR`. The fault path must
  not read the missing stacked frame; it reports `MemManage` with
  `ErrorCode::FaultMemManage`, zero stacked-register fields, and the
  `DIAGNOSTICS` record.
- The custom fault reporter validates the active guard, the `MSTKERR` bit, the
  `MemManage` report, diagnostics, the boot self-tests, and that every sentinel
  word below the guard is unchanged. It prints
  `QEMU-MPU-RECURSION RESULT: PASS` and exits 0 only if every check passes.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** This image has not been run here or
externally.

## Preemptive QEMU image: `qemu-preempt-priority`

`qemu-preempt-priority` boots through the shared preparation and 12 self-tests,
then spawns four tasks on static, 512-byte-aligned 4 KiB stacks with fixed
priorities:

- `HIGH` has priority 2 and is registered last; `MID_A` and `MID_B` share
  priority 1 and are registered first and second; `LOW` has priority 0
  (`LOWEST_PRIORITY`) and is registered third. `HIGH` starting first proves
  selection uses priority rather than registration order.
- `HIGH` records an event, then reads the start tick and arms a 4-tick sleep in
  one kernel-aware `BASEPRI` critical section. While `HIGH` sleeps, `MID_A` and
  `MID_B`
  alternate on explicit yields, each recording twice, then sleep for 100 ticks.
  `LOW` runs next, records an event, enables tick-driven switching, and
  busy-loops without yielding so idle cannot run while priority 0 is ready.
- SysTick updates the tick every millisecond and, once tick-driven switching is
  enabled, pends `PendSV` every tick. When `HIGH`'s deadline expires, `PendSV`
  wakes it and preempts `LOW` on that tick. `HIGH` records its wake delta
  (`4..=7` ticks accepted), requires `idle_switches() == 0` while `LOW` was
  ready, releases `LOW`, and sleeps for 5 ticks.
- `LOW` leaves its busy loop, records an event, and sleeps for 3 ticks. With all
  four tasks sleeping, the runtime enters the idle task (`WFI`), so
  `idle_switches()` must become greater than zero. `LOW` wakes first, records,
  and sleeps for 100 ticks; `HIGH` then wakes at its deadline, records, and
  finishes.
- The expected 10-event order is `HIGH, MID_A, MID_B, MID_A, MID_B, LOW, HIGH,
  LOW, LOW, HIGH`. The image requires that order, `wake_delta` in `4..=7`,
  `low_loops > 0`, `idle_before == 0`, `idle_after > 0`, and the 12 self-tests.
  It prints the event order, timing, checks, and
  `QEMU-PREEMPT-PRIORITY RESULT: PASS`/`FAIL`, then exits 0/1. A 300-tick
  watchdog in `SysTick` fails the run on a hang.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; this
image has not been run here or externally.

## Preemptive QEMU image: `qemu-preempt-mutex`

`qemu-preempt-mutex` boots through the shared preparation and 12 self-tests,
then spawns four tasks on static 512-byte-aligned 4 KiB stacks with fixed
priorities: `LOW` (0), `MID` (1), `NOISE` (2), and `HIGH` (3).

- Phase 1: `HIGH` runs first, records an event, and sleeps for 4 ticks. `MID`
  runs next, records an event, and sleeps for 2 ticks. `LOW` runs, locks a
  mutex, records an event, verifies that recursive lock returns
  `MutexError::RecursiveLock`, nests a second mutex lock and unlocks it, then
  spins while no waiter is recorded. `MID` wakes at about tick 2, records its
  resume event, and spins as a runnable medium-priority task until `HIGH`
  completes. `HIGH` wakes at about tick 4 and blocks on the mutex. Priority
  inheritance raises `LOW`'s effective priority to 3, so `LOW` (not `MID`) is
  selected, observes the waiter, and unlocks. Ownership is handed to `HIGH`,
  which records lock/unlock events and sets `HIGH_DONE`. `MID` then checks
  non-owner unlock, locks/unlocks the now-free mutex, records its events, and
  sets `MID_DONE`. `LOW` resumes from its unlock call, records its event, and
  sets `PHASE1_DONE`.
- Phase 2: `LOW` locks an outer mutex. `MID` locks an inner mutex and blocks
  on the outer one. `NOISE` becomes ready and spins at priority 2. `HIGH`
  blocks on the inner mutex; `HIGH`'s priority 3 must propagate through `MID`
  to `LOW` so `LOW` outranks `NOISE`. `LOW` checks `task_info` snapshots
  (`LOW` Running/effective 3, `MID` Waiting/effective 3, `HIGH`
  Waiting/effective 3, `NOISE` Ready/effective 2), then unlocks the outer
  mutex. `MID` receives it, unlocks the outer then inner mutex, and hands the
  inner mutex to `HIGH`; all three record completion flags and `LOW` finishes.
- The expected phase-1 9-event order is `HIGH_START, MID_START, LOW_LOCK,
  MID_RESUMED, HIGH_LOCKED, HIGH_UNLOCKED, MID_LOCKED, MID_UNLOCKED,
  LOW_UNLOCKED`. The SysTick handler also calls `Mutex::lock` and
  `Mutex::unlock` once from interrupt context and requires
  `MutexError::InterruptContext` for both. The image requires that order,
  phase-2 completion and snapshot checks, nonzero loop counters for `LOW`,
  `MID`, and `NOISE`, the error checks, both completion flags, and the 12
  self-tests. Without priority inheritance `MID` would keep running after
  `HIGH` blocked and starve `LOW`; without transitive inheritance `NOISE`
  would starve `LOW` during phase 2, and either failure hits the 300-tick
  watchdog.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; this
image has not been run here or externally.

## Preemptive QEMU image: `qemu-preempt-queue`

`qemu-preempt-queue` boots through the shared preparation and 12 self-tests,
then spawns two tasks on static 4 KiB stacks sharing a fixed-capacity
2-message queue (`preempt::Queue<2>`):

- `HIGH` (priority 2) runs first and blocks receiving from the empty queue.
- `LOW` (priority 0) sends `10`, which wakes `HIGH`; `HIGH` preempts `LOW`,
  receives `10`, and sleeps for 3 ticks.
- While `HIGH` sleeps, `LOW` sends `20` and `30` (queue full), then arms the
  Timer0 interrupt and pends it. The Timer0 handler checks that blocking
  `send`/`receive` return `QueueError::InterruptContext`, then calls
  `send_from_isr(99)`, which must return `QueueError::Full` without blocking.
  `LOW` then calls blocking `send(40)`, which blocks on the full queue.
- When `HIGH` wakes, it dequeues `20` (waking the blocked `LOW`) and `30`, then
  blocks receiving again. `LOW` retries `send(40)` successfully and wakes
  `HIGH`, which receives `40` and blocks again.
- `LOW` arms Timer0 a second time. This interrupt send succeeds, enqueues `99`,
  wakes blocked `HIGH`, and pends `PendSV`; `HIGH` receives `99` and finishes.
- The image requires the received order `10, 20, 30, 40, 99`, both interrupt
  checks, blocking-send completion, and the 12 self-tests. All queue and
  scheduler accesses, including the Timer0 send and `PendSV`, run with
  interrupts masked through the runtime critical section so an interrupt send
  cannot race with a context switch. While the scenario is not active (boot
  self-tests), the Timer0 handler calls `mps2_an386::selftest::timer0_isr()`
  and returns so `interrupt.timer0_nvic` passes.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; this
image has not been run here or externally.

## Preemptive QEMU image: `qemu-preempt-isr-sleep`

`qemu-preempt-isr-sleep` boots through the shared preparation and 12
self-tests, then spawns HIGH (priority 2) and LOW (priority 0) on static 4 KiB
stacks sharing a 1-message queue (`preempt::Queue<1>`):

- `HIGH` runs first, sets the scenario active, and blocks receiving from the
  empty queue.
- `LOW` runs inside one kernel-aware `BASEPRI` critical section: it records the
  current tick, arms the Timer0 handler, pends Timer0 through the NVIC, and
  calls `preempt::sleep(50)`. Because kernel-aware interrupts are masked, the
  Timer0 handler cannot run until the `Sleep` action has been recorded and
  `PendSV` has been pended; urgent interrupts would still be able to run.
- After the critical section, Timer0 has higher priority than `PendSV`, so the
  Timer0 handler runs first. It calls `send_from_isr`, which enqueues the
  message and wakes blocked `HIGH`. The interrupt path only sets the `PendSV`
  pending bit; it must not overwrite `pending_action`.
- `PendSV` then applies `LOW`'s recorded `Sleep(50)`, switches to `HIGH`, and
  `HIGH` receives the message, verifies it, and blocks receiving again.
- `LOW` must resume only when the 50-tick deadline expires (with the idle task
  running `WFI` in between). The image computes `wake - start` and passes only
  if `LOW` slept at least 50 ticks, the ISR send succeeded, `HIGH` received the
  message, and the 12 self-tests passed.
- Before the `try_send` fix, `send_from_isr` overwrote the pending `Sleep` with
  `Yield`, so `LOW` resumed immediately and the sleep check failed. After the
  fix the image passes.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; this
image has not been run here or externally.

## Product QEMU image: `nano-rx`

`nano-rx` is the v1.1.0 product image. Unlike the regression images, it uses
`firmware::boot::prepare_product()` and `run_selftests_quiet()`: it prints a
compact two-line identification (`NANO-RX 1.1.0 (2026) - Ankit Bir Gurung` and
the platform line), runs the same 12 required self-tests through a silent
`fmt::Write` sink, and prints one summary line
(`Boot self-tests: 12 passed, 0 failed (6 kernel + 6 platform)`). A failed
required self-test still prevents startup. It then enables the UART0 receive
interrupt and starts six tasks on static 4 KiB stacks:

- **Shell task** (ID 0, priority 3): prints `NANO-RX READY` and the
  `nano-rx> ` prompt, then blocks on the UART receive queue. Each received byte
  is fed to `kernel::shell::LineEditor`, which stores at most 64 printable
  ASCII bytes and emits echo, backspace, and end-of-line events. Printable
  bytes are echoed only while space remains; once 64 bytes are stored, further
  printable bytes increment an overflow counter and are **not** echoed.
  Backspace echoes `\b \b` and removes the last stored character, but while
  overflow bytes exist it first decrements the overflow counter without erasing
  visible text (no echo). CR, LF, and CRLF each complete one line (the LF after
  a CR is ignored); overlong lines print `error: line too long`; unknown
  commands print `unknown command: <text>`. No heap is used.
- **Heartbeat task** (ID 1, priority 2) and **worker task** (ID 2, priority 1)
  alternate `preempt::sleep` calls so `tasks` has live state, priority, CPU,
  and nonzero fill-pattern stack-use data.
- **Demo producer** (ID 3, priority 2) and **demo consumer** (ID 4, priority 2)
  implement `demo start|stop|status` with a static `Queue<8>` and a static
  `Mutex`. While stopped, the producer sleeps 20 ticks; once started it sends
  incrementing `u32` sequence values, blocking when the queue is full, and
  increments `DEMO_PRODUCED` under the mutex. The consumer blocks on the queue,
  increments `DEMO_CONSUMED` and adds the value into `DEMO_CHECKSUM` under the
  mutex, then sleeps 2 ticks to pace itself and exercise both blocking paths.
  Neither demo task writes to UART, so the prompt is never flooded. `status`
  snapshots the counters under the mutex and reports running state, queue
  depth, produced, consumed, and checksum.
- **Robot task** (ID 5, priority 1): runs the deterministic simulated
  two-wheeled robot (`kernel::robot`) every 5 ticks from an initial distance of
  800 mm, recording each step and its pre-step safety state into the
  persistent `.uninit` `BlackBox<64>` under a kernel mutex. On a sensor fault
  or command timeout the safe-state hook freezes the box directly (without
  taking the mutex) and forces zero motor output; boot and normal reset leave
  the motors gated without freezing the recorder. `blackbox`/`blackbox dump`
  print the stable `BLACKBOX v2` text dump; `blackbox clear` clears records
  and a latched failure and restarts the robot controller boot-safe;
  `blackbox demo` restarts only the simulated plant, drives four steps with
  changing nonzero outputs, injects a sensor failure, records the final
  zero-output fault step, freezes the box as `SensorFailure`, sets the
  persistent demo stage word, and panics/resets; the next boot detects the
  stage word and prints `BLACKBOX DEMO DUMP BEGIN`/`END` around the dump.
  `tools/blackbox_demo.ps1` drives that sequence, validates the changing
  outputs and `SensorFailure` freeze, and runs the host `nano-replay` tool on
  the captured dump.

`UART0RX` (IRQ 0) calls `qemu_m3::uart_rx::handle_interrupt()`. It drains
`STATE.RXFULL` and passes every byte to `Queue<64>::send_from_isr`; a full queue
increments the dropped-byte counter, and a latched `STATE.RXOVERRUN` increments
the overrun counter after being cleared. QEMU leaves `INTSTATUS.RX` set after
`DATA` is read, so the handler also writes 1 to clear that bit. `init()` enables
`CTRL.RX_INTEN` and drains any byte that arrived before the interrupt was
enabled; the NVIC line is unmasked only by this image.

CPU accounting is performed in `cortex_m_arch::preempt` at every `PendSV`
entry: the elapsed ticks since the previous switch are added to the outgoing
task's `cpu_ticks`, or to `idle_cpu_ticks` when the idle context was running.
The elapsed value comes from `kernel::preempt::elapsed_ticks`, which uses a
signed 32-bit difference: a normal `u32` tick wrap remains a small positive
delta, while a backwards jump (for example a stale baseline of 7 followed by a
restarted timer tick of 1) returns `None`, so accounting re-baselines instead
of adding a huge wrapped delta. Counters wrap modulo `2^32`. The `tasks` command reads
`preempt::task_count()`, `preempt::task_info()`, and `preempt::idle_cpu_ticks()`
and prints each task's ID, state, base priority, `cpu=<ticks> ticks (<tenths>%)`,
and peak stack use (`stack=used/total words (used / total bytes)`), followed by
an `idle state=Idle` line with the idle CPU share. Percentages are computed in
tenths of a percent against the sum of all task ticks plus idle ticks.

Commands:

- `help` — list all commands.
- `version` — print product version, kernel version, release year (`2026`),
  author, architecture, platform, and build ID.
- `uptime` — print `preempt::now()` in ticks and milliseconds.
- `tasks` — print the six tasks and idle CPU usage as described above.
- `errors` — print `DIAGNOSTICS.snapshot()` error/fault fields and the UART RX
  dropped/overrun/queued counters.
- `demo start|stop|status` — control and inspect the producer/consumer demo;
  a bare `demo` prints `usage: demo start|stop|status`.
- `events` / `event status` — print the shell event group's latched bits and
  waiter count.
- `event set <mask>` / `event clear <mask>` — set or clear event bits
  (decimal or `0x` hex); a bare `event` prints the usage line.
- `event wait <mask> <ticks>` — wait up to `ticks` for any of `mask` and print
  the satisfied bits or `Event wait: timeout after <n> ticks`.
- `timers` — print the shell timer callback count and every bound software
  timer slot (ID, active/inactive, mode, period, deadline).
- `timer start <ticks> [periodic]` / `timer stop` — start or stop the shell
  software timer; callbacks only increment a static atomic. A bare `timer`
  prints the usage line.
- `watchdog` — list critical-task watchdog entries (count, task ID, timeout,
  last check-in, deadline).
- `watchdog register <ticks>` / `watchdog kick` / `watchdog unregister` —
  register the shell task with the watchdog, check in, or remove its entry.
- `blackbox` / `blackbox dump` - print the persistent robot black-box dump
  (header, control settings, and recorded steps, starting `BLACKBOX v2` and
  ending `BLACKBOX END`).
- `blackbox clear` - clear the persistent black box, including a latched
  failure, and restart the robot task boot-safe.
- `blackbox demo` - drive with changing outputs, inject a distance-sensor
  failure, freeze the black box as `SensorFailure`, crash/reset, and dump
  automatically after reboot.
- `reboot` — print `Rebooting...` and call
  `cortex_m_arch::boot::system_reset()` (`SCB::sys_reset()`), returning to a
  fresh boot banner and prompt.
- `shutdown` — print `Shutting down...` and exit QEMU through
  `semihosting::exit(0)`.

`tools/run_shell.ps1` launches this image interactively. `tools/test_qemu.ps1`
drives it through serial stdin/stdout pipes: it checks the short boot output,
then immediately sends `tasks` followed by `uptime` and fails if any CPU
percentage exceeds 100% or the sum of task plus idle ticks exceeds uptime. It
then sends `help` via a backspace-edited line (`helx\bp`), `version`, `errors`,
`demo`, `events`, `event set/clear/wait` (including a bounded timeout),
`timers`, `timer start` one-shot/periodic, `timer stop`, `watchdog
register/kick/unregister/status`, `blackbox` dump, `blackbox clear`, an
unknown command, and an 80-character overlong line, checking each reply. It
then runs `demo start`, polls `demo status` until produced and consumed are
nonzero, stops the demo and checks the stopped counters, runs a long wait that
wraps the 64-record ring, captures and saves the dump to
`target\qemu-long-run-dump.txt`, and runs `nano-replay` on it requiring 64
matched records. It sends `reboot` and waits for a fresh banner, immediately
repeats the `tasks` plus `uptime` CPU-accounting check, checks that the prompt
answers `version` and that the black box is still unfrozen after normal reset,
and finally sends `shutdown` and requires QEMU to exit with status 0. After the
product run it runs `tools/blackbox_demo.ps1` (saving
`target\qemu-demo-dump.txt`) and replays that real dump with `nano-replay`,
requiring every record to match and `BLACKBOX DEMO: PASS`. Windows QEMU
stdio strips CR from redirected stdin, so the test feeds LF-terminated lines;
CR and CRLF handling are covered by host tests.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates the product shell, CPU
accounting, demo, reboot, shutdown, and BASEPRI priority changes; the current
image has not been run here or externally.

## C ABI QEMU image: `qemu-capi`

`qemu-capi` boots through the shared preparation and 12 self-tests. Rust
initializes SysTick, checks the ABI version from Rust, stops/clears Timer0 and
Timer1, and unmasks both NVIC lines after the platform self-test masked Timer0
and no earlier code enabled Timer1. It then calls the C entry point
`qemu_capi_demo_run()` on the main stack. The C demo runs all scenario logic
through `include/nano_rx.h` (ABI version 5) as described in the
[C ABI section](#c-abi-capi-and-includenano_rxh): pointer and argument
validation, an empty `nano_rx_start` check, pre-start yield/sleep rejection
(`NANO_RX_ERR_INVALID_TASK` without pending PendSV, both before any task exists
and after tasks are created), two C tasks on static 512-byte-aligned 1024-word
stacks, a minimum-stack task on 208 words (128 MPU guard words + 80 usable words),
a short-lived task that exits through `nano_rx_task_exit`, and a mutex holder on
256-word stacks, mutex priority-inheritance and bounded-timeout checks, a
blocking 8-entry queue with bounded variants, latched event waits with Any/All
and timeout, one-shot/periodic software timers, watchdog
register/kick/info/unregister, and three Timer0 phases that check
kernel-aware interrupt-context rejection, full-queue `send_from_isr`, event
set/clear, and wakeup of a blocked receiver. LOW also pends urgent Timer1; the
C Timer1 hook checks that every ABI kernel call except `nano_rx_abi_version()`
returns `NANO_RX_ERR_URGENT_CONTEXT`. The minimum-stack task stores a volatile
flag and spins; its disassembly in `qemu-capi.elf` is a load, store, and branch
loop with no stack frame, so periodic SysTick/PendSV switches exercise the
full context save/restore on the 80 usable words without touching the canary,
while its 512-byte guard is active. The Rust `TIMER0` and `TIMER1` handlers
clear their timers and call the C hooks `qemu_capi_timer0_isr()` and
`qemu_capi_timer1_isr()`; the hooks use only the allowed ABI for their context
and write volatile flags. The C `qemu_capi_finish` and `qemu_capi_fail` calls
return to Rust, which prints the check summary and `QEMU-CAPI RESULT: PASS`/
`FAIL (stage 0x...)` and exits 0/1. The finish check also requires the
minimum-stack task's flag, the urgent-context check flag, the Timer0 event-set
and timer-callback flags, the ephemeral-task flag, and `urgent_phase == 0`. A
300-tick SysTick watchdog fails a hang. `capi/build.rs` and
`firmware/build.rs` check the C layout at build time (including the 208-word
minimum, 512-byte alignment, event/timer storage, watchdog snapshot, and ABI
version 4) and compile the C demo with the Arm GNU Toolchain for the same
Cortex-M4 hard-float ABI as Rust; only `qemu-capi` pulls in the C object.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** The user-reported external QEMU 8.2.2
run on the prior stage (commit `d4fe6db`) predates v0.1.0, v0.2.0, v1.0.0, and v1.1.0; this
image has not been run here or externally.

## Interrupt priority QEMU image: `qemu-irq-priority`

`qemu-irq-priority` boots through the shared preparation and 12 self-tests. The
platform configuration assigns Timer1 the urgent priority `0x40` and Timer0 the
kernel-aware priority `0x80`. `main` stops/clears both timers, unmasks their
NVIC lines, and spawns one task on a static 4 KiB stack (a second 4 KiB stack
is reserved for the urgent spawn-rejection check).

The task sets the scenario active, enters the preemptive kernel's
`arch_interrupt::critical_section` (`BASEPRI = 0x80`), pends Timer1 and Timer0,
and spins until the urgent handler runs. While the critical section is still
held:

- Urgent Timer1 (priority `0x40`) preempts the task immediately even though
  `BASEPRI` is `0x80`. Its handler records `BASEPRI`, verifies urgent context
  (`in_interrupt`, `in_urgent_interrupt`, and the raw arch helper), checks that
  Timer0 has not run, and calls every fallible kernel entry point: queue
  send/receive/send_from_isr/try_send, mutex lock/unlock, sleep, yield,
  `on_tick`, `reset_tick`, `try_start`, and `spawn`. Each must return its
  `UrgentContext` error without touching state; read-only accessors
  (`task_count`, `task_info`, `idle_switches`, `idle_cpu_ticks`) must return
  neutral values (`0`/`None`) without borrowing the runtime. The handler records
  its checks and returns.
- Kernel-aware Timer0 (priority `0x80`) is masked by `BASEPRI` and must remain
  pending until the critical section ends. The task verifies inside the section
  that Timer0 has not run; after the section drops `BASEPRI` to `0`, Timer0
  runs, records `BASEPRI == 0` and kernel-aware context, rejects blocking
  queue/mutex calls with `InterruptContext`, and successfully calls
  `send_from_isr(KERNEL_MESSAGE)`.

The task waits for Timer0, receives the message, verifies it is back in Thread
mode, and prints the urgent/kernel counts, priorities, ordering, context, and
queue checks followed by `QEMU-IRQ-PRIORITY RESULT: PASS` (exit 0) or `FAIL`
(exit 1). A 300-tick SysTick watchdog fails a hang. The image proves the
priority/masking contract on the emulated core; it is not a latency benchmark
and no real-time timing is claimed from it.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** This new image has not been run here or
externally.

## Async executor and `qemu-async-exec`

`kernel::async_exec` provides a small no-heap executor for Rust `async` tasks.
`WakeSet` is an interrupt-safe `AtomicU32` bitmask (up to `MAX_WAKE_TASKS = 32`
tasks); `wake(index)` sets a bit and coalesces repeated wakes, and `take_ready()`
atomically takes and clears all pending bits. `AsyncExecutor<'a, const N: usize>`
stores `N` `Option<TaskSlot>` entries, each holding a pinned
`Pin<&'a mut dyn Future<Output = ()>>`, its `Waker`, and `started`/`completed`
flags. Slots are not reclaimed after completion, and `N` must not exceed
`MAX_WAKE_TASKS`.

`AsyncExecutor::poll_ready(&WakeSet)` polls newly registered futures once and
later polls only tasks whose wake bit is set, plus any task woken while the pass
is running (including a future that wakes itself). If no bit is pending when the
pass ends, it returns `PollOutcome::Pending` while any task is active or
`PollOutcome::Complete` when all are done. Calling `poll_ready` again without a
new wake performs no polls. The kernel module contains no `unsafe`.

The Cortex-M side supplies the `Waker` and the blocking wait:

- `cortex_m_arch::waker::AsyncWakerData` is a static descriptor holding a
  `&'static WakeSet` and a task index. `waker()` builds a `core::task::Waker`
  from a `RawWaker` vtable whose clone/drop only copy or ignore the static
  pointer (no allocation), and whose wake functions call `WakeSet::wake(index)`
  and `preempt::signal_async_wake()`. The small `unsafe` vtable boundary is
  confined to `arch/cortex-m/src/waker.rs` with `SAFETY` comments.
- `preempt::signal_async_wake()` sends a token to a static `Queue<1>`. It is
  safe from thread context and kernel-aware interrupt handlers; urgent context
  returns `QueueError::UrgentContext` without touching scheduler state.
- `preempt::wait_async_wake()` blocks the calling preemptive task on that queue.
  When no token is queued, the task becomes `Waiting`, `PendSV` switches to the
  built-in idle task, and the idle loop executes `WFI` until a wake arrives. A
  wake that fires before `wait_async_wake()` is called leaves a token in the
  queue, so the receive returns immediately and the wake is not lost.

`qemu-async-exec` boots through the shared preparation and 12 self-tests, stops
and clears Timer0, unmasks the kernel-aware Timer0 NVIC line, and spawns one
preemptive task on a static 4 KiB stack. That task creates an
`AsyncExecutor<2>`, pins two `async` futures on its stack, and registers them
with static `AsyncWakerData` descriptors for bits 0 and 1. Each future waits for
its own `AtomicBool` event flag. While both futures are pending, the task calls
`preempt::wait_async_wake()` instead of spinning. Each Timer0 interrupt stops
the timer, sets the next event flag, and calls the matching static waker, which
marks the wake bit and signals the wake queue. The image requires each future to
be polled exactly twice (initial poll plus interrupt wake), exactly two waits and
two Timer0 interrupts, both event flags consumed, `idle_switches() > 0` while
the executor task was blocked, all 12 self-tests passed, and zero kernel errors;
it prints `Async exec`/`Async checks` lines and
`QEMU-ASYNC-EXEC RESULT: PASS` (exit 0) or `FAIL` (exit 1). A 300-tick SysTick
watchdog fails a hang.

**QEMU execution status: NOT RUN for the v1.1.0 stage in this environment
(`qemu-system-arm` is not installed).** This new image has not been run here or
externally.

## Event flags, timeouts, and `qemu-events-timeouts`

`kernel::event::EventState` is a 32-bit latched flag group with a waiter
bitmask. `PreemptScheduler::event_set` ORs bits, wakes every waiter whose
`Any`/`All` mask is satisfied, and records satisfaction so a subsequent
`event_clear` cannot lose the wake; `event_clear` removes bits explicitly.
Timed waits reuse `Schedule`'s `Waiting` deadline path: an expired waiter becomes
`Ready` without being eligible for resource handoff, then the blocking wrapper
removes its waiter bit and returns `Timeout`. The same cleanup applies to
`lock_timeout`, `send_timeout`, and `receive_timeout`; mutex timeout also
recomputes the owner's inherited priority. `qemu-events-timeouts` verifies event
latches and timeout cleanup, event wake-up from kernel-aware Timer0 `set`/`clear`,
and queue/mutex timeouts while LOW holds a mutex; it prints
`QEMU-EVENTS-TIMEOUTS RESULT: PASS` (exit 0) or `FAIL` (exit 1). Its QEMU
execution status is **NOT RUN** here (`qemu-system-arm` is not installed).

## Software timers, task exit, and `qemu-timers-exit`

`kernel::timer::SoftwareTimer` is a static-safe handle bound on first successful
start to one of `MAX_SOFTWARE_TIMERS` (8) fixed scheduler slots. A start records
one-shot or periodic mode, a clamped period, a deadline, and a `fn(TimerId)`
callback; `stop` leaves the slot bound to the handle so a later start reuses it.
`PreemptScheduler::process_timers(now)` runs from `switch`, `switch_blocked`,
and `switch_from_idle`, firing expired callbacks with the kernel runtime locked
(so callbacks must be short and must not call kernel APIs). The Cortex-M
`preempt::Timer` wrapper checks interrupt context before taking the runtime lock.

`PreemptScheduler::can_exit_current` allows a running task to exit only when it
owns no mutex and has no event wait state. `preempt::try_exit`/`exit` record a
PendSV `Exit` action; `switch_exit` saves the outgoing SP, frees the `Schedule`
slot, resets all per-slot scheduler state (bounds, stack view, priorities, mutex
ownership, event state, CPU ticks), and selects the next task or idle. The
exiting stack remains owned by its `'static` allocation, so a later `spawn` with
a fresh static stack can safely reuse the task slot. The cooperative `Schedule`
path still never reclaims completed slots. `qemu-timers-exit` verifies timer
firing, stop/restart, mutex-owner exit rejection, and two replacement tasks
reusing the freed slot; it prints `QEMU-TIMERS-EXIT RESULT: PASS` (exit 0) or
`FAIL` (exit 1). Its QEMU execution status is **NOT RUN** here
(`qemu-system-arm` is not installed).

## Critical-task watchdog and `qemu-watchdog`

`kernel::watchdog::Watchdog<const N: usize>` is a fixed-capacity table of
critical-task entries (the runtime uses `MAX_WATCHDOG_TASKS = 8`). Each entry
stores a `TaskId`, timeout in ticks, last check-in tick, and deadline computed
with `kernel::time::deadline_after`; timeout zero and values above
`MAX_SLEEP_TICKS` are rejected so wraparound-safe comparison remains valid.
`cortex_m_arch::preempt::watchdog_register`/`watchdog_register_current`,
`watchdog_kick`/`watchdog_kick_current`, `watchdog_unregister`, `watchdog_info`,
and `watchdog_count` serialize through the runtime critical section. Registration
and unregistration are thread-only and reject interrupt and urgent context;
check-in is allowed from thread or kernel-aware interrupt context and rejects
urgent context. Task exit removes the exiting task's entry before its slot is
released, and `spawn` clears any stale entry for a reused slot.

The runtime polls the table from `preempt::on_tick` after the scheduler has
started. An urgent-context call still returns `UrgentContext` without recording
the tick or polling the watchdog. On an expired entry the tick hook builds a
`fault::WatchdogTimeoutInfo`, and `fault::report_watchdog_timeout` records
`KernelError::new(ErrorCode::WatchdogTimeout, task_id)` in `DIAGNOSTICS`,
invokes the installed `set_watchdog_timeout_reporter` hook, and then calls
`boot::system_reset()` (`SCB::sys_reset()`, requesting `SYSRESETREQ`). The
default firmware reporter prints `[WATCHDOG]` with fault/code, task ID,
timeout, last check-in, deadline, and detection tick.

`qemu-watchdog` runs two tasks: a higher-priority keeper that checks in every 3
ticks with a 50-tick timeout, and a lower-priority critical task with a 12-tick
timeout that checks in once after 2 ticks and then stops. Its custom timeout
reporter validates the timeout fields, diagnostics record, keeper entry, and
self-tests, writes a marker to a 4-byte `.uninit` RAM word that survives the
reset, and returns so the default path requests `SYSRESETREQ`. On the second
boot the image observes the marker, prints `QEMU-WATCHDOG RESULT: PASS`, and
exits 0. The watchdog is software polled from SysTick, not an independent
hardware watchdog. Its QEMU execution status is **NOT RUN** here
(`qemu-system-arm` is not installed).

## Robot motor demo: `robot_motor`

`kernel::motor` holds the hardware-independent demonstration logic:
`SimulatedEncoder` is an integer first-order motor/encoder plant (`command /
10` target velocity in counts per tick, velocity moves halfway to the target
each step, position advances by velocity); `MotorController` computes a
saturating proportional command from target and encoder position and latches
an emergency stop that forces zero output until explicitly cleared;
`FixedRateLoop` returns wraparound-safe tick waits aligned to a fixed period
and resynchronizes after a missed deadline.

`robot_motor` runs one 512-byte-aligned 4 KiB task at the default priority.
Each iteration samples the plant, updates the controller, advances the plant,
and sleeps for the fixed-rate loop's wait (5 ticks by default). On iteration 6
the task enters a kernel-aware `BASEPRI` critical section and pends urgent
Timer1, simulating an emergency-stop button. The urgent Timer1 handler runs
inside that critical section, stops/clears Timer1, records `BASEPRI`, and sets
static atomic `ESTOP_LATCHED`/`ESTOP_COUNT` values. It calls no kernel code and
touches no scheduler state. On the next iteration the control task observes the
latch, calls `MotorController::emergency_stop`, and commands zero for the
remaining iterations. The image verifies closed-loop progress before the stop,
fixed-rate intervals with no missed deadlines, urgent execution inside the
critical section with the expected `BASEPRI`, a single latched stop, zero
post-stop commands, and that the simulated plant coasts to zero velocity. It
prints `ROBOT-MOTOR RESULT: PASS` and exits 0 on success, or `FAIL` and exits
1. This is a QEMU functional demonstration, not a hardware motor driver or a
real-time claim. Its QEMU execution status is **NOT RUN** here
(`qemu-system-arm` is not installed).

## Motor safe state (`kernel::safety`) and `qemu-safe-state`

`kernel::safety::SafeState` is a hardware-independent latch over the reasons
`Boot`, `EmergencyStop`, `Fault`, `Panic`, `WatchdogExpiry`, `Reset`, and
`CommandTimeout`. The state starts latched at `Boot`; `arm()` succeeds only from
that boot state. While any reason is latched, `gate(command)` returns zero so
motor outputs stay off. `trip(reason)` records the first/strongest failure and
a persistent reason code; `clear_operator_latch()` only clears
`EmergencyStop` or `CommandTimeout` and leaves the state unarmed until an
explicit `arm()`. Fatal reasons (`Fault`, `Panic`, `WatchdogExpiry`, `Reset`)
remain latched until a fresh boot.

The Cortex-M fatal paths install a safe-state hook through
`cortex_m_arch::fault::set_safe_state_hook`; fault, panic, watchdog-expiry, and
reset paths call the hook before reporting/resetting. In `nano-rx` the hook
also freezes the persistent black box directly (without taking the kernel
mutex) so failure evidence cannot be overwritten.

`qemu-safe-state` runs four boots connected by `.uninit` stage/reason words. It
verifies boot-safe zero output, emergency-stop latching and operator
clear/re-arm, command timeout, a real `UsageFault`, a panic, a watchdog expiry,
and reset, with the installed safe-state hook recording the reason and forcing
zero motor output each time. It prints `QEMU-SAFE-STATE RESULT: PASS` and exits
0. Its QEMU execution status is **NOT RUN** here (`qemu-system-arm` is not
installed).

## Simulated two-wheeled robot (`kernel::robot`) and `qemu-robot`

`kernel::robot` provides safe Rust driver traits for motors, encoders, and a
distance sensor, deterministic simulated implementations, a two-wheeled plant,
and an integer `RobotController` shared by target and host. The controller
defaults are target 500 mm, gain 2, damping 1, balance 1, command timeout 25
ticks, and maximum command 1000. It is boot-safe (starts latched until armed),
gates commands through `SafeState`, and latches emergency stop, sensor fault,
and command timeout with zero outputs. The 30-step closed loop from 800 mm has
a fixed checksum `0x3A67_8A06`, final distance 505 mm, and left position 295.

The `nano-rx` robot task runs this simulation every 5 ticks and records every
step into the persistent black box. `qemu-robot` runs the same 30-step scenario
on MSP, checks the checksum, distance, position, and non-zero outputs, then
injects a distance-sensor fault and verifies `Fault` with zero outputs. It
prints `QEMU-ROBOT RESULT: PASS` and exits 0. Its QEMU execution status is
**NOT RUN** here (`qemu-system-arm` is not installed).

## Persistent robot black box (`kernel::blackbox`) and `qemu-blackbox`

`kernel::blackbox::BlackBox<const N: usize>` is a fixed-capacity ring buffer in
persistent RAM: a 52-byte header (magic, version, record size, capacity, count,
head, next sequence, frozen flag/reason, header CRC, records CRC, and geometry)
followed by `N` 52-byte records. Each record stores sequence, tick, left/right
encoder position/rate/velocity, distance, flags, arm request, command, motor
outputs, safe-state value, pre-step safe-state reason, and pre-step last
command tick (with `RECORD_FLAG_PRE_ARMED` and `RECORD_FLAG_PRE_LAST_COMMAND`
flags). `init` validates the header and record stream with CRC-32, preserves
valid evidence across reset (`.uninit`), and clears corrupt or incompatible
storage. `push` rejects records once frozen; `freeze` latches the first failure
reason and preserves the evidence; `clear` removes records and a latched
failure so recording can resume. Boot and reset map to no freeze reason, so
normal reset keeps the motors gated without freezing the recorder. The dump
writer emits a stable `BLACKBOX v2` text format with header/settings lines,
one line per record including `pre_armed`, `pre_safe`, and `pre_last_cmd`, and
`BLACKBOX END`. The measured RAM and CPU cost is 3,380 bytes for `BlackBox<64>`
and bounded CRC work (header 46 bytes, record 52 bytes, append push 98 bytes,
worst-case full-ring push 46 + 64 * 52 = 3,374 bytes); no runtime CPU figure is
claimed while QEMU is `NOT RUN`.

`qemu-blackbox` first boot records 8 normal steps plus one sensor-fault step
into a capacity-16 `.uninit` box (884 bytes plus a 4-byte stage marker = 888
bytes), storing the pre-step safety state in each record, freezes it with
`SensorFailure`, and verifies checksums and rejection of further pushes. After
reset, the second boot restores the box, verifies records, freeze reason, and
the recorded pre-step safety state survived, replays inputs exactly, checks a
changed gain reports first difference index 0, and exercises the dump writer.
It prints `QEMU-BLACKBOX RESULT: PASS` and exits 0. Its QEMU execution status is
**NOT RUN** here (`qemu-system-arm` is not installed).

## Replay, what-if, and the one-command demo

`kernel::replay` replays recorded inputs through the shared
`RobotController` and compares recorded motor outputs and safe-state values.
It seeds the controller from the pre-step safety state stored in the oldest
record (armed flag, latched reason, last command tick), so replay stays exact
after the ring wraps and the original arming step is gone. `replay_records`
accepts changed control settings and returns the first differing decision index
and details. What-if replay uses only the recorded sensor inputs, so it
documents that it cannot predict how the robot would then have moved. The host
`nano-replay` binary (`tools/replay`) verifies the header and record CRC-32
checksums, rejects altered dumps, accepts a dump embedded in a full terminal
transcript, prints the timeline, checks exact replay, and supports what-if
overrides such as `--gain`, reporting the first differing decision. It has 7
unit tests.

`tools/blackbox_demo.ps1` runs the complete one-command sequence against
`nano-rx`: it requests `blackbox demo`, waits for the robot to drive with
changing nonzero outputs, fail, crash, and reboot, captures the automatic
`BLACKBOX v2` dump, verifies `freeze_reason=SensorFailure` and the final
zero-output fault record, and runs `nano-replay` on it, requiring every record
to match and `BLACKBOX DEMO: PASS`. `tools/test_qemu.ps1` invokes this script
after the interactive product run and also replays the captured long-run and
demo dumps itself.

## Preemptive QEMU image: `qemu-mpu-local-arrays`

`qemu-mpu-local-arrays` boots through the shared preparation and 12 self-tests,
then spawns one task on a 512-byte-aligned static 4 KiB stack preceded by a
128-word (512-byte) sentinel region below the guard. Across stages driven by a
4-byte `.uninit` stage word, the task recurses with local byte arrays of 8, 16,
32, 64, 128, 192, and 256 bytes, writing each array on every level. Each stage
must fault in `MemManage` with `DACCVIOL`/`MMARVALID` and `MMFAR` inside the
512-byte guard; the custom fault reporter validates the active guard,
diagnostics, self-tests, and that the sentinel is unchanged before resetting
into the next stage. After the 256-byte stage it prints
`QEMU-MPU-LOCAL-ARRAYS RESULT: PASS` and exits 0. Its QEMU execution status is
**NOT RUN** here (`qemu-system-arm` is not installed).

## Cooperative executor (compatibility path)

The cooperative executor is kept working as a compatibility path, not as the
main API. It is unchanged by the preemptive work and receives no new features:
`Executor::step` still selects through `Schedule::pick_next` in round-robin
order. Scheduling state is separated from cooperative task storage so the
preemptive scheduler reuses it:

- `Schedule<const N: usize>` is the pure scheduling logic. It owns the
  per-slot `TaskState`, deadline tick, one-bit notification flag, occupancy,
  and round-robin cursor, and implements registration, notifications, deadline
  expiry, task selection, and action application. `Schedule::pick_next` is the
  cooperative round-robin selector; `Schedule::pick_next_with_priority` is a
  crate-internal highest-priority selector used only by `PreemptScheduler`. It
  stores no task objects and touches no hardware or clock.
- `Scheduler<'a, N>` is the cooperative storage wrapper. It pairs a
  `Schedule<N>` with `[Option<&'a mut dyn Task>; N]` and delegates all
  scheduling decisions to the `Schedule`.
- `Executor<'a, const N: usize>` owns a fixed `Scheduler<'a, N>`. There is no
  heap and no dynamic task creation.

Registration assigns IDs in registration order (`TaskId(0)`, `TaskId(1)`, ...).
When all `N` slots are occupied, `register` returns `Err(RegisterError::Full)`
without changing state. Completed slots are never reclaimed.

`Executor::step` returns:

- `StepOutcome::Ran(TaskId)` — one task was polled.
- `StepOutcome::NoTasks` — no tasks are registered.
- `StepOutcome::AllComplete` — at least one task is registered and all are
  complete.
- `StepOutcome::KernelError(KernelError)` — a scheduler invariant failed. The
  error is recorded in `DIAGNOSTICS` and returned; it is never silently ignored.

A scheduling pass:

1. Enters a critical section, drains ISR mailbox notifications, and updates
   diagnostics.
2. Reads `clock.now()`, updates timer diagnostics, and wakes sleeping tasks
   whose deadline has been reached.
3. Selects the next `Ready` task in round-robin order, marks it `Running`, and
   updates task diagnostics.
4. Leaves the critical section and calls `Task::poll` outside interrupt
   context.
5. Re-enters the critical section and applies the returned `TaskAction` through
   the scheduler.
6. If no task is ready but active tasks remain, enters idle with `WFI` (or the
   platform equivalent), rechecking readiness and wake signals to avoid lost
   wakeups.

### Task actions

- `Yield`: the task becomes `Ready` for its next round-robin turn.
- `Sleep { ticks }`: clamped to `MAX_SLEEP_TICKS` (`i32::MAX as u32 =
  0x7FFF_FFFF`); the deadline is anchored when the action is applied.
  `ticks == 0` behaves as `Yield`. A pending notification does not veto the
  sleep; it is preserved.
- `WaitNotification`: consumes a pending notification and stays `Ready`, or
  enters `Waiting` until notified.
- `Complete`: clears deadline and notification state and enters `Completed`.

`MAX_SLEEP_TICKS` ensures signed-difference deadline comparisons cannot be
broken by a sleep of `2^31` ticks or more. `ms_to_ticks`, `deadline_after`,
`clamp_sleep_ticks`, and scheduler application all enforce the bound.

### Notifications

`IrqSignal<N>` is an atomic, interrupt-safe mailbox of one pending bit per task.
ISRs call only `IrqSignal::notify(TaskId)`; they never touch the executor or
task objects. Multiple notifications coalesce into one pending flag.

- A notification to `Waiting` or `Sleeping` wakes the task (`Ready`).
- A notification to `Ready` or `Running` only sets the pending flag.
- A pending notification is consumed by `TaskContext::take_notification()` or
  by an immediately satisfied `WaitNotification`.
- Notifications to empty or completed slots are rejected.

## Diagnostics and fault model

`kernel::diag` provides:

- **`ErrorCode`** (`#[repr(u16)]`): detailed codes grouped as architecture
  (`0x01xx`), memory (`0x02xx`), task (`0x03xx`), scheduler (`0x04xx`), timer
  (`0x05xx`), interrupt (`0x06xx`), notification (`0x07xx`), platform
  (`0x08xx`), and fault/panic (`0x09xx`).
- **`FaultCode`** (`#[repr(u16)]`): high-level category:
  - `HardFault` (`0x0001`, fatal)
  - `InvalidTaskState` (`0x0002`, recoverable)
  - `SchedulerFailure` (`0x0003`, fatal)
  - `TimerFailure` (`0x0004`, fatal)
  - `StackOverflow` (`0x0005`, fatal)
  - `PoolExhausted` (`0x0006`, recoverable)
  - `PlatformInitFailure` (`0x0007`, fatal)
- **`KernelError { code, detail }`** with `severity()`, `fault_code()`,
  `is_fatal()`, and `is_recoverable()`. Severity is consistent with the mapped
  `FaultCode`.
- **Fault recording:** `record_error` updates the general error fields and, if
  the error is fatal, also updates the fault fields. Recoverable errors never
  overwrite the last fatal fault. `record_fault` always records a fatal fault,
  falling back to `FaultCode::HardFault` if the detailed code has no mapping.
- **Boot identification:** `AUTHOR`, `RELEASE_YEAR`, `KERNEL_VERSION`,
  `BUILD_ID`, and `write_boot_banner`.
- **`Diagnostics` / `DIAGNOSTICS`:** a global atomic block tracking scheduler
  steps, task polls, idle waits, notifications delivered, error count, last
  error, last fault code/error/detail, self-test summary, task count, current
  and last task, timer ticks, pending notifications, and up to 32 encoded task
  states.
- **`RuntimeDiagnostics`** (alias `DiagnosticsSnapshot`): a read-only snapshot
  returned by `DIAGNOSTICS.snapshot()`. It exposes `uptime_ticks`,
  `timer_ticks`, `scheduler_steps`, `task_polls`, `idle_waits` (and
  `idle_wait_count()`), `notifications_delivered`, `pending_notifications`,
  `error_count`, `last_error`, `last_fault_code`, `last_fault`, `task_count`,
  `current_task`, `last_task`, task states, and the stored self-test summary
  (`selftest: SelfTestSummary` plus flat `selftest_*` mirrors).
  `snapshot()` only loads atomics and never mutates scheduler or task state.
- **`write_diagnostics_report`:** prints uptime, task state, scheduler/poll/idle
  counters, timer ticks, notifications, errors, last error, last fault code,
  last fault, and self-test summary.
- **`reset_runtime_counters()`:** clears activity counters and task states after
  startup self-tests while preserving errors, faults, and the self-test summary.

## Self-tests

`kernel::selftest` provides a non-destructive, fixed-capacity framework:

- **`SelfTestId`**: stable identifier (`SelfTestId::new("...")`, `as_str()` /
  `name()`) with constants for the kernel cases.
- **`SelfTestCase { id, run, required }`**: required and optional constructors.
  Any failure prevents readiness; a skipped required test prevents readiness;
  a skipped optional test is tolerated.
- **`TestOutcome`**: `Passed`, `Failed { code, detail }`, or `Skipped`.
- **`SelfTestStatus`**: `Passed`, `Failed`, or `Skipped` (`TestStatus` alias).
- **`SelfTestResult { id, status, required, code, detail }`** (`TestRecord`
  alias).
- **`SelfTestReport`**: stores at most `MAX_SELFTESTS = 16` results in a fixed
  array. Overflow is counted as a failure. `status()` returns:
  - `SystemStatus::Fault` for any failure or overflow;
  - `SystemStatus::Degraded` for an empty report, no passes, or a skipped
    required test;
  - `SystemStatus::Ready` otherwise.
  `ready()` is true only for `Ready`.
- **`SelfTestRunner`**: owns the report and runs cases without exposing the live
  executor or scheduler to tests. `runner.run(cases, console)` (or the free
  `run` function) prints `[PASS]`, `[FAIL]` with code/detail, or `[SKIP]`, then
  prints `Tests Passed`, `Tests Failed`, `Tests Skipped`, and
  `System Status: READY|DEGRADED|FAULT`, and stores the summary in
  `DIAGNOSTICS`.

Each kernel case creates its own scratch executor, clock, and platform, so
running the suite does not touch the application scheduler.

### Kernel cases (`KERNEL_CASES`)

| Case | What it verifies |
| --- | --- |
| `kernel.empty_executor` | Empty executor returns `NoTasks` without idling. |
| `kernel.task_lifecycle` | Registration order, capacity exhaustion, round-robin polling, completion, `AllComplete`, completed slots not reused. |
| `kernel.round_robin` | Three yielding tasks run in `[0, 1, 2, 0, 1, 2]` order with no idle wait. |
| `kernel.notifications` | `IrqSignal` wake, coalescing, thread-context notify, rejected notification for an empty slot. |
| `kernel.sleep_semantics` | Zero-tick sleep yields; a pending notification does not veto sleep, is preserved, and is consumed after waking. |
| `kernel.sleep_clamp` | `u32::MAX` sleep clamps to `MAX_SLEEP_TICKS` and wakes at the clamped deadline. |

### MPS2 platform cases (`mps2_an386::selftest::CASES`)

| Case | What it verifies |
| --- | --- |
| `arch.vtor_stack_fpu` | VTOR equals the linked vector table, is 128-byte aligned, and lies in the code region; MSP is within RAM; FPU CP10/CP11 have full access. |
| `arch.critical_section` | PRIMASK is clear on entry; nested critical sections mask and restore correctly, including an already-masked state. |
| `memory.layout` | Linker symbols and section ordering are valid; at least 1 KiB remains before the stack; vector table SP/Reset entries and VTOR are correct. |
| `platform.uart` | UART0 TX_EN/RX_EN are set and `BAUDDIV >= 16`. |
| `timer.systick` | SysTick ENABLE/TICKINT/CLKSOURCE are set, reload matches, and a real SysTick interrupt advances time by at least 3 ticks. |
| `interrupt.timer0_nvic` | Timer0 IRQ 8 stays pending while PRIMASK is set, is delivered exactly once after unmasking, and the handler clears the source. |

All twenty-three images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
`nano-rx`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`,
`qemu-events-timeouts`, `qemu-timers-exit`, `qemu-mpu-guard`,
`qemu-mpu-recursion`, `qemu-mpu-local-arrays`, `qemu-watchdog`, `robot_motor`,
`qemu-safe-state`, `qemu-robot`, and `qemu-blackbox`) run all 12 cases
(6 kernel + 6 MPS2) at boot and require 12 passed, 0 failed, 0 skipped before
starting their scenario. The twenty-two regression/demo images print the full
banner, per-case lines, and final report;
`nano-rx` runs the same cases through a silent writer and prints only the
compact identification and `Boot self-tests: 12 passed, 0 failed` summary.

## Fault and panic reporting

`cortex_m_arch::boot::init()` enables configurable faults by setting
`SCB.SHCSR` bits `MEMFAULTENA` (16), `BUSFAULTENA` (17), and `USGFAULTENA` (18),
so `MemManage`, `BusFault`, and `UsageFault` report their own exception names
instead of escalating to `HardFault`.

Each fatal exception handler captures `CFSR`, `HFSR`, `MMFAR`, `BFAR`, `SHCSR`,
and, when exception stacking succeeded, the stacked exception frame (`R0`,
`R1`, `R2`, `R3`, `R12`, `LR`, `PC`, `xPSR`). When `CFSR.MSTKERR` is set, the
hardware failed to write the exception frame, so the handler does not read it
and reports `Exception : MemManage`, `Code : FaultMemManage`, with the stacked
register fields zeroed. `FaultInfo::write_to` prints:

```text
[FAULT]
Exception      : <HardFault|MemManage|BusFault|UsageFault>
Fault code     : <FaultCode> (0xNNNN)
Code           : <ErrorCode> (0xNNNN)
Stacked PC     : 0x........
Stacked LR     : 0x........
Stacked xPSR   : 0x........
R0             : 0x........  R1 : 0x........
R2             : 0x........  R3 : 0x........
R12            : 0x........
CFSR           : 0x........
HFSR           : 0x........
MMFAR          : 0x........
BFAR           : 0x........
SHCSR          : 0x........
```

`write_panic_report` prints `[PANIC]`, the source location when available, and
the panic message.

Stack-overflow detection from `PendSV` calls `fault::report_stack_overflow`.
It records `KernelError::new(ErrorCode::FaultStackOverflow, task_id)` in
`DIAGNOSTICS` (fault code `StackOverflow`, detail = task ID or `IDLE_TASK_ID`)
and passes a `StackOverflowInfo` to the installed overflow reporter.
`StackOverflowInfo::write_to` prints:

```text
[STACK OVERFLOW]
Fault code     : StackOverflow (0x0005)
Code           : FaultStackOverflow (0x0905)
Task ID        : <task id or 4294967295 for idle>
Saved PSP      : 0x........
Stack bounds   : [0x........, 0x........)
Canary         : 0x........ (expected 0xDEADBEEF)
Reason         : <CanaryCorrupted|StackPointerOutOfBounds>
```

After the reporter returns, the fatal-exit hook runs with status 1 (or the
core parks in `WFI` if none is installed).

All four fault vectors (`HardFault`, `MemManage`, `BusFault`, `UsageFault`) are
`global_asm!` trampolines that select MSP or PSP from `EXC_RETURN` and pass the
stacked-frame address as a raw pointer to the Rust handler. The handler checks
`CFSR.MSTKERR` before forming a frame reference, so a failed exception stacking
never dereferences an invalid frame and is reported as `MemManage` instead of
escalating to `HardFault`.

Firmware installs six hooks in `cortex_m_arch::fault`:

- `set_fault_reporter(fn(&FaultInfo))`
- `set_stack_overflow_reporter(fn(&StackOverflowInfo))`
- `set_watchdog_timeout_reporter(fn(&WatchdogTimeoutInfo))`
- `set_panic_reporter(fn(&PanicInfo<'_>))`
- `set_fatal_exit(fn(u32) -> !)`
- `set_safe_state_hook(fn(SafeStateReason))`

Fault, panic, and watchdog-expiry paths call the safe-state hook (and reset calls
it from `boot::system_reset` before resetting); in `nano-rx` that hook forces
zero motor output and freezes the black box directly. Each fatal
exception/overflow/panic path also records the fault in `DIAGNOSTICS` via
`record_fault`, calls the installed reporter, and then calls the fatal-exit hook
with status 1. If no exit hook is installed or the hook returns, the core parks
in `WFI`. The `qemu-m3` firmware installs `mps2_an386::semihosting::exit`, which
propagates the exit status to QEMU.

The watchdog timeout path is separate from the fatal-exit path:
`fault::report_watchdog_timeout` records
`KernelError::new(ErrorCode::WatchdogTimeout, task_id)` (fault code
`WatchdogTimeout`, `0x0008` / `0x0A01`), passes a `WatchdogTimeoutInfo` to the
watchdog reporter, and if the reporter returns, calls `boot::system_reset()` so
the core resets via `SYSRESETREQ`. `WatchdogTimeoutInfo::write_to` prints:

```text
[WATCHDOG]
Fault code     : WatchdogTimeout (0x0008)
Code           : WatchdogTimeout (0x0A01)
Task ID        : <task id>
Timeout        : <ticks> ticks
Last check-in  : <ticks> ticks
Deadline       : <ticks> ticks
Detected at    : <ticks> ticks
```

## Boot sequence (all images)

| Stage | Behavior |
| --- | --- |
| 1. Reset | `cortex-m-rt` copies `.data` from its load image to RAM, zeroes `.bss`, enables the FPU, and calls `main`. |
| 2. Architecture | `cortex_m_arch::boot::init()` takes core peripherals, writes VTOR with `__vector_table` plus `DSB`/`ISB`, enables configurable faults, sets `PendSV` priority to `0xFF`, configures `FPCCR` (`ASPEN = 1`, `LSPEN = 0`), returns core peripherals. |
| 3. Console and hooks | UART0 is initialized, fault/stack-overflow/watchdog-timeout/panic reporters and semihosting exit are installed, and the boot banner is printed. |
| 4. Timebase and self-tests | SysTick starts at 1 ms; the 6 kernel + 6 MPS2 platform cases run. |
| 5. Readiness gate | `report.ready()` must be true. Otherwise the report has printed `System Status: FAULT` or `DEGRADED`; `BOOT FAILED` is printed and QEMU exits 1 without starting the scheduler. |
| 6. Diagnostics reset | `DIAGNOSTICS.reset_runtime_counters()` clears activity counters and task states while keeping the self-test summary. |
| 7. Scenario | SysTick restarts at tick 0. `qemu-m3` runs the six-task cooperative scenario; `nano-rx` enables the UART0 RX interrupt, spawns six tasks (shell, heartbeat, worker, demo producer, demo consumer, robot), prints `NANO-RX READY` and the prompt, and runs interactively until `shutdown` exits QEMU with status 0 or `reboot` resets the chip; the other preemptive images spawn two tasks (four in `qemu-preempt-priority`, four in `qemu-preempt-mutex`, two in `qemu-preempt-queue`, two in `qemu-preempt-isr-sleep`, one executor task running two async futures in `qemu-async-exec`, two C tasks on static 1024-word C stacks plus one C task on the 208-word minimum stack and a 208-word validation stack in `qemu-capi`, two initial tasks plus replacement tasks in `qemu-timers-exit`, two tasks that switch the active MPU guard and fault on a guard write in `qemu-mpu-guard`, one task that recurses to the bottom of its stack and triggers a `MemManage`/`MSTKERR` exception-stacking fault in `qemu-mpu-recursion`, one task that recurses with local arrays 8-256 bytes across resets in `qemu-mpu-local-arrays`, a keeper task plus a critical task whose missed check-in triggers the watchdog reset path in `qemu-watchdog`, one fixed-rate motor-control task with an urgent Timer1 emergency stop in `robot_motor`, one watchdog task exercising safe-state reasons across four boots in `qemu-safe-state`, while `qemu-robot` and `qemu-blackbox` run single-threaded on MSP) and enter the first through `SVCall`/`PendSV` (yield, 1 ms slicing, sleep/wake with idle `WFI`, intentional canary damage, MPU guard switching and `MemManage` fault, real-recursion exception-stacking guard fault, local-array guard coverage, fixed-priority preemption with idle `WFI`, mutex priority inheritance with nested locks, blocking queue/ISR send, ISR send preserving a recorded sleep, Timer0-woken async futures, event/timeout waits, software-timer callbacks with task exit/slot reuse, watchdog timeout with report and reset, robot motor control with urgent latched emergency stop, safe-state reasons, deterministic robot simulation, persistent black-box replay, or C ABI tasks exercising every ABI function). Each exit-based image prints its checks, its `RESULT: PASS`/`FAIL` marker, and exits 0/1 (the overflow image's custom reporter exits 0 only after validating the overflow report; `qemu-watchdog` validates the timeout in its reporter and exits 0 on the second boot after the reset; `qemu-capi` also requires zero kernel errors). |
| 8. Fatal error | Structured `[FAULT]`/`[STACK OVERFLOW]`/`[PANIC]` report, diagnostics record, then semihosting nonzero exit (or park in `WFI`). Never returns. A watchdog timeout instead records `[WATCHDOG]` and requests `SYSRESETREQ` after the reporter returns. |

## MPS2 AN386 platform details

- **Memory:** `platforms/mps2-an386/memory.x`: `FLASH` 4 MiB at `0x0000_0000`
  (ZBT SSRAM1), `RAM` 4 MiB at `0x2000_0000` (ZBT SSRAM2&3). Initial MSP is
  `0x2040_0000`.
- **Vector table:** 16 core exceptions + 32 external interrupts = 48 entries
  (`0x00c0` bytes). `device.x` supplies weak handler aliases;
  `src/vectors.rs` defines `__INTERRUPTS`; `src/interrupt.rs` declares handler
  names. IRQ 0 is `UART0RX`, IRQ 1 is `UART0TX`, and IRQ 8 is `TIMER0`.
- **UART0:** base `0x4000_4000`; `DATA` at `0x00`, `STATE` at `0x04`
  (`TXFULL` bit 0, `RXFULL` bit 1, `TXOVERRUN` bit 2, `RXOVERRUN` bit 3),
  `CTRL` at `0x08` (`TX_EN` bit 0, `RX_EN` bit 1, `TX_INTEN` bit 2,
  `RX_INTEN` bit 3, `TXO_INTEN` bit 4, `RXO_INTEN` bit 5), `INTSTATUS` at
  `0x0C` (`TX` bit 0, `RX` bit 1, `TXO` bit 2, `RXO` bit 3, write-one-to-clear),
  `BAUDDIV` at `0x10` (minimum 16). `init()` writes `BAUDDIV = 16` and
  `CTRL = TX_EN | RX_EN`; TX polls `TXFULL` and writes `DATA`. `\n` expands to
  `\r\n`. `uart::with_console` runs a closure with interrupts masked so
  preemptive tasks cannot interleave console output. `enable_rx_interrupt()`
  sets `RX_INTEN` while preserving TX/RX enables; `nano-rx` uses it and
  provides the `UART0RX` handler. Reading `DATA` clears `RXFULL`; `INTSTATUS.RX`
  and `STATE.RXOVERRUN` are cleared by writing 1. Other images keep RX
  interrupt-disabled and never link the RX queue.
- **SysTick:** 25 MHz processor clock, `SYST_RVR = 24_999`, 1 ms tick.
- **Timer0:** base `0x4000_0000`; `CTRL` at `0x00` (`EN` bit 0, `IRQEN` bit 3),
  `VALUE` at `0x04`, `RELOAD` at `0x08`, `INTSTATUS` at `0x0C` (IRQ bit 0),
  `INTCLEAR` at `0x10`. The self-test uses `reload = 2_500`.
- **Semihosting:** `bkpt 0xAB` with `SYS_EXIT` (0x18) for status 0 and
  `SYS_EXIT_EXTENDED` (0x20) with `[0x20026, status]` for nonzero status. QEMU
  must be started with semihosting enabled.
- **Constants:** `ARCHITECTURE_NAME = "ARM Cortex-M4F"`,
  `PLATFORM_NAME = "QEMU ARM MPS2 AN386 (Cortex-M4)"`.

### `qemu-m3` scenario

The scenario registers six tasks in `Executor::<8>`:

| Task | ID | Behavior |
| --- | --- | --- |
| `OrderTask` A | 0 | Logs `0`, yields, logs `0`, completes. |
| `OrderTask` B | 1 | Logs `1`, yields, logs `1`, completes. |
| `SleepScenarioTask` | 2 | Records start tick, sleeps 5 ticks, records wake tick, completes. |
| `PendingSleepTask` | 3 | Receives a thread-context notification before first poll; ignores it and sleeps 5 ticks; after waking confirms `has_notification()` and consumes it, then completes. |
| `NotifyWaitTask` | 4 | Waits for SysTick-posted notifications, consumes each, completes after 3. |
| `DiagnosticsTask` | 5 | Prints a runtime diagnostics snapshot from task context, then completes. |

`SysTick` advances time and, while `SCENARIO_ACTIVE` is true, posts a
notification to task 4 every 2 ticks. `TIMER0` calls
`mps2_an386::selftest::timer0_isr()`, which stops Timer0, clears the interrupt,
and records delivery.

The scenario verifies:

- no kernel error and zero diagnostics errors/faults;
- poll order `[0, 1, 0, 1]`;
- sleep delta in `5..=6` ticks (apply-time deadline allows one tick);
- the pending notification was preserved across sleep and consumed;
- exactly 3 notifications reached task 4;
- all six tasks are `Completed`;
- diagnostics activity counters, task count 6, pending notifications 0;
- the self-test summary is preserved after `reset_runtime_counters` (12 passed,
  0 failed, 0 skipped).

Only if every check passes does it print `QEMU-M3 RESULT: PASS` and exit 0;
otherwise it prints `QEMU-M3 RESULT: FAIL (stage N)` and exits 1.

## Unsafe inventory

The `kernel` crate has **no `unsafe`** and enforces this with
`#![forbid(unsafe_code)]`. Every `unsafe` block in the workspace has an adjacent
safety comment.

| Location | Unsafe operation | Why it is sound / boundary |
| --- | --- | --- |
| `arch/cortex-m/src/lib.rs` | `unsafe fn set_vector_table` writing `SCB.VTOR` | Single architecture boundary for VTOR. Caller passes a valid, 128-byte-aligned, persistent vector table before interrupts are enabled. |
| `arch/cortex-m/src/boot.rs` | `Peripherals::steal()`; calling `set_vector_table` with `&__vector_table`; `FPCCR` read-modify-write; `SCB::set_priority` for configurable faults/DebugMonitor/SVCall (`0x00`), SysTick (`0x80`), and PendSV (`0xFF`) | `boot::init` runs once at startup before any other code takes core peripherals; `__vector_table` is supplied by `link.x` at the platform code base, aligned, and persistent. `FPCCR` write changes only ASPEN/LSPEN; each priority write changes only that exception's priority field. |
| `arch/cortex-m/src/context.rs` | `global_asm!` PendSV/SVCall/start-first-task context switch and BASEPRI/PRIMASK register writes | Assembly only saves/restores the documented task frame on PSP/MSP, reads/writes PSP/BASEPRI/PRIMASK, and calls the Rust scheduler with a saved PSP; `PendSV` has lowest priority, `SVCall` clears `BASEPRI`, and the start transition never raises `PRIMASK`. |
| `arch/cortex-m/src/preempt.rs` | `UnsafeCell` runtime cell with `unsafe impl Sync`; static scheduler/pending-action/idle-context access; calling `nano_rx_start_first_task`; volatile canary read at the low end of a recorded usable stack; inline `mrs xpsr`/`mrs basepri` in `interrupt.rs` helpers | Single-core Cortex-M: every runtime access goes through `with_runtime`, which holds a kernel-aware `BASEPRI` critical section (`0x80`), including PendSV and kernel-aware interrupt-context queue sends; the non-reentrant PendSV handler also enters through that critical section. Urgent handlers are rejected before borrowing the runtime or receive neutral read-only values. The idle frame is built by `kernel::context` on the runtime's 512-byte-aligned static 1 KiB usable stack (plus 128-word guard). The start assembly is called once with a frame built on a persistent task stack. Stack bounds and guards come from a `&'static mut [u32]` moved into `spawn` or the runtime's static idle stack, so the canary word and 512-byte guard remain valid and owned for the life of the program. `mrs xpsr`/`mrs basepri` only read status registers to inspect IPSR and the active mask. |
| `arch/cortex-m/src/mpu.rs` | Fixed memory-mapped `MPU::PTR` access; volatile writes/reads of `CTRL`, `RNR`, `RBAR`, and `RASR` | Cortex-M4 core peripheral on a single-core target. Only MPU region 0 is used for the active stack guard; writes occur at task start with interrupts masked or in `PendSV` with no task running on PSP. The guard base comes from a validated `StackGuard` (512-byte aligned) and attributes are the fixed 512-byte no-access/XN encoding; `PRIVDEFENA` keeps the privileged default map for all other memory. |
| `firmware/src/preempt_test.rs` | `global_asm!` register probes and calls into them | Assembly loads/checks `r4`..`r11` and `s16`..`s31`, reads 16 words from the static `FP_PATTERN`, preserves all callee-saved registers it uses, keeps the stack 8-byte aligned, and calls only `nano_rx_yield_now` (or spins while preemptible). |
| `arch/cortex-m/src/waker.rs` | `Waker::from_raw` with a static `RawWakerVTable`; raw pointer-to-`AsyncWakerData` casts in the vtable wake functions | `AsyncWakerData::waker` requires `&'static self` and the descriptor is stored in a `static`, so the data pointer remains valid for every clone and use. Clone only copies the pointer and drop is a no-op, so there is no allocation or deallocation. Wake functions only read the static descriptor, reject urgent interrupt context before marking anything, otherwise set a bit in its `WakeSet` and call `preempt::signal_async_wake()`. An urgent wake is rejected completely (no `WakeSet` bit and no runtime signal), and the queue also returns `QueueError::UrgentContext` without touching scheduler state. `qemu-irq-priority` exercises this rejection from its urgent Timer1 handler. |
| `firmware/src/bin/qemu-preempt-yield.rs`, `qemu-preempt-slice.rs`, `qemu-preempt-sleep.rs`, `qemu-preempt-overflow.rs`, `qemu-preempt-priority.rs`, `qemu-preempt-mutex.rs`, `qemu-preempt-queue.rs`, `qemu-preempt-isr-sleep.rs`, `qemu-async-exec.rs`, `qemu-events-timeouts.rs`, `qemu-timers-exit.rs`, `qemu-mpu-guard.rs`, `qemu-mpu-recursion.rs`, `qemu-mpu-local-arrays.rs`, `qemu-watchdog.rs`, `robot_motor.rs`, `qemu-safe-state.rs`, `qemu-robot.rs`, `qemu-blackbox.rs`, `nano-rx.rs`, `qemu-irq-priority.rs`, `robot_app.rs` | `static mut` task stacks borrowed with `addr_of_mut!` as `&'static mut [u32]` (four in `qemu-preempt-mutex`, six in `nano-rx`); in the overflow image, a raw pointer to the canary word (word 128, above the guard) of `STACK_A` is written once by task A; in `qemu-mpu-guard`, task A deliberately writes the first word of its own no-access guard; in `qemu-mpu-recursion` and `qemu-mpu-local-arrays`, a static 128-word sentinel array below the guarded stack is filled/read with volatile accesses and inline asm sets PSP 16 bytes above the guard before `WFI`; in `qemu-watchdog`, `qemu-mpu-local-arrays`, and `qemu-safe-state`, volatile reads/writes of `.uninit` stage/reset words observe RAM preserved across reset; `qemu-blackbox` and `robot_app.rs` hold a persistent `BlackBox` in `.uninit` behind an `UnsafeCell`/mutable static with a kernel mutex for task access and a direct safe-state-hook freeze path; the queue, ISR-sleep, async-exec, and IRQ-priority images call `NVIC::unmask` for Timer0 after the platform self-test masked it; `qemu-irq-priority` also unmasks urgent Timer1; `robot_motor` unmasks urgent Timer1 and pends it synchronously from inside a kernel critical section; `nano-rx` calls `NVIC::unmask` for UART0RX (IRQ 0) | Each image runs once; each static 512-byte-aligned 4 KiB stack is borrowed exactly once and moved into `preempt::spawn`, which requires a `'static` borrow and owns it for the rest of the program (in `qemu-timers-exit`, the two replacement stacks are borrowed inside the single-run controller task when spawning replacement tasks). The overflow image's pointer is recorded before the move and is used only by task A to overwrite its own canary deliberately after `spawn` has returned; the guard image's raw guard base is recorded before the move and written only by task A to verify that the MPU faults before the store completes. The recursion/local-array images' sentinel regions are disjoint from the moved stack slices and are read only by the fatal fault reporter; their raw stack bases are recorded before the move, and the recursive tasks park PSP 16 bytes above the guard without returning. The watchdog/local-array/safe-state `.uninit` words are dedicated statics outside `.data`/`.bss`, accessed only through volatile reads/writes to carry validated state across resets. The persistent black boxes are single-owner `.uninit` statics: task access is serialized by a kernel mutex, and the safe-state hook freezes them directly without taking the mutex (no blocking in a fatal path); `init` runs once at boot before any task exists. The queue, ISR-sleep, async-exec, and IRQ-priority images' `NVIC::unmask` enables only the Timer0/Timer1 lines each owns, and the handlers clear their timers and never unmask other interrupts. `qemu-async-exec`'s Timer0 handler only stops/clears the timer, sets a static event flag, and calls a static `AsyncWakerData` waker, which marks a wake bit and signals the async wake queue. `qemu-events-timeouts`'s Timer0 handler stops the one-shot timer, sets/clears static event bits, and checks interrupt-context rejection. `qemu-timers-exit` borrows each of its four static stacks once, exits the initial LOW task, and reuses its slot for two replacement tasks with the other two static stacks. `qemu-irq-priority`'s second 4 KiB static stack is passed only to `spawn` from the urgent Timer1 handler to verify `SpawnError::UrgentContext` before any stack access. `qemu-mpu-guard`'s Timer0 handler only forwards SysTick ticks; its fault reporter validates the MemManage fault fields and guard state. `qemu-mpu-recursion`'s and `qemu-mpu-local-arrays`'s fault reporters validate the MemManage/`MSTKERR` report, active guard, diagnostics, self-tests, and unchanged below-guard sentinel. `qemu-watchdog`'s SysTick handler forwards ticks to the kernel and its custom watchdog reporter validates timeout fields, diagnostics, the healthy keeper entry, and self-tests before returning to the `SYSRESETREQ` path. `robot_motor`'s urgent Timer1 handler calls no kernel code: it stops/clears Timer1, reads `BASEPRI`, and sets static atomic stop-latch values; the control task verifies urgent execution inside its kernel critical section and then latches zero motor output. `nano-rx` defines the `UART0RX` handler, owns IRQ 0, and enables `CTRL.RX_INTEN` only after boot self-tests; the handler only drains UART0 into the static RX queue and counts loss. |
| `capi/src/lib.rs` | Raw-pointer validation and conversion to references/slices for C-owned mutex, queue, stack, and out-parameter storage; `ptr::write` into C storage; transmute of a validated odd Thumb entry address to `extern "C" fn(u32) -> !` | C callers cannot use Rust's `unsafe` marker, so exported functions validate NULL, 512-byte stack alignment, 208-word minimum stack size, `INT32_MAX` byte bound, address wrap, and Thumb bit before any dereference. The header requires C objects and stacks to be valid, writable, exclusively owned, and permanent for the program lifetime; Rust const asserts verify C storage size/alignment matches `Mutex`/`Queue<8>` and the stack constants match `kernel::stack`. No reference outlives one ABI call, no mutable reference to the C object is created, and every failure returns a status before touching memory. |
| `firmware/src/bin/qemu-capi.rs` | `NVIC::unmask` for `Interrupt::Timer0` and `Interrupt::Timer1`; calls to C functions `qemu_capi_demo_run`, `qemu_capi_timer0_isr`, and `qemu_capi_timer1_isr` | The platform self-test masked Timer0 before returning and no earlier code enabled Timer1; this image owns both lines, pends them only synchronously from C tasks, and its handlers clear their timers and call the C hooks. The Timer0 hook uses only kernel-aware interrupt-safe ABI; the urgent Timer1 hook checks urgent-context rejection and writes volatile flags. The C functions are linked from the C demo object compiled for the same Cortex-M4 hard-float ABI; `qemu_capi_demo_run` never returns and the hooks do not panic or re-enter the Rust handlers. |
| `arch/cortex-m/src/fault.rs` | `SHCSR` write in `enable_configurable_faults`; `transmute` of stored reporter/exit hook pointers; `&*SCB::PTR` reads; raw-pointer `&*frame` read only when `CFSR.MSTKERR` is clear; `global_asm!` fault trampolines | Called once at boot before interrupts; only the three enable bits are set. Hooks are stored only as valid function pointers and read with acquire ordering. SCB is a fixed core peripheral and only status registers are read. Trampolines only pass the stacked-frame address; the handler checks `MSTKERR` and a null pointer before forming a frame reference, so a failed exception stacking never dereferences the invalid frame. |
| `platforms/mps2-an386/src/lib.rs` | `unsafe impl InterruptNumber for Interrupt` | `Interrupt` is a fieldless enum of distinct MPS2 external interrupt numbers; `UART0RX = 0`, `UART0TX = 1`, `Timer0 = 8`, and `Timer1 = 9` match QEMU's wiring. |
| `platforms/mps2-an386/src/uart.rs` | Volatile MMIO reads/writes to UART0 (TX, RX, control, interrupt status, overrun clear) | Fixed MPS2 AN386 peripheral at documented offsets; TX writes only after `TXFULL` clears; RX reads only drain `DATA`/`STATE`/`INTSTATUS`, and W1C writes clear only the selected interrupt/overrun bits. |
| `platforms/mps2-an386/src/timer.rs` | Volatile reads of `SYST_CSR`/`SYST_RVR`/`SYST_CVR` for self-tests | Fixed core peripheral registers, read-only. |
| `platforms/mps2-an386/src/timer0.rs` | Volatile MMIO reads/writes to Timer0 | Fixed MPS2 AN386 peripheral at documented offsets; control/clear registers only. |
| `platforms/mps2-an386/src/timer1.rs` | Volatile MMIO reads/writes to Timer1 | Fixed MPS2 AN386 peripheral at documented offsets (`0x4000_1000`); control/clear registers only. |
| `platforms/mps2-an386/src/semihosting.rs` | `bkpt 0xAB` semihosting call with `SYS_EXIT`/`SYS_EXIT_EXTENDED` | Documented 32-bit Cortex-M semihosting ABI; parameter block is valid for the call; used only by the QEMU firmware. |
| `platforms/mps2-an386/src/selftest.rs` | `&*SCB::PTR` reads; `interrupt::free`/`disable`/`enable`; volatile vector-table reads; `NVIC::unmask` | Self-tests own the tested state and restore `PRIMASK`/NVIC mask before returning; SCB and vector table are fixed readable core/memory locations. |
| `platforms/mps2-an386/src/vectors.rs` | `unsafe extern "C" fn()` in the `Vector` union | Standard Cortex-M vector table representation; handlers are provided by `device.x` aliases or firmware overrides. |

## Dependencies and Cargo layout

| Dependency | Version | Role |
| --- | --- | --- |
| `kernel` | local | Hardware-independent, zero-unsafe kernel. |
| `cortex-m-arch` | local | Cortex-M architecture support, compiled only for bare-metal ARM. Depends on `kernel`, `cortex-m`, and `cortex-m-rt`; `kernel` does not. |
| `mps2-an386` | local | MPS2 AN386 platform drivers and self-tests, compiled only for bare-metal ARM. Depends on `kernel`, `cortex-m`, and `cortex-m-arch` (the timer driver resets the kernel tick baseline through `cortex_m_arch::preempt::reset_tick`). |
| `capi` | local | C ABI (`nano_rx_capi`) over the Cortex-M preemptive runtime, compiled only for bare-metal ARM; header in `include/nano_rx.h`, build-time C11 layout probe via `arm-none-eabi-gcc`. |
| `qemu-m3` | local | The single firmware package in `firmware/`; binaries `qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`, `qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`, `qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, `nano-rx`, `robot_motor`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`, `qemu-events-timeouts`, `qemu-timers-exit`, `qemu-mpu-guard`, `qemu-mpu-recursion`, `qemu-mpu-local-arrays`, `qemu-watchdog`, `qemu-safe-state`, `qemu-robot`, and `qemu-blackbox`. |
| `nano-replay` | local | Host replay/what-if CLI in `tools/replay/`; depends on `kernel`, parses black-box dumps and transcripts, verifies header/record checksums, and has 7 unit tests. |
| Arm GNU Toolchain | 16.2.Rel1 (`arm-none-eabi-gcc 16.2.1`) | Build-time C compiler/archiver for the C ABI layout probe and `firmware/csrc/qemu_capi_demo.c`; located by `tools/build.ps1` or `ARM_NONE_EABI_GCC`/`ARM_NONE_EABI_AR`. |
| `cortex-m` | 0.7.10 | Core peripherals (`SCB`, `SYST`, `NVIC`), barriers, `interrupt::free`, `WFI`. |
| `cortex-m-rt` | 0.7.7 | Vector table, reset handler, `.data`/`.bss` initialization, FPU enable, `#[entry]`, `#[exception]`, `link.x`. The `device` feature includes `device.x`. |

- **No allocator, HAL, Embassy, RTIC, logging crate, or STM32 PAC.**
- **Host vs firmware targets:** `.cargo/config.toml` has no default target, so
  `cargo test --workspace --locked` runs host tests. The firmware binary uses
  `required-features = ["firmware"]` and is built for `thumbv7em-none-eabihf`
  by `tools/build.ps1`.
- **No host test harness for `mps2-an386` or the firmware binaries:** they set
  `test = false`, `doctest = false`, `bench = false` so host workspace builds do
  not link ARM-only code.
- **Diagnostics in `.data`:** `DIAGNOSTICS` has nonzero initial values
  (`u32::MAX` task sentinels and `u8::MAX` task-state slots), so it is placed in
  `.data` (108 bytes, plus 4 bytes each in `qemu-preempt-overflow` and
  `qemu-preempt-priority` for their `u32::MAX` sentinel atomics; 32 bytes in
  `qemu-preempt-mutex` for four 8-byte static mutexes; 12 bytes each in
  `qemu-irq-priority` and `qemu-events-timeouts` for an 8-byte mutex and a
  4-byte timer handle; 20 bytes in `nano-rx` for `BLACKBOX_LOCK`, `DEMO_LOCK`,
  and `SHELL_TIMER`; 16 bytes in `qemu-timers-exit` for an 8-byte mutex and two
  4-byte timer handles; and 4 bytes in `qemu-watchdog` for a task-ID atomic)
  with a load image in the code region that `cortex-m-rt` copies to RAM before
  `main`. Five images place persistent state in `.uninit`: `nano-rx` 3,384
  bytes (`BlackBox<64>` 3,380 + 4-byte demo stage), `qemu-blackbox` 888 bytes
  (capacity-16 box 884 + 4-byte stage), `qemu-safe-state` 8 bytes
  (stage/reason), `qemu-mpu-local-arrays` 4 bytes (stage), and `qemu-watchdog`
  4 bytes (reset marker).
- **No heap:** tasks, executors, diagnostics, and self-test reports are
  fixed-size values.
- **Abort on panic:** release profile uses `panic = "abort"`, `opt-level = "z"`,
  `lto = true`, `codegen-units = 1`, `debug = true`. The `cortex-m-arch` panic
  handler records `ErrorCode::Panic` as a fatal fault, prints `[PANIC]`, and
  invokes the fatal-exit hook (or parks in `WFI`).

## Limitations

- The main preemptive API supports fixed task priorities (highest ready
  priority first, round-robin among equal priorities, idle below every task),
  yield, SysTick time slicing, tick-based sleep, a blocking mutex with nested
  locking and transitive priority inheritance, and a fixed-size blocking
  message queue with ISR-safe non-blocking send. There is no priority aging,
  no recursive mutex ownership, and no notification-based preemptive blocking
  yet. A higher-priority task that is always ready can still starve
  lower-priority tasks when it is not waiting on a mutex or queue.
- The cooperative compatibility executor (`qemu-m3`) remains round-robin: a
  task that loops forever in `poll` hangs the system, and cooperative tasks
  have no priorities, mutexes, or queues.
- Preemptive tasks have fixed static 4 KiB stacks (128 words of 512-byte MPU
  guard plus 896 usable words) with a canary at word 128 and recorded usable
  bounds; the built-in idle task has a 1 KiB usable stack plus its own 512-byte
  guard (384 words / 1,536 bytes total). `PendSV` reprograms MPU region 0 for
  the running task and checks the outgoing canary/bounds. A write into the guard
  faults in `MemManage` before the write completes, local arrays up to 256 bytes
  plus compiler overhead are covered by the 512-byte guard, and exception
  stacking that reaches the guard faults with `MSTKERR` reported as `MemManage`
  without reading the missing frame; the guard protects only that 512-byte
  region, so a write elsewhere outside the stack is not isolated by this
  scheme, and a very large local frame can skip over the guard in one
  stack-pointer adjustment.
  The canary/PSP check remains after-the-fact detection for canary damage,
  out-of-bounds PSP, or such a skipped guard. Fill-pattern peak stack use is
  available through `preempt::task_info` and shown by `nano-rx` `tasks`, but
  cross-image runtime stack measurements have not been collected. Cooperative
  tasks share the main stack.
- Urgent interrupts (`0x40`) are never masked by kernel critical sections, so
  urgent handlers must be short and self-contained: no kernel calls, no
  scheduler or console access, and no reliance on kernel state. The kernel
  detects urgent context and returns errors/neutral values, but this is a
  programming-discipline boundary, not memory protection; an urgent handler
  that writes shared memory directly is not prevented by the kernel.
- No interrupt-latency or real-time guarantee is claimed. Priority ordering and
  masking behavior are structural properties of the `BASEPRI`/NVIC
  configuration, not measured worst-case latency bounds.
- Preemptive task slots are released by task exit (`preempt::try_exit` /
  `nano_rx_task_exit`) and can be reused by a later spawn with clean state; the
  exiting task's static stack remains permanently owned. Cooperative executor
  slots and completed async executor slots are not reclaimed. Capacity is fixed
  at compile time (`PreemptScheduler` supports up to 8 tasks). The C ABI uses
  the same static model: C mutex/queue/event/timer objects and task stacks must
  remain valid for the program lifetime, and `qemu-capi` reserves two 4 KiB C
  task stacks, two 256-word stacks (ephemeral and holder tasks), a 208-word
  minimum-stack task, and a 208-word validation stack in `.bss`.
- The motor safe-state supervisor and simulated two-wheeled robot are
  hardware-independent models: the motor/encoder/distance-sensor drivers are
  deterministic simulations, not physical hardware drivers, and no real-time
  motion or safety-certification claim is made. The black box is a fixed
  64-step ring in persistent `.uninit` RAM; it does not persist across power
  loss or survive corrupt RAM. Boot and normal reset do not freeze it; after a
  failure it rejects new records until `blackbox clear` or a fresh run. What-if
  replay uses only the recorded sensor inputs and cannot predict how the robot
  would then have moved. Runtime CPU/jitter cost of the
  recorder is not measured while QEMU is `NOT RUN`; only bounded CRC work is
  reported.
- The async executor has fixed compile-time capacity (`N <= 32`), borrows
  pinned futures for the lifetime of the executor, never reclaims completed
  slots, and only runs inside one preemptive task; it is not a replacement for
  the preemptive scheduler and does not provide preemptive task notifications.
  Its `Waker` is valid only for a `'static` `AsyncWakerData` descriptor, and
  urgent interrupts cannot wake it through the kernel wake channel.
- Notifications are binary/coalescing and are not yet wired to preemptive task
  blocking; preemptive sleep is tick-deadline based only.
- No dynamic memory or dynamic task creation. The C ABI exposes the static
  task/mutex/queue/event/timer/watchdog operations and a single queue capacity
  (8).
- UART0 RX is interrupt-driven only in `nano-rx` (a fixed 64-entry queue,
  64-byte line buffer, and the command forms listed above); there is no
  general logging framework, filesystem, networking, or a hardware motor-control driver (the `robot_motor` image is a simulation demo).
- CPU usage is tick-based (1 ms virtual SysTick resolution) and attributed at
  context switches; it is not a cycle-accurate profile and QEMU virtual time is
  not wall-clock time. The system provides no real-time guarantees.
- Periodic SysTick wakes `WFI` every millisecond while idle; no tickless or
  one-shot low-power mode.
- Faults are fatal and reported only; there is no recovery. The MPU guard
  prevents a write into the 512-byte region below the running stack and faults
  in `MemManage`; local arrays up to 256 bytes plus compiler overhead are
  covered; exception stacking into the guard sets `MSTKERR` and is reported as
  `MemManage` without reading the failed frame. The `PendSV` canary/PSP checks
  still detect deliberate canary damage, an out-of-bounds saved PSP, or a very
  large local frame that skips over the guard after the fact. Neither mechanism
  prevents writes to other memory outside the stack. Motor safe-state latching
  is software gating, not hardware-enforced motor power isolation.
- MPS2 AN386 is a QEMU model; it does not verify any physical board's GPIO,
  wiring, oscillator accuracy, or interrupt timing.
- **No QEMU execution has been performed in this environment.**

## Future work (not started)

Natural next steps are notification-based blocking for preemptive tasks,
priority ceilings, broader MPU memory isolation, cross-image runtime stack
high-water collection, and tickless idle. None of these exists in this commit.
