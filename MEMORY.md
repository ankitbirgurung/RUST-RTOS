# NANO-RX Memory Map (v1.1.0)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine, built as twenty-three
images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
`nano-rx`, `robot_motor`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`,
`qemu-events-timeouts`, `qemu-timers-exit`, `qemu-mpu-guard`,
`qemu-mpu-recursion`, `qemu-mpu-local-arrays`, `qemu-watchdog`,
`qemu-safe-state`, `qemu-robot`, and `qemu-blackbox`). It is an Arm Cortex-M4
board model, not an STM32 and not an x86 386.

| Region | Address range | Size | Use |
| --- | --- | --- | --- |
| ZBT SSRAM1 (code) | `0x0000_0000` - `0x003F_FFFF` | 4 MiB | Vector table, `.text`, `.rodata`, and `.data` load image. QEMU loads the ELF here. |
| ZBT SSRAM2&3 (RAM) | `0x2000_0000` - `0x203F_FFFF` | 4 MiB | `.data`, `.bss`, `.uninit`, main stack, and static preemptive task/idle stacks. |

The `nano-rx` image adds no new memory region: its six 4 KiB task stacks,
the 1.5 KiB idle stack (512-byte MPU guard plus a 1 KiB usable slice), the
64-entry UART RX queue, the 8-entry demo queue, the 8-byte shell event group,
the shell timer callback count, and the fixed 64-byte shell line buffer all
live in `.bss`; the 8-byte demo mutex, the 8-byte black-box mutex, and the
4-byte shell timer handle (whose initial slot sentinel is `u32::MAX`) live in
`.data`. The persistent robot black box (`BlackBox<64>`, 3,124 bytes) and the
4-byte demo stage marker live in `.uninit` (3,128 bytes total) so valid
evidence survives reset.

The `qemu-irq-priority` image also adds no new memory region: its two static
4 KiB task stacks (one task stack and one reserved for the urgent `spawn`
rejection check), 1-message queue, and scenario state live in `.bss`; its
8-byte `MUTEX` lives in `.data`.

The `qemu-capi` image also adds no new memory region: its two 4 KiB C task
stacks, two 256-word (1 KiB) stacks for the ephemeral and mutex-holder tasks,
the 208-word (832-byte: 128 MPU guard words + 80 usable words) minimum-stack task,
the 208-word validation stack (128 MPU guard words + 80 usable words each), the
C-owned mutex/queue/event/timer objects, the watchdog-info snapshot and scenario
flags all live in `.bss`; the C demo
object's `.rodata` (expected values) is in the code region. There is no heap
and no C runtime allocation.

The `qemu-async-exec` image also adds no new memory region: its one static
4 KiB executor task stack, the runtime's 1 KiB idle stack, the 4-byte atomic
`WakeSet`, static `AsyncWakerData` descriptors, and the one-message async wake
queue live in `.bss`. The `AsyncExecutor<2>` value and the two pinned futures
are local to the executor task and live on its task stack, not in `.bss`.

`qemu-events-timeouts` has two static 4 KiB task stacks, an event group, a
one-message queue, a mutex, and scenario flags in `.bss`. `qemu-timers-exit`
has four static 4 KiB task stacks (the initial LOW/controller pair plus two
replacement stacks), two timer handles, a mutex, and scenario flags in `.bss`;
the kernel runtime cell also carries the fixed 8-slot software timer table
inside the existing scheduler storage. `qemu-mpu-guard` has two static 4 KiB
task stacks and scenario/fault flags in `.bss`; its fault reporter state and
the active guard state live in the existing runtime cell and diagnostics block.
`qemu-mpu-recursion` has one static 512-byte-aligned `GuardedStack` containing
a 128-word (512-byte) sentinel region below a 4 KiB task stack, plus scenario
state in `.bss`; its sentinel region and task stack are adjacent so the guard
sits directly above the sentinel.
`qemu-mpu-local-arrays` has one static 512-byte-aligned 4 KiB task stack with a
128-word (512-byte) sentinel region below it, plus a 4-byte `.uninit` stage
word that carries the local-array size across resets.
`qemu-watchdog` has two static 4 KiB task stacks, the fixed 8-slot watchdog
table inside the existing runtime cell, and scenario flags in `.bss`; its
4-byte reset-observation marker is placed in `.uninit` so it survives
`SYSRESETREQ`. `robot_motor` has one static 4 KiB task stack, a 300-tick
watchdog entry, and atomic motor/emergency-stop scenario state in `.bss`; the
hardware-independent plant, controller, and fixed-rate loop helpers in
`kernel::motor` are locals on that task stack, not static storage.
`qemu-safe-state` has one static 4 KiB watchdog task stack and scenario state
in `.bss`; its 8-byte `.uninit` stage/reason words preserve safe-state evidence
across reset. `qemu-robot` runs single-threaded on MSP with its deterministic
robot state on the main stack. `qemu-blackbox` runs single-threaded on MSP and
stores its capacity-16 black box (`52 + 16 * 48 = 820` bytes) plus a 4-byte
stage marker in `.uninit` (824 bytes total).

- Initial MSP: `0x2040_0000` (`ORIGIN(RAM) + LENGTH(RAM)`).
- Vector table: 16 core exceptions + 32 external interrupts = 48 entries
  (`0x00c0` bytes).
- The map is defined by `platforms/mps2-an386/memory.x` and documented in
  QEMU's `docs/system/arm/mps2.rst` and `hw/arm/mps2.c` (AN386 image).

## Linker configuration

```ld
/* platforms/mps2-an386/memory.x */
MEMORY
{
  FLASH : ORIGIN = 0x00000000, LENGTH = 4M
  RAM   : ORIGIN = 0x20000000, LENGTH = 4M
}
```

- `firmware/build.rs` copies `platforms/mps2-an386/memory.x` and `device.x` into
  Cargo's `OUT_DIR` and adds that directory to the linker search path. The
  `cortex-m-rt` dependency enables the `device` feature so `link.x` includes
  that `device.x`, which supplies weak aliases for the 32 MPS2 external
  interrupts.
- `.cargo/config.toml` passes `-C link-arg=-Tlink.x` for
  `thumbv7em-none-eabihf`.

`link.x` derives:

- `_stack_start = ORIGIN(RAM) + LENGTH(RAM) = 0x2040_0000` (initial MSP).
- `_stack_end = __ebss` (lowest address the main stack may grow to).
- `_sheap = __ebss`; there is no allocator, so no heap is used.

The main stack is the Cortex-M main stack (MSP) and grows downward from the
stack top. Cooperative `qemu-m3` tasks run on MSP. Preemptive tasks run on PSP
using static per-task stacks; the built-in idle task has its own 1 KiB usable
static PSP stack plus a 512-byte MPU guard (384 words / 1,536 bytes total).
Interrupts and `PendSV` continue to use MSP. Each preemptive task stack and the
idle stack is 512-byte aligned and starts with a 512-byte (128-word) no-access
MPU guard region, followed by a canary word at word 128 and the usable stack.
The 512-byte guard holds a worst-case hardware exception frame (up to 108 bytes
including alignment padding) and local frames up to 256 bytes plus compiler
overhead, so exception stacking or a local-array write that reaches it sets
`CFSR.MSTKERR` or faults with `DACCVIOL`, reported as `MemManage` without
reading a missing stacked frame. `PendSV` reprograms MPU region 0 for the incoming task (or idle), and
the MPU is enabled with the first task's guard at `try_start`; the switch-time
canary/PSP check remains as after-the-fact detection for deliberate canary
damage, an out-of-bounds saved PSP, or a very large local frame that skips over
the guard in one stack-pointer adjustment.

## Kernel memory model

The runtime adds no heap:

- `Executor<'a, const N: usize>` contains a fixed-size `Scheduler<'a, N>` with
  a pure `Schedule<N>` (states, deadlines, notification flags, cursor) and a
  `[Option<&'a mut dyn Task>; N]` storage array. `N` is chosen at compile time.
  There is no `Box`, `Vec`, `String`, or allocator.
- The preemptive runtime is a fixed static cell containing a
  `PreemptScheduler<8>` (fixed-size scheduler state with saved SPs, per-task
  stack bounds and retained stack slices for read-only peak scanning, fixed
  base and effective priorities, per-task CPU tick counters, mutex ownership
  state, and queue waiter bitmasks), the pending task action, idle bookkeeping
  (including the idle stack's guard, canary, and bounds and the idle CPU tick
  counter), and the built-in idle task's 512-byte-aligned 1 KiB (`256` x `u32`)
  usable stack preceded by a 512-byte guard. Each preemptive task's stack is a
  separate 512-byte-aligned static 4 KiB array supplied by the firmware, not a
  heap allocation. The first 128 words (512 bytes) are reserved as the no-access
  MPU guard; `spawn` requires at least 208 total words (128 guard words + 80
  usable words: canary + 52-word initial frame + 26-word full PendSV save + 1
  alignment-slack word) and a 512-byte-aligned stack base; the initial frame's
  top is rounded down to 8 bytes, so odd-word stacks such as 209 or 1031 words
  leave one word unused at the top. It fills the usable stack with
  `STACK_FILL_PATTERN = 0xA5A5_A5A5`, writes the canary at word 128 (the first
  usable word), and records the task's fixed priority.
  `preempt::task_info` scans that fill
  pattern from the canary upward without writing memory. The latest tick
  (`TICK`), the `STARTED` flag, and the CPU-accounting baseline are in
  `cortex_m_arch::preempt`; the platform `timer::init` resets the tick and
  baseline through `preempt::reset_tick()` on every timer restart. The
  preemptive runtime serializes shared state with a kernel-aware `BASEPRI`
  critical section (`0x80`) rather than `PRIMASK`, so urgent interrupts
  (`0x40`) are never masked; no extra heap or RAM is needed for the mask.
- A `MutexState` (wrapped by `cortex_m_arch::preempt::Mutex`) is a small static
  value with an atomic owner word and a 32-bit waiter mask. No heap is used.
- A `kernel::queue::MessageQueue<CAP>` (wrapped by
  `cortex_m_arch::preempt::Queue<CAP>`) is a fixed-capacity ring buffer of
  `u32` messages: `CAP` message slots, head/tail/length atomics, and separate
  32-bit send and receive waiter masks. The `qemu-preempt-queue` image uses
  `Queue<2>`, `qemu-preempt-isr-sleep` and `qemu-irq-priority` use `Queue<1>`,
  and `nano-rx` uses `Queue<64>` (256 bytes of message slots plus bookkeeping)
  as static values; no heap is used.
- The async executor (`kernel::async_exec`) stores no heap data: `WakeSet` is a
  single `AtomicU32`, and `AsyncExecutor<'a, N>` is a fixed array of `N`
  `Option<TaskSlot>` values holding pinned future borrows, cloned `Waker`s, and
  two flags per slot. `AsyncWakerData` is a static descriptor, the waker vtable
  clone/drop operations allocate nothing, and `preempt`'s async wake channel is
  a static `Queue<1>`. The kernel stays `#![forbid(unsafe_code)]`; the raw
  `Waker` vtable lives in `arch/cortex-m/src/waker.rs`.
- The shell line editor (`kernel::shell::LineEditor`) is a fixed 64-byte buffer
  and length/state fields held on the shell task's stack; `parse_command`
  returns a borrowed command slice. No `String`, `Vec`, or allocator is used.
  Once 64 bytes are stored, further printable bytes increment an overflow
  counter instead of being stored or echoed; backspace discards overflow bytes
  before removing stored characters.
- The C ABI uses caller-owned storage: `nano_rx_mutex_t` is 8 bytes
  (`2` x `u32`, 4-byte aligned) and matches `preempt::Mutex`; `nano_rx_queue_t`
  is 52 bytes (`13` x `u32`, 4-byte aligned, capacity 8) and matches
  `preempt::Queue<8>`; `nano_rx_event_t` is 8 bytes (`2` x `u32`, 4-byte
  aligned) and matches `preempt::Event`; `nano_rx_timer_t` is 4 bytes (`1` x
  `u32`, 4-byte aligned) and matches `preempt::Timer`; and
  `nano_rx_watchdog_info_t` is 16 bytes (4 x `u32`, 4-byte aligned). In
  `qemu-capi`, three mutexes (`g_mutex`, `g_mutex2`, `g_mutex_timeout`), one
  queue (`g_queue`), one event group (`g_event`), one timer handle (`g_timer`),
  and four dummy objects for interrupt-context init checks are static `.bss`
  values, as are two 1024-word C task stacks, two 256-word stacks (ephemeral
  and holder tasks), two 208-word stacks (the minimum-stack task and the
  validation stack), a 64-byte alignment-probe buffer, and the volatile
  scenario flags/received array. The Rust `qemu-capi` binary adds no heap; the
  C demo is compiled freestanding with `-fno-builtin` and has no libc startup
  or allocation. ABI version 5 exposes the existing kernel timer and watchdog
  tables through caller-owned event/timer storage and a 16-byte snapshot, and
  requires 512-byte stack alignment and 208-word minimum stacks; it adds no
  kernel heap or new external buffers.
- The persistent black box in `nano-rx` is a fixed `BlackBox<64>` in `.uninit`
  (header 52 bytes + 64 records x 48 bytes = 3,124 bytes), protected by an
  8-byte kernel mutex in `.data` and paired with a 4-byte demo stage word in
  `.uninit`. The safe-state hook freezes it directly without taking the mutex.
  No heap is used.
- `kernel::diag::DIAGNOSTICS` is a 108-byte (`0x6c`) static block with nonzero
  initial values (`u32::MAX` current/last task sentinels and `u8::MAX`
  task-state slots). It is therefore placed in `.data`, with a load image in
  the code region that `cortex-m-rt` copies to `0x2000_0000` before `main`.
  Other nonzero-initialized statics (mutex owner sentinels, timer slot
  sentinels, and scenario atomics) add to `.data` as detailed below.
- In `qemu-m3`, the six scenario task values, the `Executor::<8>` value, and
  the platform/clock handles are local variables in `main`, so they live on the
  **main stack** (MSP), not in `.bss`. They are statically sized and never
  heap-allocated, but they are not included in the ELF `.bss` measurement.
- Static globals in `qemu-m3` account for 2600 bytes of `.bss`: the
  preemptive runtime cell (`RUNTIME`, including its stack bounds, task snapshot
  table with per-task CPU ticks, priority array, and 1,536-byte idle stack)
  plus scenario-active flag, Timer0 self-test state, SysTick tick counter,
  fault hook pointers, and the `IrqSignal<8>` mailbox.
- In the preemptive images, `.bss` includes the static 4 KiB task stacks
  (8192 bytes total for two tasks; 16384 bytes for four tasks in
  `qemu-preempt-priority`; 16384 bytes for four tasks in
  `qemu-preempt-mutex`; 24576 bytes for six tasks in `nano-rx`; 8192 bytes
  for two tasks in `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
  `qemu-irq-priority`, and `qemu-events-timeouts`; 4096 bytes for the single
  executor task in `qemu-async-exec`; 16384 bytes for the four stacks in
  `qemu-timers-exit`; 8192 bytes for two stacks in `qemu-mpu-guard` and
  `qemu-watchdog`; 4096 bytes plus the 512-byte below-guard sentinel in
  `qemu-mpu-recursion` and `qemu-mpu-local-arrays`; 4096 bytes for the single
  stack in `robot_motor` and `qemu-safe-state`), the runtime's 1 KiB idle
  stack plus its 512-byte guard, platform statics, and small atomic scenario
  state (progress counters, wake/delta tables, error masks, canary address,
  queue state, and completion flags). `nano-rx` additionally stores
  `uart_rx`'s `Queue<64>`, the 8-entry demo queue, the 8-byte shell event
  group, the shell timer callback count, RX loss counters, and the
  shell/demo state in `.bss`. `qemu-irq-priority` stores its 1-message queue
  and urgent/kernel-aware scenario flags in `.bss`; its `URGENT_SPAWN_STACK`
  is the second static 4 KiB task stack. `qemu-async-exec` stores its
  `WakeSet`, static waker descriptors, async wake queue, and scenario flags in
  `.bss`; its `AsyncExecutor<2>` and pinned futures live on the executor task
  stack. `qemu-capi` stores two 4 KiB C task stacks (8192 bytes), two 256-word
  stacks (2048 bytes: ephemeral and holder tasks), two 208-word stacks
  (1664 bytes total: the minimum-stack task and the validation stack), a
  64-byte probe buffer, C mutex/queue/event/timer objects, the watchdog
  snapshot, and scenario flags in `.bss`. `qemu-safe-state` stores its
  scenario state in `.bss` and its 8-byte stage/reason words in `.uninit`.
  `qemu-mpu-local-arrays` stores its 4-byte stage word in `.uninit`.
  In `qemu-preempt-overflow`, `EXPECTED_TASK_ID` has a nonzero initial value
  (`u32::MAX`); in `qemu-preempt-priority`, `IDLE_BEFORE_HIGH_WAKE` is
  initialized to `u32::MAX`. Each adds 4 bytes to `.data`, for 112 bytes
  total. `qemu-preempt-mutex` adds four 8-byte static mutexes (owner sentinel
  `u32::MAX`), for 140 bytes total. `nano-rx` is 128 bytes (108-byte
  `DIAGNOSTICS`, the 8-byte static demo mutex, the 8-byte black-box mutex,
  and the 4-byte shell timer handle initialized with `NO_TIMER_SLOT`);
  `qemu-irq-priority` and `qemu-events-timeouts` are 120 bytes each (108-byte
  `DIAGNOSTICS`, an 8-byte static mutex, and a 4-byte timer handle);
  `qemu-timers-exit` is 124 bytes (108-byte `DIAGNOSTICS`, an 8-byte static
  mutex, and two 4-byte timer handles); `qemu-capi`, `qemu-preempt-queue`,
  `qemu-preempt-isr-sleep`, `qemu-async-exec`, `qemu-mpu-guard`,
  `qemu-mpu-recursion`, `qemu-mpu-local-arrays`, `robot_motor`, `qemu-robot`,
  `qemu-blackbox`, and the remaining images keep the 108-byte default
  (`DIAGNOSTICS` only). `qemu-watchdog` adds a nonzero-initialized 4-byte
  task-ID atomic for 112 bytes total.
- Cooperative task objects are borrowed for the executor's lifetime and
  completed cooperative slots remain occupied. Preemptive task exit releases
  its scheduler slot for reuse as described in item 3.
- Actual main-stack, idle-stack, and per-task stack high-water use has **not**
  been measured in this environment because QEMU is not installed. The
  fill-pattern peak is available at runtime through `preempt::task_info` and
  the `nano-rx` `tasks` command, but no runtime transcript has been
  collected here. The "free RAM before stack" figure is the space available
  above static data, not a claim that all of it is safe to use.

## Section layout and measured usage

Measured from the final release images (all twenty-three) built on `rustc 1.101.0`
on 2026-12-28; see [BENCHMARKS.md](BENCHMARKS.md) for exact commands, file
sizes, and SHA-256 hashes. QEMU was **not** run for v1.1.0 in this environment.
Every number below is a static host-side ELF measurement, not a runtime or
real-time measurement.

### Section breakdown

| Image | `.vector_table` | `.text` | `.rodata` | `.data` | `.bss` | `.uninit` | Flat `.bin` | ELF on disk |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `qemu-m3` | 192 | 19024 | 4412 | 108 | 2600 | 0 | 23736 (`0x5CB8`) | 585720 |
| `qemu-preempt-yield` | 192 | 18096 | 4092 | 108 | 10820 | 0 | 22488 (`0x57D8`) | 556468 |
| `qemu-preempt-slice` | 192 | 18328 | 4232 | 108 | 10812 | 0 | 22860 (`0x594C`) | 558020 |
| `qemu-preempt-sleep` | 192 | 18036 | 4140 | 108 | 10832 | 0 | 22476 (`0x57CC`) | 560848 |
| `qemu-preempt-overflow` | 192 | 17512 | 3912 | 112 | 10792 | 0 | 21728 (`0x54E0`) | 552748 |
| `qemu-preempt-priority` | 192 | 18612 | 4120 | 112 | 19060 | 0 | 23036 (`0x59FC`) | 567808 |
| `qemu-preempt-mutex` | 192 | 21040 | 4108 | 140 | 19528 | 0 | 25480 (`0x6388`) | 611968 |
| `qemu-preempt-queue` | 192 | 19436 | 4068 | 108 | 10860 | 0 | 23804 (`0x5CFC`) | 596256 |
| `qemu-preempt-isr-sleep` | 192 | 18548 | 4044 | 108 | 10824 | 0 | 22892 (`0x596C`) | 579696 |
| `nano-rx` | 192 | 34068 | 7292 | 128 | 28284 | 3128 | 41680 (`0xA2D0`) | 871096 |
| `qemu-capi` | 192 | 29944 | 3928 | 108 | 15360 | 0 | 34172 (`0x857C`) | 704404 |
| `qemu-irq-priority` | 192 | 23360 | 4100 | 120 | 11356 | 0 | 27772 (`0x6C7C`) | 691168 |
| `qemu-async-exec` | 192 | 18904 | 4188 | 108 | 6740 | 0 | 23392 (`0x5B60`) | 598044 |
| `qemu-events-timeouts` | 192 | 22988 | 4024 | 120 | 10828 | 0 | 27324 (`0x6ABC`) | 669788 |
| `qemu-timers-exit` | 192 | 20904 | 4048 | 124 | 18992 | 0 | 25268 (`0x62B4`) | 630732 |
| `qemu-mpu-guard` | 192 | 18016 | 3896 | 108 | 10796 | 0 | 22212 (`0x56C4`) | 561320 |
| `qemu-mpu-recursion` | 192 | 17676 | 3936 | 108 | 7212 | 0 | 21912 (`0x5598`) | 561620 |
| `qemu-mpu-local-arrays` | 192 | 18316 | 4120 | 108 | 7216 | 4 | 22736 (`0x58D0`) | 567324 |
| `qemu-watchdog` | 192 | 18256 | 3952 | 112 | 11300 | 4 | 22512 (`0x57F0`) | 570940 |
| `robot_motor` | 192 | 18588 | 4232 | 108 | 6704 | 0 | 23120 (`0x5A50`) | 566500 |
| `qemu-safe-state` | 192 | 18820 | 4188 | 108 | 6704 | 8 | 23308 (`0x5B0C`) | 573880 |
| `qemu-robot` | 192 | 17532 | 3488 | 108 | 2576 | 0 | 21320 (`0x5348`) | 528172 |
| `qemu-blackbox` | 192 | 22940 | 4460 | 108 | 2576 | 824 | 27700 (`0x6C34`) | 582076 |

The flat `.bin` is `.vector_table + .text + .rodata + .data`; the `.data` load
image lives in the code region and is copied to RAM at boot. ELF sizes include
DWARF debug information and symbol tables from `debug = true`. `llvm-size -B`
reports the combined `text` (`.vector_table + .text + .rodata`), `data`, and
`bss` (including `.uninit` where present; `qemu-watchdog` reports 10408).

### Section addresses (VMA; .data also shows its LMA in the code region)

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4B10` | `0x2000_0000` / `0x0000_5C4C` | `0x2000_0200` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4770` | `0x2000_0000` / `0x0000_576C` | `0x2000_0200` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4858` | `0x2000_0000` / `0x0000_58E0` | `0x2000_0200` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4734` | `0x2000_0000` / `0x0000_5760` | `0x2000_0200` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4528` | `0x2000_0000` / `0x0000_5470` | `0x2000_0200` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4974` | `0x2000_0000` / `0x0000_598C` | `0x2000_0200` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00C0` | `0x0000_52F0` | `0x2000_0000` / `0x0000_62FC` | `0x2000_0200` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4CAC` | `0x2000_0000` / `0x0000_5C90` | `0x2000_0200` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4934` | `0x2000_0000` / `0x0000_5900` | `0x2000_0200` |
| `nano-rx` | `0x0000_0000` | `0x0000_00C0` | `0x0000_85D4` | `0x2000_0000` / `0x0000_A250` | `0x2000_0200` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00C0` | `0x0000_75B8` | `0x2000_0000` / `0x0000_8510` | `0x2000_0200` |
| `qemu-irq-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5C00` | `0x2000_0000` / `0x0000_6C04` | `0x2000_0200` |
| `qemu-async-exec` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4A98` | `0x2000_0000` / `0x0000_5AF4` | `0x2000_0200` |
| `qemu-events-timeouts` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5A8C` | `0x2000_0000` / `0x0000_6A44` | `0x2000_0200` |
| `qemu-timers-exit` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5268` | `0x2000_0000` / `0x0000_6238` | `0x2000_0200` |
| `qemu-mpu-guard` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4720` | `0x2000_0000` / `0x0000_5658` | `0x2000_0200` |
| `qemu-mpu-recursion` | `0x0000_0000` | `0x0000_00C0` | `0x0000_45CC` | `0x2000_0000` / `0x0000_552C` | `0x2000_0200` |
| `qemu-mpu-local-arrays` | `0x0000_0000` | `0x0000_00C0` | `0x0000_484C` | `0x2000_0000` / `0x0000_5864` | `0x2000_0200` |
| `qemu-watchdog` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4810` | `0x2000_0000` / `0x0000_5780` | `0x2000_0200` |
| `robot_motor` | `0x0000_0000` | `0x0000_00C0` | `0x0000_495C` | `0x2000_0000` / `0x0000_59E4` | `0x2000_0200` |
| `qemu-safe-state` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4A44` | `0x2000_0000` / `0x0000_5AA0` | `0x2000_0200` |
| `qemu-robot` | `0x0000_0000` | `0x0000_00C0` | `0x0000_453C` | `0x2000_0000` / `0x0000_52DC` | `0x2000_0200` |
| `qemu-blackbox` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5A5C` | `0x2000_0000` / `0x0000_6BC8` | `0x2000_0200` |

Notes:

- `.data` is the 108-byte `DIAGNOSTICS` block plus nonzero-initialized image
  state: 4-byte atomics in `qemu-preempt-overflow`/`qemu-preempt-priority`
  (112 bytes), four 8-byte mutexes in `qemu-preempt-mutex` (140 bytes), a mutex
  plus two 4-byte `SoftwareTimer` handles in `qemu-timers-exit` (124 bytes), a
  mutex plus a 4-byte timer handle in `qemu-events-timeouts` and
  `qemu-irq-priority` (120 bytes each), `DIAGNOSTICS` plus `BLACKBOX_LOCK`
  (8 bytes), `SHELL_TIMER` (4 bytes), and `DEMO_LOCK` (8 bytes) in `nano-rx`
  (128 bytes), and a 4-byte task-ID atomic in `qemu-watchdog` (112 bytes).
  All other images keep the 108-byte default.
- Five images have `.uninit`: `nano-rx` 3,128 bytes (`BlackBox<64>` 3,124
  bytes + 4-byte demo stage), `qemu-blackbox` 824 bytes (capacity-16 black box
  820 bytes + 4-byte stage), `qemu-safe-state` 8 bytes (stage/reason),
  `qemu-mpu-local-arrays` 4 bytes (stage), and `qemu-watchdog` 4 bytes (reset
  marker).
- The ELFs are dominated by DWARF debug information and symbol tables; they
  should not be compared with the code-region capacity.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 23736 bytes (`0x5CB8`) | 4194304 bytes | 4170568 bytes | 0.566% |
| `qemu-preempt-yield` | 22488 bytes (`0x57D8`) | 4194304 bytes | 4171816 bytes | 0.536% |
| `qemu-preempt-slice` | 22860 bytes (`0x594C`) | 4194304 bytes | 4171444 bytes | 0.545% |
| `qemu-preempt-sleep` | 22476 bytes (`0x57CC`) | 4194304 bytes | 4171828 bytes | 0.536% |
| `qemu-preempt-overflow` | 21728 bytes (`0x54E0`) | 4194304 bytes | 4172576 bytes | 0.518% |
| `qemu-preempt-priority` | 23036 bytes (`0x59FC`) | 4194304 bytes | 4171268 bytes | 0.549% |
| `qemu-preempt-mutex` | 25480 bytes (`0x6388`) | 4194304 bytes | 4168824 bytes | 0.607% |
| `qemu-preempt-queue` | 23804 bytes (`0x5CFC`) | 4194304 bytes | 4170500 bytes | 0.568% |
| `qemu-preempt-isr-sleep` | 22892 bytes (`0x596C`) | 4194304 bytes | 4171412 bytes | 0.546% |
| `nano-rx` | 41680 bytes (`0xA2D0`) | 4194304 bytes | 4152624 bytes | 0.994% |
| `qemu-capi` | 34172 bytes (`0x857C`) | 4194304 bytes | 4160132 bytes | 0.815% |
| `qemu-irq-priority` | 27772 bytes (`0x6C7C`) | 4194304 bytes | 4166532 bytes | 0.662% |
| `qemu-async-exec` | 23392 bytes (`0x5B60`) | 4194304 bytes | 4170912 bytes | 0.558% |
| `qemu-events-timeouts` | 27324 bytes (`0x6ABC`) | 4194304 bytes | 4166980 bytes | 0.651% |
| `qemu-timers-exit` | 25268 bytes (`0x62B4`) | 4194304 bytes | 4169036 bytes | 0.602% |
| `qemu-mpu-guard` | 22212 bytes (`0x56C4`) | 4194304 bytes | 4172092 bytes | 0.530% |
| `qemu-mpu-recursion` | 21912 bytes (`0x5598`) | 4194304 bytes | 4172392 bytes | 0.522% |
| `qemu-mpu-local-arrays` | 22736 bytes (`0x58D0`) | 4194304 bytes | 4171568 bytes | 0.542% |
| `qemu-watchdog` | 22512 bytes (`0x57F0`) | 4194304 bytes | 4171792 bytes | 0.537% |
| `robot_motor` | 23120 bytes (`0x5A50`) | 4194304 bytes | 4171184 bytes | 0.551% |
| `qemu-safe-state` | 23308 bytes (`0x5B0C`) | 4194304 bytes | 4170996 bytes | 0.556% |
| `qemu-robot` | 21320 bytes (`0x5348`) | 4194304 bytes | 4172984 bytes | 0.508% |
| `qemu-blackbox` | 27700 bytes (`0x6C34`) | 4194304 bytes | 4166604 bytes | 0.660% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 2600 | 0 | 2708 bytes | 4191596 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-yield` | 108 | 10820 | 0 | 10928 bytes | 4183376 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-slice` | 108 | 10812 | 0 | 10920 bytes | 4183384 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-sleep` | 108 | 10832 | 0 | 10940 bytes | 4183364 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-overflow` | 112 | 10792 | 0 | 10904 bytes | 4183400 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-priority` | 112 | 19060 | 0 | 19172 bytes | 4175132 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-mutex` | 140 | 19528 | 0 | 19668 bytes | 4174636 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-queue` | 108 | 10860 | 0 | 10968 bytes | 4183336 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-isr-sleep` | 108 | 10824 | 0 | 10932 bytes | 4183372 bytes (of 4194304) | `0x2040_0000` |
| `nano-rx` | 128 | 28284 | 3128 | 31540 bytes | 4162764 bytes (of 4194304) | `0x2040_0000` |
| `qemu-capi` | 108 | 15360 | 0 | 15468 bytes | 4178836 bytes (of 4194304) | `0x2040_0000` |
| `qemu-irq-priority` | 120 | 11356 | 0 | 11476 bytes | 4182828 bytes (of 4194304) | `0x2040_0000` |
| `qemu-async-exec` | 108 | 6740 | 0 | 6848 bytes | 4187456 bytes (of 4194304) | `0x2040_0000` |
| `qemu-events-timeouts` | 120 | 10828 | 0 | 10948 bytes | 4183356 bytes (of 4194304) | `0x2040_0000` |
| `qemu-timers-exit` | 124 | 18992 | 0 | 19116 bytes | 4175188 bytes (of 4194304) | `0x2040_0000` |
| `qemu-mpu-guard` | 108 | 10796 | 0 | 10904 bytes | 4183400 bytes (of 4194304) | `0x2040_0000` |
| `qemu-mpu-recursion` | 108 | 7212 | 0 | 7320 bytes | 4186984 bytes (of 4194304) | `0x2040_0000` |
| `qemu-mpu-local-arrays` | 108 | 7216 | 4 | 7328 bytes | 4186976 bytes (of 4194304) | `0x2040_0000` |
| `qemu-watchdog` | 112 | 11300 | 4 | 11416 bytes | 4182888 bytes (of 4194304) | `0x2040_0000` |
| `robot_motor` | 108 | 6704 | 0 | 6812 bytes | 4187492 bytes (of 4194304) | `0x2040_0000` |
| `qemu-safe-state` | 108 | 6704 | 8 | 6820 bytes | 4187484 bytes (of 4194304) | `0x2040_0000` |
| `qemu-robot` | 108 | 2576 | 0 | 2684 bytes | 4191620 bytes (of 4194304) | `0x2040_0000` |
| `qemu-blackbox` | 108 | 2576 | 824 | 3508 bytes | 4190796 bytes (of 4194304) | `0x2040_0000` |

### Static stack reservations and stack measurements

Every image links the preemptive runtime cell, which contains the built-in idle
stack: 384 words total (1,536 bytes = 128-word/512-byte MPU guard + 256-word
idle slice including its canary). Each static task stack is 512-byte aligned
and includes its own 128-word (512-byte) no-access MPU guard at the low end
and a canary at word 128. Main stack (MSP) space is not a fixed reservation; it
grows down from `0x2040_0000` toward `__ebss`.

| Image | Static task stacks | Idle stack | Total static stack | Main-stack headroom | Notes |
| --- | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 0 | 1536 | 1536 | 4191596 | Cooperative tasks share MSP; runtime cell still contains the idle stack |
| `qemu-preempt-yield` | 2 x 4096 = 8192 | 1536 | 9728 | 4183376 | Two 4 KiB task stacks |
| `qemu-preempt-slice` | 2 x 4096 = 8192 | 1536 | 9728 | 4183384 | Two 4 KiB task stacks |
| `qemu-preempt-sleep` | 2 x 4096 = 8192 | 1536 | 9728 | 4183364 | Two 4 KiB task stacks |
| `qemu-preempt-overflow` | 2 x 4096 = 8192 | 1536 | 9728 | 4183400 | Two 4 KiB task stacks |
| `qemu-preempt-priority` | 4 x 4096 = 16384 | 1536 | 17920 | 4175132 | Four 4 KiB task stacks |
| `qemu-preempt-mutex` | 4 x 4096 = 16384 | 1536 | 17920 | 4174636 | Four 4 KiB task stacks |
| `qemu-preempt-queue` | 2 x 4096 = 8192 | 1536 | 9728 | 4183336 | Two 4 KiB task stacks |
| `qemu-preempt-isr-sleep` | 2 x 4096 = 8192 | 1536 | 9728 | 4183372 | Two 4 KiB task stacks |
| `nano-rx` | 6 x 4096 = 24576 | 1536 | 26112 | 4162764 | Shell, heartbeat, worker, demo producer, demo consumer, robot |
| `qemu-capi` | 2 x 4096 + 2 x 1024 + 2 x 832 = 11904 | 1536 | 13440 | 4178836 | LOW/HIGH 4 KiB; ephemeral/holder 256 words; minimum-stack task and validation stack 208 words (128 guard + 80 usable) |
| `qemu-irq-priority` | 2 x 4096 = 8192 | 1536 | 9728 | 4182828 | One task stack plus one reserved for the urgent-spawn rejection check |
| `qemu-async-exec` | 1 x 4096 = 4096 | 1536 | 5632 | 4187456 | One executor task stack |
| `qemu-events-timeouts` | 2 x 4096 = 8192 | 1536 | 9728 | 4183356 | HIGH/LOW |
| `qemu-timers-exit` | 4 x 4096 = 16384 | 1536 | 17920 | 4175188 | Initial LOW/controller pair plus two replacement stacks |
| `qemu-mpu-guard` | 2 x 4096 = 8192 | 1536 | 9728 | 4183400 | Two 4 KiB task stacks |
| `qemu-mpu-recursion` | 1 x 4096 = 4096 | 1536 | 5632 | 4186984 | One task stack with a 128-word (512-byte) sentinel region below the guard |
| `qemu-mpu-local-arrays` | 1 x 4096 = 4096 | 1536 | 5632 | 4186976 | One task stack with a 128-word (512-byte) sentinel region below the guard; 4-byte `.uninit` stage word separate |
| `qemu-watchdog` | 2 x 4096 = 8192 | 1536 | 9728 | 4182888 | Keeper and critical tasks; 4-byte `.uninit` marker separate |
| `robot_motor` | 1 x 4096 = 4096 | 1536 | 5632 | 4187492 | One 4 KiB control task stack |
| `qemu-safe-state` | 1 x 4096 = 4096 | 1536 | 5632 | 4187484 | One 4 KiB watchdog task stack; 8-byte `.uninit` stage/reason words separate |
| `qemu-robot` | 0 | 1536 | 1536 | 4191620 | Single-threaded scenario on MSP; runtime cell still contains the idle stack |
| `qemu-blackbox` | 0 | 1536 | 1536 | 4190796 | Single-threaded scenario on MSP; runtime cell still contains the idle stack; `.uninit` black box separate |


- **Runtime stack high-water marks are not measured.** The kernel fills each
  usable stack with `0xA5A5_A5A5` at spawn and can report the peak touched words
  through `preempt::task_info` and the `nano-rx` `tasks` command, but no QEMU or
  hardware run has been performed here. The table reports configured/static
  reservations only; no real-time latency, context-switch cost, CPU percentage,
  or stack-safety margin is claimed from these numbers.
- The "free before stack" figure is not a claim that all remaining RAM is safe
  for stack use; it is simply the space above static data.
- The incremental item logs (`target/build-item3.log` through
  `target/build-item8.log`) are historical; the tables in this section are the
  final v1.1.0 refresh.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. All twenty-three
images override `SVCall`, `PendSV`, `SysTick` (core exceptions 11, 14, 15) and
`TIMER0` (external IRQ 8). `nano-rx` also provides a strong `UART0RX` handler
(external IRQ 0, vector index 16), and `qemu-capi`, `qemu-irq-priority`, and
`robot_motor` provide strong `TIMER1` handlers (external IRQ 9, vector index
17); the other images keep the weak default handlers at those slots and never
enable those interrupts. `robot_motor`'s urgent Timer1 handler only stops/clears
Timer1, reads `BASEPRI`, and sets static atomics; it calls no kernel code. Interrupt priorities are configured explicitly at boot (`0x40`
urgent for Timer1, `0x80` kernel-aware for SysTick/UART0/Timer0, `0x00` for
faults/SVCall, `0xFF` for PendSV); priorities are runtime NVIC/SCB register
state, not vector-table memory.

| Image | Initial MSP | Reset | HardFault | SVCall | PendSV | SysTick | UART0RX (IRQ 0) | Timer0 (IRQ 8) | Timer1 (IRQ 9) | Reserved |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00002599` (weak default) | `0x00000239` | `0x00002599` (weak default) | 0 |
| `qemu-preempt-yield` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000429` | `0x0000216D` (weak default) | `0x000004C9` | `0x0000216D` (weak default) | 0 |
| `qemu-preempt-slice` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000429` | `0x00002251` (weak default) | `0x000004F1` | `0x00002251` (weak default) | 0 |
| `qemu-preempt-sleep` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x0000212D` (weak default) | `0x000002B9` | `0x0000212D` (weak default) | 0 |
| `qemu-preempt-overflow` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00001F09` (weak default) | `0x000002A1` | `0x00001F09` (weak default) | 0 |
| `qemu-preempt-priority` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x000022C9` (weak default) | `0x000002B9` | `0x000022C9` (weak default) | 0 |
| `qemu-preempt-mutex` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00002BE5` (weak default) | `0x000002FD` | `0x00002BE5` (weak default) | 0 |
| `qemu-preempt-queue` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00002619` (weak default) | `0x000002B9` | `0x00002619` (weak default) | 0 |
| `qemu-preempt-isr-sleep` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00002329` (weak default) | `0x000002B9` | `0x00002329` (weak default) | 0 |
| `nano-rx` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x000002DD` (strong handler) | `0x000002A1` | `0x00004EA5` (weak default) | 0 |
| `qemu-capi` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x0000263D` (weak default) | `0x000002B5` | `0x000002F9` (strong handler) | 0 |
| `qemu-irq-priority` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x000035F5` (weak default) | `0x00000235` | `0x00000381` (strong handler) | 0 |
| `qemu-async-exec` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00002489` (weak default) | `0x000002B9` | `0x00002489` (weak default) | 0 |
| `qemu-events-timeouts` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x0000340D` (weak default) | `0x000002B5` | `0x0000340D` (weak default) | 0 |
| `qemu-timers-exit` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00002C25` (weak default) | `0x000002B9` | `0x00002C25` (weak default) | 0 |
| `qemu-mpu-guard` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x0000204D` (weak default) | `0x000002A1` | `0x0000204D` (weak default) | 0 |
| `qemu-mpu-recursion` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00001FD5` (weak default) | `0x000002A1` | `0x00001FD5` (weak default) | 0 |
| `qemu-mpu-local-arrays` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00002241` (weak default) | `0x000002A1` | `0x00002241` (weak default) | 0 |
| `qemu-watchdog` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00002201` (weak default) | `0x000002A1` | `0x00002201` (weak default) | 0 |
| `robot_motor` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x00002411` (weak default) | `0x000002B9` | `0x000002F5` (strong handler) | 0 |
| `qemu-safe-state` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00000201` | `0x000024B5` (weak default) | `0x000002A1` | `0x000024B5` (weak default) | 0 |
| `qemu-robot` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x00001D31` | `0x00001D31` (weak default) | `0x00001D31` | `0x00001D31` (weak default) | 0 |
| `qemu-blackbox` | `0x2040_0000` | `0x000000C1` | `0x00000119` | `0x00000179` | `0x0000019F` | `0x000029ED` | `0x000029ED` (weak default) | `0x000029ED` | `0x000029ED` (weak default) | 0 |

All non-reserved entries point into the code region with the Thumb bit (bit 0)
set. `tests/verify_image.ps1` checks the initial SP, Reset and HardFault
vectors, every non-zero vector's Thumb bit and code-region range, and the
section bounds. This is a host-side structural check; it does not execute the
image.

## Memory limitations

- One MPU region (region 0) guards the 512-byte region immediately below the
  running stack's canary. A write into that guard faults in `MemManage` with
  `DACCVIOL`/`MMARVALID` and `MMFAR` inside the guard before modifying memory;
  exception stacking into the guard sets `MSTKERR` and is reported as
  `MemManage` without reading the failed frame. The guard does not isolate
  memory outside that 512-byte region, and a very large local frame can skip
  over the guard in one stack-pointer adjustment; the `PendSV` canary and
  saved-PSP bounds check remains as after-the-fact detection for deliberate
  canary damage, an out-of-bounds saved PSP, or such a skipped guard.
- Preemptive tasks have fixed 4 KiB stacks (128 guard words + 896 usable words),
  except the `qemu-capi` minimum-stack task, which uses a 208-word stack (128
  guard words + 80 usable words); the built-in idle task has a fixed 1 KiB
  usable stack plus its 512-byte guard (384 words / 1,536 bytes total). `nano-rx`
  reports fill-pattern peak stack use for its six tasks at runtime, but actual
  stack depth for all images is unmeasured in this environment, and the static
  `.bss`/`.data` sizes do not bound stack usage.
- The persistent black box reserves 3,124 bytes of `.uninit` in `nano-rx`
  (3,128 bytes with the demo stage marker). Its CPU cost is bounded CRC work
  (header 46 bytes, record 47 bytes, append push 93 bytes, worst-case full-ring
  push 46 + 64 * 47 = 3,054 bytes); runtime CPU and jitter were not measured
  because QEMU is `NOT RUN` here.
- The `nano-rx` RX path is a fixed 64-entry queue and 64-byte line buffer;
  bytes arriving faster than the shell drains them are counted as dropped, and
  there is no flow control or dynamic buffering.
- Urgent interrupts (`0x40`) are not masked by kernel `BASEPRI` critical
  sections (`0x80`) and must not touch kernel state or allocate memory; the
  urgent-context checks return errors but do not provide memory protection.
- Cooperative executor slots are retained when tasks complete; preemptive task
  exit releases its scheduler slot for safe reuse, but the exiting task's
  `'static` stack allocation remains reserved.
- MPS2 memory sizes are model properties, not physical hardware limits.
