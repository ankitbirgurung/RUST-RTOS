# NANO-RX Memory Map (v1.0.0)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine, built as nineteen
images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
`nano-rx`, `robot_motor`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`,
`qemu-events-timeouts`, `qemu-timers-exit`, `qemu-mpu-guard`,
`qemu-mpu-recursion`, and `qemu-watchdog`). It is an Arm Cortex-M4 board model,
not an STM32 and not an x86 386.

| Region | Address range | Size | Use |
| --- | --- | --- | --- |
| ZBT SSRAM1 (code) | `0x0000_0000` - `0x003F_FFFF` | 4 MiB | Vector table, `.text`, `.rodata`, and `.data` load image. QEMU loads the ELF here. |
| ZBT SSRAM2&3 (RAM) | `0x2000_0000` - `0x203F_FFFF` | 4 MiB | `.data`, `.bss`, `.uninit`, main stack, and static preemptive task/idle stacks. |

The `nano-rx` image adds no new memory region: its five 4 KiB task stacks,
the 1 KiB idle stack, the 64-entry UART RX queue, the 8-entry demo queue, the
8-byte shell event group, the shell timer callback count, and the fixed 64-byte
shell line buffer all live in `.bss`; the 8-byte demo mutex and the 4-byte
shell timer handle (whose initial slot sentinel is `u32::MAX`) live in
`.data`.

The `qemu-irq-priority` image also adds no new memory region: its two static
4 KiB task stacks (one task stack and one reserved for the urgent `spawn`
rejection check), 1-message queue, and scenario state live in `.bss`; its
8-byte `MUTEX` lives in `.data`.

The `qemu-capi` image also adds no new memory region: its two 4 KiB C task
stacks, two 256-word (1 KiB) stacks for the ephemeral and mutex-holder tasks,
the 112-word (448-byte: 32 MPU guard words + 80 usable words) minimum-stack task,
the 112-word validation stack (32 MPU guard words + 80 usable words each), the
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
`qemu-mpu-recursion` has one static 128-byte-aligned `GuardedStack` containing
a 64-word (256-byte) sentinel region below a 4 KiB task stack, plus scenario
state in `.bss`; its sentinel region and task stack are adjacent so the guard
sits directly above the sentinel.
`qemu-watchdog` has two static 4 KiB task stacks, the fixed 8-slot watchdog
table inside the existing runtime cell, and scenario flags in `.bss`; its
4-byte reset-observation marker is placed in `.uninit` so it survives
`SYSRESETREQ`. `robot_motor` has one static 4 KiB task stack, a 300-tick
watchdog entry, and atomic motor/emergency-stop scenario state in `.bss`; the
hardware-independent plant, controller, and fixed-rate loop helpers in
`kernel::motor` are locals on that task stack, not static storage.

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
static PSP stack plus a 128-byte MPU guard. Interrupts and `PendSV` continue to
use MSP. Each preemptive task stack and the idle stack starts with a 128-byte
no-access MPU guard region, followed by a canary word at word 32 and the usable
stack. The 128-byte guard holds a worst-case hardware exception frame (up to
108 bytes including alignment padding), so exception stacking that reaches it
sets `CFSR.MSTKERR` and is reported as `MemManage` without reading the missing
frame. `PendSV` reprograms MPU region 0 for the incoming task (or idle), and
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
  counter), and the built-in idle task's 128-byte-aligned 1 KiB (`256` x `u32`)
  usable stack preceded by a 128-byte guard. Each preemptive task's stack is a
  separate 128-byte-aligned static 4 KiB array supplied by the firmware, not a
  heap allocation. The first 32 words (128 bytes) are reserved as the no-access
  MPU guard; `spawn` requires at least 112 total words (32 guard words + 80
  usable words: canary + 52-word initial frame + 26-word full PendSV save + 1
  alignment-slack word) and a 128-byte-aligned stack base; the initial frame's
  top is rounded down to 8 bytes, so odd-word stacks such as 113 or 1031 words
  leave one word unused at the top. It fills the usable stack with
  `STACK_FILL_PATTERN = 0xA5A5_A5A5`, writes the canary at word 32 (the first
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
  and holder tasks), two 112-word stacks (the minimum-stack task and the
  validation stack), a 64-byte alignment-probe buffer, and the volatile
  scenario flags/received array. The Rust `qemu-capi` binary adds no heap; the
  C demo is compiled freestanding with `-fno-builtin` and has no libc startup
  or allocation. ABI version 4 exposes the existing kernel timer and watchdog
  tables through caller-owned event/timer storage and a 16-byte snapshot; it
  adds no kernel heap or new external buffers.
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
- Static globals in `qemu-m3` account for 2088 bytes of `.bss`: the
  preemptive runtime cell (`RUNTIME`, `0x800` / 2048 bytes, including its stack
  bounds, task snapshot table with per-task CPU ticks, priority array, and
  1,152-byte idle stack) plus 40 bytes of scenario-active flag, Timer0
  self-test state, SysTick tick counter, fault hook pointers, and the
  `IrqSignal<8>` mailbox.
- In the preemptive images, `.bss` includes the static 4 KiB task stacks
  (8192 bytes total for two tasks; 16384 bytes for four tasks in
  `qemu-preempt-priority`; 16384 bytes for four tasks in
  `qemu-preempt-mutex`; 20480 bytes for five tasks in `nano-rx`; 8192 bytes
  for two tasks in `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
  `qemu-irq-priority`, and `qemu-events-timeouts`; 4096 bytes for the single
  executor task in `qemu-async-exec`; 16384 bytes for the four stacks in
  `qemu-timers-exit`; 8192 bytes for two stacks in `qemu-mpu-guard` and
  `qemu-watchdog`; 4096 bytes plus the 256-byte below-guard sentinel in
  `qemu-mpu-recursion`; 4096 bytes for the single stack in `robot_motor`), the
  runtime's 1 KiB idle stack plus its 128-byte guard, platform statics, and
  small atomic scenario state (progress counters, wake/delta tables, error
  masks, canary address, queue state, and completion flags). `nano-rx`
  additionally stores `uart_rx`'s `Queue<64>`, the 8-entry demo queue, the
  8-byte shell event group, the shell timer callback count, RX loss counters,
  and the shell/demo state in `.bss`. `qemu-irq-priority` stores its
  1-message queue and urgent/kernel-aware scenario flags in `.bss`; its
  `URGENT_SPAWN_STACK` is the second static 4 KiB task stack. `qemu-async-exec`
  stores its `WakeSet`, static waker descriptors, async wake queue, and
  scenario flags in `.bss`; its `AsyncExecutor<2>` and pinned futures live on
  the executor task stack. `qemu-capi` stores two 4 KiB C task stacks (8192
  bytes), two 256-word stacks (2048 bytes: ephemeral and holder tasks), two
  112-word stacks (704 bytes total: the minimum-stack task and the validation
  stack), a 64-byte probe buffer, C mutex/queue/event/timer objects, the
  watchdog snapshot, and scenario flags in `.bss`. In
  `qemu-preempt-overflow`, `EXPECTED_TASK_ID` has a nonzero
  initial value (`u32::MAX`); in `qemu-preempt-priority`, `IDLE_BEFORE_HIGH_WAKE`
  is initialized to `u32::MAX`. Each adds 4 bytes to `.data`, for 112 bytes
  total. `qemu-preempt-mutex` adds four 8-byte static mutexes (owner sentinel
  `u32::MAX`), for 140 bytes total. `nano-rx` is 120 bytes (108-byte
  `DIAGNOSTICS`, the 8-byte static demo mutex, and the 4-byte shell timer
  handle initialized with `NO_TIMER_SLOT`); `qemu-irq-priority` and
  `qemu-events-timeouts` are 120 bytes each (108-byte `DIAGNOSTICS`, an 8-byte
  static mutex, and a 4-byte timer handle); `qemu-timers-exit` is 124 bytes
  (108-byte `DIAGNOSTICS`, an 8-byte static mutex, and two 4-byte timer
  handles); `qemu-capi`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
  `qemu-async-exec`, `qemu-mpu-guard`, `qemu-mpu-recursion`, `robot_motor`, and
  the remaining images keep the 108-byte default (`DIAGNOSTICS` only).
  `qemu-watchdog` adds a nonzero-initialized 4-byte task-ID atomic for 112
  bytes total.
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

Measured from the final release images (all nineteen) built on `rustc 1.101.0`
on 2026-12-28; see [BENCHMARKS.md](BENCHMARKS.md) for exact commands, file
sizes, and SHA-256 hashes. QEMU was **not** run for v1.0.0 in this environment.
Every number below is a static host-side ELF measurement, not a runtime or
real-time measurement.

### Section breakdown

| Image | `.vector_table` | `.text` | `.rodata` | `.data` | `.bss` | `.uninit` | Flat `.bin` | ELF on disk |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `qemu-m3` | 192 | 19020 | 4412 | 108 | 2088 | 0 | 23732 (`0x5CB4`) | 583132 |
| `qemu-preempt-yield` | 192 | 18096 | 4092 | 108 | 10308 | 0 | 22488 (`0x57D8`) | 553920 |
| `qemu-preempt-slice` | 192 | 18328 | 4232 | 108 | 10300 | 0 | 22860 (`0x594C`) | 555472 |
| `qemu-preempt-sleep` | 192 | 18036 | 4140 | 108 | 10320 | 0 | 22476 (`0x57CC`) | 558304 |
| `qemu-preempt-overflow` | 192 | 17512 | 3912 | 112 | 10280 | 0 | 21728 (`0x54E0`) | 550200 |
| `qemu-preempt-priority` | 192 | 18620 | 4120 | 112 | 18548 | 0 | 23044 (`0x5A04`) | 565288 |
| `qemu-preempt-mutex` | 192 | 21048 | 4108 | 140 | 18632 | 0 | 25488 (`0x6390`) | 609608 |
| `qemu-preempt-queue` | 192 | 19444 | 4068 | 108 | 10348 | 0 | 23812 (`0x5D04`) | 593748 |
| `qemu-preempt-isr-sleep` | 192 | 18556 | 4044 | 108 | 10312 | 0 | 22900 (`0x5974`) | 577184 |
| `nano-rx` | 192 | 30352 | 6280 | 120 | 23160 | 0 | 36944 (`0x9050`) | 817108 |
| `qemu-capi` | 192 | 29932 | 3928 | 108 | 13696 | 0 | 34160 (`0x8570`) | 701812 |
| `qemu-irq-priority` | 192 | 23352 | 4100 | 120 | 10460 | 0 | 27764 (`0x6C74`) | 688736 |
| `qemu-async-exec` | 192 | 18888 | 4188 | 108 | 6228 | 0 | 23376 (`0x5B50`) | 595428 |
| `qemu-events-timeouts` | 192 | 22980 | 4024 | 120 | 10316 | 0 | 27316 (`0x6AB4`) | 667432 |
| `qemu-timers-exit` | 192 | 20904 | 4048 | 124 | 18480 | 0 | 25268 (`0x62B4`) | 628176 |
| `qemu-mpu-guard` | 192 | 18020 | 3896 | 108 | 10284 | 0 | 22216 (`0x56C8`) | 558712 |
| `qemu-mpu-recursion` | 192 | 17660 | 3936 | 108 | 6444 | 0 | 21896 (`0x5588`) | 558992 |
| `qemu-watchdog` | 192 | 18252 | 3952 | 112 | 10404 | 4 | 22508 (`0x57EC`) | 568308 |
| `robot_motor` | 192 | 18568 | 4232 | 108 | 6192 | 0 | 23100 (`0x5A3C`) | 563908 |

The flat `.bin` is `.vector_table + .text + .rodata + .data`; the `.data` load
image lives in the code region and is copied to RAM at boot. ELF sizes include
DWARF debug information and symbol tables from `debug = true`. `llvm-size -B`
reports the combined `text` (`.vector_table + .text + .rodata`), `data`, and
`bss` (including `.uninit` where present; `qemu-watchdog` reports 10408).

### Section addresses (VMA; `.data` also shows its LMA in the code region)

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4B0C` | `0x2000_0000` / `0x0000_5C48` | `0x2000_0080` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4770` | `0x2000_0000` / `0x0000_576C` | `0x2000_0080` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4858` | `0x2000_0000` / `0x0000_58E0` | `0x2000_0080` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4734` | `0x2000_0000` / `0x0000_5760` | `0x2000_0080` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4528` | `0x2000_0000` / `0x0000_5470` | `0x2000_0080` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_497C` | `0x2000_0000` / `0x0000_5994` | `0x2000_0080` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00C0` | `0x0000_52F8` | `0x2000_0000` / `0x0000_6304` | `0x2000_0100` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4CB4` | `0x2000_0000` / `0x0000_5C98` | `0x2000_0080` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_493C` | `0x2000_0000` / `0x0000_5908` | `0x2000_0080` |
| `nano-rx` | `0x0000_0000` | `0x0000_00C0` | `0x0000_7750` | `0x2000_0000` / `0x0000_8FD8` | `0x2000_0080` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00C0` | `0x0000_75AC` | `0x2000_0000` / `0x0000_8504` | `0x2000_0080` |
| `qemu-irq-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5BF8` | `0x2000_0000` / `0x0000_6BFC` | `0x2000_0080` |
| `qemu-async-exec` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4A88` | `0x2000_0000` / `0x0000_5AE4` | `0x2000_0080` |
| `qemu-events-timeouts` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5A84` | `0x2000_0000` / `0x0000_6A3C` | `0x2000_0080` |
| `qemu-timers-exit` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5268` | `0x2000_0000` / `0x0000_6238` | `0x2000_0080` |
| `qemu-mpu-guard` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4724` | `0x2000_0000` / `0x0000_565C` | `0x2000_0080` |
| `qemu-mpu-recursion` | `0x0000_0000` | `0x0000_00C0` | `0x0000_45BC` | `0x2000_0000` / `0x0000_551C` | `0x2000_0080` |
| `qemu-watchdog` | `0x0000_0000` | `0x0000_00C0` | `0x0000_480C` | `0x2000_0000` / `0x0000_577C` | `0x2000_0080` |
| `robot_motor` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4948` | `0x2000_0000` / `0x0000_59D0` | `0x2000_0080` |

Notes:

- `.data` is the 108-byte `DIAGNOSTICS` block plus nonzero-initialized image
  state: 4-byte atomics in `qemu-preempt-overflow`/`qemu-preempt-priority`
  (112 bytes), four 8-byte mutexes in `qemu-preempt-mutex` (140 bytes), a mutex
  plus two 4-byte `SoftwareTimer` handles in `qemu-timers-exit` (124 bytes), a
  mutex plus a 4-byte timer handle in `qemu-events-timeouts` and
  `qemu-irq-priority` (120 bytes each), `DEMO_LOCK` plus `SHELL_TIMER` in
  `nano-rx` (120 bytes), and a 4-byte task-ID atomic in `qemu-watchdog` (112
  bytes). All other images keep the 108-byte default.
- `qemu-watchdog` is the only image with `.uninit` (4 bytes, the reset marker).
- The ELFs are dominated by DWARF debug information and symbol tables; they
  should not be compared with the code-region capacity.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 23732 bytes (`0x5CB4`) | 4194304 bytes | 4170572 bytes | 0.566% |
| `qemu-preempt-yield` | 22488 bytes (`0x57D8`) | 4194304 bytes | 4171816 bytes | 0.536% |
| `qemu-preempt-slice` | 22860 bytes (`0x594C`) | 4194304 bytes | 4171444 bytes | 0.545% |
| `qemu-preempt-sleep` | 22476 bytes (`0x57CC`) | 4194304 bytes | 4171828 bytes | 0.536% |
| `qemu-preempt-overflow` | 21728 bytes (`0x54E0`) | 4194304 bytes | 4172576 bytes | 0.518% |
| `qemu-preempt-priority` | 23044 bytes (`0x5A04`) | 4194304 bytes | 4171260 bytes | 0.549% |
| `qemu-preempt-mutex` | 25488 bytes (`0x6390`) | 4194304 bytes | 4168816 bytes | 0.608% |
| `qemu-preempt-queue` | 23812 bytes (`0x5D04`) | 4194304 bytes | 4170492 bytes | 0.568% |
| `qemu-preempt-isr-sleep` | 22900 bytes (`0x5974`) | 4194304 bytes | 4171404 bytes | 0.546% |
| `nano-rx` | 36944 bytes (`0x9050`) | 4194304 bytes | 4157360 bytes | 0.881% |
| `qemu-capi` | 34160 bytes (`0x8570`) | 4194304 bytes | 4160144 bytes | 0.814% |
| `qemu-irq-priority` | 27764 bytes (`0x6C74`) | 4194304 bytes | 4166540 bytes | 0.662% |
| `qemu-async-exec` | 23376 bytes (`0x5B50`) | 4194304 bytes | 4170928 bytes | 0.557% |
| `qemu-events-timeouts` | 27316 bytes (`0x6AB4`) | 4194304 bytes | 4166988 bytes | 0.651% |
| `qemu-timers-exit` | 25268 bytes (`0x62B4`) | 4194304 bytes | 4169036 bytes | 0.602% |
| `qemu-mpu-guard` | 22216 bytes (`0x56C8`) | 4194304 bytes | 4172088 bytes | 0.530% |
| `qemu-mpu-recursion` | 21896 bytes (`0x5588`) | 4194304 bytes | 4172408 bytes | 0.522% |
| `qemu-watchdog` | 22508 bytes (`0x57EC`) | 4194304 bytes | 4171796 bytes | 0.537% |
| `robot_motor` | 23100 bytes (`0x5A3C`) | 4194304 bytes | 4171204 bytes | 0.551% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 2088 | 0 | 2196 bytes | 4192108 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-yield` | 108 | 10308 | 0 | 10416 bytes | 4183888 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-slice` | 108 | 10300 | 0 | 10408 bytes | 4183896 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-sleep` | 108 | 10320 | 0 | 10428 bytes | 4183876 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-overflow` | 112 | 10280 | 0 | 10392 bytes | 4183912 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-priority` | 112 | 18548 | 0 | 18660 bytes | 4175644 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-mutex` | 140 | 18632 | 0 | 18772 bytes | 4175532 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-queue` | 108 | 10348 | 0 | 10456 bytes | 4183848 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-isr-sleep` | 108 | 10312 | 0 | 10420 bytes | 4183884 bytes (of 4194304) | `0x2040_0000` |
| `nano-rx` | 120 | 23160 | 0 | 23280 bytes | 4171024 bytes (of 4194304) | `0x2040_0000` |
| `qemu-capi` | 108 | 13696 | 0 | 13804 bytes | 4180500 bytes (of 4194304) | `0x2040_0000` |
| `qemu-irq-priority` | 120 | 10460 | 0 | 10580 bytes | 4183724 bytes (of 4194304) | `0x2040_0000` |
| `qemu-async-exec` | 108 | 6228 | 0 | 6336 bytes | 4187968 bytes (of 4194304) | `0x2040_0000` |
| `qemu-events-timeouts` | 120 | 10316 | 0 | 10436 bytes | 4183868 bytes (of 4194304) | `0x2040_0000` |
| `qemu-timers-exit` | 124 | 18480 | 0 | 18604 bytes | 4175700 bytes (of 4194304) | `0x2040_0000` |
| `qemu-mpu-guard` | 108 | 10284 | 0 | 10392 bytes | 4183912 bytes (of 4194304) | `0x2040_0000` |
| `qemu-mpu-recursion` | 108 | 6444 | 0 | 6552 bytes | 4187752 bytes (of 4194304) | `0x2040_0000` |
| `qemu-watchdog` | 112 | 10404 | 4 | 10520 bytes | 4183784 bytes (of 4194304) | `0x2040_0000` |
| `robot_motor` | 108 | 6192 | 0 | 6300 bytes | 4188004 bytes (of 4194304) | `0x2040_0000` |

### Static stack reservations and stack measurements

Every image links the preemptive runtime cell, which contains the built-in idle
stack: 288 words total (1,152 bytes = 32-word/128-byte MPU guard + 256-word idle
slice including its canary). Each static task stack includes its own 32-word
(128-byte) no-access MPU guard at the low end and a canary at word 32. Main stack
(MSP) space is not a fixed reservation; it grows down from `0x2040_0000`
toward `__ebss`.

| Image | Static task stacks | Idle stack | Total static stack | Main-stack headroom | Notes |
| --- | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 0 | 1152 | 1152 | 4192108 | Cooperative tasks share MSP; runtime cell still contains the idle stack |
| `qemu-preempt-yield` | 2 x 4096 = 8192 | 1152 | 9344 | 4183888 | Two 4 KiB task stacks |
| `qemu-preempt-slice` | 2 x 4096 = 8192 | 1152 | 9344 | 4183896 | Two 4 KiB task stacks |
| `qemu-preempt-sleep` | 2 x 4096 = 8192 | 1152 | 9344 | 4183876 | Two 4 KiB task stacks |
| `qemu-preempt-overflow` | 2 x 4096 = 8192 | 1152 | 9344 | 4183912 | Two 4 KiB task stacks |
| `qemu-preempt-priority` | 4 x 4096 = 16384 | 1152 | 17536 | 4175644 | Four 4 KiB task stacks |
| `qemu-preempt-mutex` | 4 x 4096 = 16384 | 1152 | 17536 | 4175532 | Four 4 KiB task stacks |
| `qemu-preempt-queue` | 2 x 4096 = 8192 | 1152 | 9344 | 4183848 | Two 4 KiB task stacks |
| `qemu-preempt-isr-sleep` | 2 x 4096 = 8192 | 1152 | 9344 | 4183884 | Two 4 KiB task stacks |
| `nano-rx` | 5 x 4096 = 20480 | 1152 | 21632 | 4171024 | Shell, heartbeat, worker, demo producer, demo consumer |
| `qemu-capi` | 2 x 4096 + 2 x 1024 + 2 x 448 = 11136 | 1152 | 12288 | 4180500 | LOW/HIGH 4 KiB; ephemeral/holder 256 words; minimum-stack task and validation stack 112 words (32 guard + 80 usable) |
| `qemu-irq-priority` | 2 x 4096 = 8192 | 1152 | 9344 | 4183724 | One task stack plus one reserved for the urgent-spawn rejection check |
| `qemu-async-exec` | 1 x 4096 = 4096 | 1152 | 5248 | 4187968 | One executor task stack |
| `qemu-events-timeouts` | 2 x 4096 = 8192 | 1152 | 9344 | 4183868 | HIGH/LOW |
| `qemu-timers-exit` | 4 x 4096 = 16384 | 1152 | 17536 | 4175700 | Initial LOW/controller pair plus two replacement stacks |
| `qemu-mpu-guard` | 2 x 4096 = 8192 | 1152 | 9344 | 4183912 | Two 4 KiB task stacks |
| `qemu-mpu-recursion` | 1 x 4096 = 4096 | 1152 | 5248 | 4187752 | One task stack with a 64-word sentinel region below the guard |
| `qemu-watchdog` | 2 x 4096 = 8192 | 1152 | 9344 | 4183784 | Keeper and critical tasks; 4-byte `.uninit` marker separate |
| `robot_motor` | 1 x 4096 = 4096 | 1152 | 5248 | 4188004 | One 4 KiB control task stack |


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
  final v1.0.0 refresh.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. All nineteen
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
| `qemu-m3` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_2595 (weak default)` | `0x0000_0239` | `0x0000_2595 (weak default)` | 0 |
| `qemu-preempt-yield` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0429` | `0x0000_216D (weak default)` | `0x0000_04C9` | `0x0000_216D (weak default)` | 0 |
| `qemu-preempt-slice` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0429` | `0x0000_2251 (weak default)` | `0x0000_04F1` | `0x0000_2251 (weak default)` | 0 |
| `qemu-preempt-sleep` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_212D (weak default)` | `0x0000_02B9` | `0x0000_212D (weak default)` | 0 |
| `qemu-preempt-overflow` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_1F09 (weak default)` | `0x0000_02A1` | `0x0000_1F09 (weak default)` | 0 |
| `qemu-preempt-priority` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_22D1 (weak default)` | `0x0000_02B9` | `0x0000_22D1 (weak default)` | 0 |
| `qemu-preempt-mutex` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_2BED (weak default)` | `0x0000_02FD` | `0x0000_2BED (weak default)` | 0 |
| `qemu-preempt-queue` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_2621 (weak default)` | `0x0000_02B9` | `0x0000_2621 (weak default)` | 0 |
| `qemu-preempt-isr-sleep` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_2331 (weak default)` | `0x0000_02B9` | `0x0000_2331 (weak default)` | 0 |
| `nano-rx` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_02DD (strong handler)` | `0x0000_02A1` | `0x0000_4675 (weak default)` | 0 |
| `qemu-capi` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_2639 (weak default)` | `0x0000_02B5` | `0x0000_02F9 (strong handler)` | 0 |
| `qemu-irq-priority` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_35E5 (weak default)` | `0x0000_0235` | `0x0000_0381 (strong handler)` | 0 |
| `qemu-async-exec` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_2479 (weak default)` | `0x0000_02B9` | `0x0000_2479 (weak default)` | 0 |
| `qemu-events-timeouts` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_3405 (weak default)` | `0x0000_02B5` | `0x0000_3405 (weak default)` | 0 |
| `qemu-timers-exit` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_2C25 (weak default)` | `0x0000_02B9` | `0x0000_2C25 (weak default)` | 0 |
| `qemu-mpu-guard` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_2059 (weak default)` | `0x0000_02A1` | `0x0000_2059 (weak default)` | 0 |
| `qemu-mpu-recursion` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_1FC9 (weak default)` | `0x0000_02A1` | `0x0000_1FC9 (weak default)` | 0 |
| `qemu-watchdog` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_21FD (weak default)` | `0x0000_02A1` | `0x0000_21FD (weak default)` | 0 |
| `robot_motor` | `0x2040_0000` | `0x0000_00C1` | `0x0000_0119` | `0x0000_0179` | `0x0000_019F` | `0x0000_0201` | `0x0000_23FD (weak default)` | `0x0000_02B9` | `0x0000_02F5 (strong handler)` | 0 |


All non-reserved entries point into the code region with the Thumb bit (bit 0)
set. `tests/verify_image.ps1` checks the initial SP, Reset and HardFault
vectors, every non-zero vector's Thumb bit and code-region range, and the
section bounds. This is a host-side structural check; it does not execute the
image.

## Memory limitations

- One MPU region (region 0) guards the 128-byte region immediately below the
  running stack's canary. A write into that guard faults in `MemManage` with
  `DACCVIOL`/`MMARVALID` and `MMFAR` at the guard base before modifying memory;
  exception stacking into the guard sets `MSTKERR` and is reported as
  `MemManage` without reading the failed frame. The guard does not isolate
  memory outside that 128-byte region, and a very large local frame can skip
  over the guard in one stack-pointer adjustment; the `PendSV` canary and
  saved-PSP bounds check remains as after-the-fact detection for deliberate
  canary damage, an out-of-bounds saved PSP, or such a skipped guard.
- Preemptive tasks have fixed 4 KiB stacks (32 guard words + 992 usable words),
  except the `qemu-capi` minimum-stack task, which uses a 112-word stack (32
  guard words + 80 usable words); the built-in idle task has a fixed 1 KiB
  usable stack plus its 128-byte guard (288 words / 1,152 bytes total). `nano-rx`
  reports fill-pattern peak stack use for its five tasks at runtime, but actual
  stack depth for all images is unmeasured in this environment, and the static
  `.bss`/`.data` sizes do not bound stack usage.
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
