# NANO-RX Memory Map (v0.2.0)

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
  `nano-rx` also places its 8-byte `DEMO_LOCK` mutex in `.data`, and
  `qemu-irq-priority` places its 8-byte `MUTEX` in `.data`, making those
  images' `.data` 116 bytes (`0x74`).
- In `qemu-m3`, the six scenario task values, the `Executor::<8>` value, and
  the platform/clock handles are local variables in `main`, so they live on the
  **main stack** (MSP), not in `.bss`. They are statically sized and never
  heap-allocated, but they are not included in the ELF `.bss` measurement.
- Static globals in `qemu-m3` account for 1432 bytes of `.bss`: the
  scenario-active flag, Timer0 self-test state, SysTick tick counter, fault
  hook pointers, the `IrqSignal<8>` mailbox, and the preemptive runtime cell
  (including its stack bounds, task snapshot table with per-task CPU ticks,
  priority array, and 1 KiB idle stack).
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
  is initialized to `u32::MAX`; `qemu-preempt-mutex` adds nonzero-initialized
  scenario/error flags. Each adds to `.data`: 112 bytes for overflow/priority
  and 140 bytes for mutex (108-byte `DIAGNOSTICS` plus four 8-byte static
  mutexes); `nano-rx` is 120 bytes (108-byte `DIAGNOSTICS`, the 8-byte static
  demo mutex, and the 4-byte shell timer handle initialized with
  `NO_TIMER_SLOT`); `qemu-irq-priority` is 116 bytes (108-byte `DIAGNOSTICS`
  plus an 8-byte static mutex); `qemu-capi`, queue, and ISR-sleep images keep
  the 108-byte default. `qemu-mpu-guard` keeps the 108-byte `.data` default
  (`DIAGNOSTICS` only); `qemu-watchdog` adds a nonzero-initialized 4-byte
  task-ID atomic for 112 bytes total; `robot_motor` keeps the 108-byte default
  (`DIAGNOSTICS` only).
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
on 2026-12-27; see [BENCHMARKS.md](BENCHMARKS.md) for exact commands, file
sizes, and SHA-256 hashes. QEMU was **not** run for v0.2.0 in this environment.
Every number below is a static host-side ELF measurement, not a runtime or
real-time measurement.

### Section breakdown

| Image | `.vector_table` | `.text` | `.rodata` | `.data` | `.bss` | `.uninit` | Flat `.bin` | ELF on disk |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `qemu-m3` | 192 | 18924 | 4412 | 108 | 1960 | 0 | 23636 (`0x5C54`) | 581852 |
| `qemu-preempt-yield` | 192 | 17976 | 4092 | 108 | 10180 | 0 | 22368 (`0x5760`) | 552564 |
| `qemu-preempt-slice` | 192 | 18200 | 4232 | 108 | 10172 | 0 | 22732 (`0x58CC`) | 554088 |
| `qemu-preempt-sleep` | 192 | 17904 | 4140 | 108 | 10192 | 0 | 22344 (`0x5748`) | 556872 |
| `qemu-preempt-overflow` | 192 | 17384 | 3912 | 112 | 10152 | 0 | 21600 (`0x5460`) | 548968 |
| `qemu-preempt-priority` | 192 | 18476 | 4120 | 112 | 18420 | 0 | 22900 (`0x5974`) | 563840 |
| `qemu-preempt-mutex` | 192 | 20900 | 4108 | 140 | 18440 | 0 | 25340 (`0x62FC`) | 608100 |
| `qemu-preempt-queue` | 192 | 19284 | 4068 | 108 | 10220 | 0 | 23652 (`0x5C64`) | 592192 |
| `qemu-preempt-isr-sleep` | 192 | 18400 | 4044 | 108 | 10184 | 0 | 22744 (`0x58D8`) | 575772 |
| `nano-rx` | 192 | 29884 | 6280 | 120 | 22840 | 0 | 36476 (`0x8E7C`) | 813876 |
| `qemu-capi` | 192 | 29728 | 3928 | 108 | 13248 | 0 | 33956 (`0x84A4`) | 699864 |
| `qemu-irq-priority` | 192 | 23152 | 4100 | 120 | 10236 | 0 | 27564 (`0x6BAC`) | 686760 |
| `qemu-async-exec` | 192 | 18748 | 4188 | 108 | 6100 | 0 | 23240 (`0x5AC8`) | 594072 |
| `qemu-events-timeouts` | 192 | 22788 | 4024 | 120 | 10188 | 0 | 27124 (`0x69F4`) | 665568 |
| `qemu-timers-exit` | 192 | 20584 | 4048 | 124 | 18348 | 0 | 24948 (`0x6174`) | 624176 |
| `qemu-mpu-guard` | 192 | 17868 | 3896 | 108 | 10156 | 0 | 22064 (`0x5630`) | 557232 |
| `qemu-watchdog` | 192 | 18072 | 3952 | 112 | 10180 | 4 | 22328 (`0x5738`) | 566560 |
| `robot_motor` | 192 | 18432 | 4232 | 108 | 6064 | 0 | 22964 (`0x59B4`) | 562620 |

The flat `.bin` is `.vector_table + .text + .rodata + .data`; the `.data` load
image lives in the code region and is copied to RAM at boot. ELF sizes include
DWARF debug information and symbol tables from `debug = true`. `llvm-size -B`
reports the combined `text` (`.vector_table + .text + .rodata`), `data`, and
`bss` (including `.uninit` where present; `qemu-watchdog` reports 10184).

### Section addresses (VMA; `.data` also shows its LMA in the code region)

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4AAC` | `0x2000_0000` / `0x0000_5BE8` | `0x2000_0080` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00C0` | `0x0000_46F8` | `0x2000_0000` / `0x0000_56F4` | `0x2000_0080` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00C0` | `0x0000_47D8` | `0x2000_0000` / `0x0000_5860` | `0x2000_0080` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_46B0` | `0x2000_0000` / `0x0000_56DC` | `0x2000_0080` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00C0` | `0x0000_44A8` | `0x2000_0000` / `0x0000_53F0` | `0x2000_0080` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_48EC` | `0x2000_0000` / `0x0000_5904` | `0x2000_0080` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5264` | `0x2000_0000` / `0x0000_6270` | `0x2000_00A0` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4C14` | `0x2000_0000` / `0x0000_5BF8` | `0x2000_0080` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_48A0` | `0x2000_0000` / `0x0000_586C` | `0x2000_0080` |
| `nano-rx` | `0x0000_0000` | `0x0000_00C0` | `0x0000_757C` | `0x2000_0000` / `0x0000_8E04` | `0x2000_0080` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00C0` | `0x0000_74E0` | `0x2000_0000` / `0x0000_8438` | `0x2000_0080` |
| `qemu-irq-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5B30` | `0x2000_0000` / `0x0000_6B34` | `0x2000_0080` |
| `qemu-async-exec` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4A00` | `0x2000_0000` / `0x0000_5A5C` | `0x2000_0080` |
| `qemu-events-timeouts` | `0x0000_0000` | `0x0000_00C0` | `0x0000_59C4` | `0x2000_0000` / `0x0000_697C` | `0x2000_0080` |
| `qemu-timers-exit` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5128` | `0x2000_0000` / `0x0000_60F8` | `0x2000_0080` |
| `qemu-mpu-guard` | `0x0000_0000` | `0x0000_00C0` | `0x0000_468C` | `0x2000_0000` / `0x0000_55C4` | `0x2000_0080` |
| `qemu-watchdog` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4758` | `0x2000_0000` / `0x0000_56C8` | `0x2000_0080` |
| `robot_motor` | `0x0000_0000` | `0x0000_00C0` | `0x0000_48C0` | `0x2000_0000` / `0x0000_5948` | `0x2000_0080` |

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
| `qemu-m3` | 23636 bytes (`0x5C54`) | 4194304 bytes | 4170668 bytes | 0.564% |
| `qemu-preempt-yield` | 22368 bytes (`0x5760`) | 4194304 bytes | 4171936 bytes | 0.533% |
| `qemu-preempt-slice` | 22732 bytes (`0x58CC`) | 4194304 bytes | 4171572 bytes | 0.542% |
| `qemu-preempt-sleep` | 22344 bytes (`0x5748`) | 4194304 bytes | 4171960 bytes | 0.533% |
| `qemu-preempt-overflow` | 21600 bytes (`0x5460`) | 4194304 bytes | 4172704 bytes | 0.515% |
| `qemu-preempt-priority` | 22900 bytes (`0x5974`) | 4194304 bytes | 4171404 bytes | 0.546% |
| `qemu-preempt-mutex` | 25340 bytes (`0x62FC`) | 4194304 bytes | 4168964 bytes | 0.604% |
| `qemu-preempt-queue` | 23652 bytes (`0x5C64`) | 4194304 bytes | 4170652 bytes | 0.564% |
| `qemu-preempt-isr-sleep` | 22744 bytes (`0x58D8`) | 4194304 bytes | 4171560 bytes | 0.542% |
| `nano-rx` | 36476 bytes (`0x8E7C`) | 4194304 bytes | 4157828 bytes | 0.870% |
| `qemu-capi` | 33956 bytes (`0x84A4`) | 4194304 bytes | 4160348 bytes | 0.810% |
| `qemu-irq-priority` | 27564 bytes (`0x6BAC`) | 4194304 bytes | 4166740 bytes | 0.657% |
| `qemu-async-exec` | 23240 bytes (`0x5AC8`) | 4194304 bytes | 4171064 bytes | 0.554% |
| `qemu-events-timeouts` | 27124 bytes (`0x69F4`) | 4194304 bytes | 4167180 bytes | 0.647% |
| `qemu-timers-exit` | 24948 bytes (`0x6174`) | 4194304 bytes | 4169356 bytes | 0.595% |
| `qemu-mpu-guard` | 22064 bytes (`0x5630`) | 4194304 bytes | 4172240 bytes | 0.526% |
| `qemu-watchdog` | 22328 bytes (`0x5738`) | 4194304 bytes | 4171976 bytes | 0.532% |
| `robot_motor` | 22964 bytes (`0x59B4`) | 4194304 bytes | 4171340 bytes | 0.548% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 1960 | 0 | 2068 bytes | 4192236 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-yield` | 108 | 10180 | 0 | 10288 bytes | 4184016 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-slice` | 108 | 10172 | 0 | 10280 bytes | 4184024 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-sleep` | 108 | 10192 | 0 | 10300 bytes | 4184004 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-overflow` | 112 | 10152 | 0 | 10264 bytes | 4184040 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-priority` | 112 | 18420 | 0 | 18532 bytes | 4175772 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-mutex` | 140 | 18440 | 0 | 18580 bytes | 4175724 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-queue` | 108 | 10220 | 0 | 10328 bytes | 4183976 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-isr-sleep` | 108 | 10184 | 0 | 10292 bytes | 4184012 bytes (of 4194304) | `0x2040_0000` |
| `nano-rx` | 120 | 22840 | 0 | 22960 bytes | 4171344 bytes (of 4194304) | `0x2040_0000` |
| `qemu-capi` | 108 | 13248 | 0 | 13356 bytes | 4180948 bytes (of 4194304) | `0x2040_0000` |
| `qemu-irq-priority` | 120 | 10236 | 0 | 10356 bytes | 4183948 bytes (of 4194304) | `0x2040_0000` |
| `qemu-async-exec` | 108 | 6100 | 0 | 6208 bytes | 4188096 bytes (of 4194304) | `0x2040_0000` |
| `qemu-events-timeouts` | 120 | 10188 | 0 | 10308 bytes | 4183996 bytes (of 4194304) | `0x2040_0000` |
| `qemu-timers-exit` | 124 | 18348 | 0 | 18472 bytes | 4175832 bytes (of 4194304) | `0x2040_0000` |
| `qemu-mpu-guard` | 108 | 10156 | 0 | 10264 bytes | 4184040 bytes (of 4194304) | `0x2040_0000` |
| `qemu-watchdog` | 112 | 10180 | 4 | 10296 bytes | 4184008 bytes (of 4194304) | `0x2040_0000` |
| `robot_motor` | 108 | 6064 | 0 | 6172 bytes | 4188132 bytes (of 4194304) | `0x2040_0000` |

### Static stack reservations and stack measurements

Every image links the preemptive runtime cell, which contains the built-in idle
stack: 288 words total (1,152 bytes = 32-word/128-byte MPU guard + 256-word idle
slice including its canary). Each static task stack includes its own 32-word
(128-byte) no-access MPU guard at the low end and a canary at word 32. Main stack
(MSP) space is not a fixed reservation; it grows down from `0x2040_0000`
toward `__ebss`.

| Image | Static task stacks | Idle stack | Total static stack | Main-stack headroom | Notes |
| --- | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 0 | 1152 | 1152 | 4192236 | Cooperative tasks share MSP; runtime cell still contains idle stack |
| `qemu-preempt-yield` | 2 x 4096 = 8192 | 1152 | 9344 | 4184016 | Two 4 KiB task stacks |
| `qemu-preempt-slice` | 2 x 4096 = 8192 | 1152 | 9344 | 4184024 | Two 4 KiB task stacks |
| `qemu-preempt-sleep` | 2 x 4096 = 8192 | 1152 | 9344 | 4184004 | Two 4 KiB task stacks |
| `qemu-preempt-overflow` | 2 x 4096 = 8192 | 1152 | 9344 | 4184040 | Two 4 KiB task stacks |
| `qemu-preempt-priority` | 4 x 4096 = 16384 | 1152 | 17536 | 4175772 | Four 4 KiB task stacks |
| `qemu-preempt-mutex` | 4 x 4096 = 16384 | 1152 | 17536 | 4175724 | Four 4 KiB task stacks |
| `qemu-preempt-queue` | 2 x 4096 = 8192 | 1152 | 9344 | 4183976 | Two 4 KiB task stacks |
| `qemu-preempt-isr-sleep` | 2 x 4096 = 8192 | 1152 | 9344 | 4184012 | Two 4 KiB task stacks |
| `nano-rx` | 5 x 4096 = 20480 | 1152 | 21632 | 4171344 | Shell, heartbeat, worker, demo producer, demo consumer |
| `qemu-capi` | 2 x 4096 + 2 x 1024 + 2 x 448 = 11136 | 1152 | 12288 | 4180948 | LOW/HIGH 4 KiB; ephemeral/holder 256 words; minimum-stack task and validation stack 112 words (32 guard + 80 usable) |
| `qemu-irq-priority` | 2 x 4096 = 8192 | 1152 | 9344 | 4183948 | One task stack plus one reserved for the urgent-spawn rejection check |
| `qemu-async-exec` | 1 x 4096 = 4096 | 1152 | 5248 | 4188096 | One executor task stack |
| `qemu-events-timeouts` | 2 x 4096 = 8192 | 1152 | 9344 | 4183996 | HIGH/LOW |
| `qemu-timers-exit` | 4 x 4096 = 16384 | 1152 | 17536 | 4175832 | Initial LOW/controller pair plus two replacement stacks |
| `qemu-mpu-guard` | 2 x 4096 = 8192 | 1152 | 9344 | 4184040 | Two 4 KiB task stacks |
| `qemu-mpu-recursion` | 1 x 4096 = 4096 | 1152 | 5248 | 4184040 | One task stack with a 64-word sentinel region below the guard |
| `qemu-watchdog` | 2 x 4096 = 8192 | 1152 | 9344 | 4184008 | Keeper and critical tasks; 4-byte `.uninit` marker separate |
| `robot_motor` | 1 x 4096 = 4096 | 1152 | 5248 | 4188132 | One 4 KiB control task stack |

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
  final item 9 refresh.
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

| Field | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `nano-rx` | `qemu-capi` | `qemu-irq-priority` | `qemu-async-exec` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Initial MSP | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` |
| Reset vector | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` |
| HardFault vector | `0x0000_47DB` | `0x0000_4101` | `0x0000_41DD` | `0x0000_40B5` | `0x0000_3EAF` | `0x0000_42ED` | `0x0000_4691` | `0x0000_4609` | `0x0000_4273` | `0x0000_5909` | `0x0000_5237` | `0x0000_4B7B` | `0x0000_44BF` |
| SVCall vector | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` |
| PendSV vector | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` |
| SysTick vector | `0x0000_01E9` | `0x0000_0411` | `0x0000_0411` | `0x0000_01E9` | `0x0000_01E9` | `0x0000_01E9` | `0x0000_01E9` | `0x0000_01E9` | `0x0000_01E9` | `0x0000_01E9` | `0x0000_01E9` | `0x0000_01E9` | `0x0000_01E9` |
| UART0RX vector (IRQ 0) | `0x0000_2311` (weak default) | `0x0000_1D61` (weak default) | `0x0000_1E3D` (weak default) | `0x0000_1D15` (weak default) | `0x0000_1AF5` (weak default) | `0x0000_1EA9` (weak default) | `0x0000_2239` (weak default) | `0x0000_21C9` (weak default) | `0x0000_1EC5` (weak default) | `0x0000_0261` (strong handler) | `0x0000_1B59` (weak default) | `0x0000_27E1` (weak default) | `0x0000_205D` (weak default) |
| Timer0 vector (IRQ 8) | `0x0000_0221` | `0x0000_0451` | `0x0000_0471` | `0x0000_023D` | `0x0000_0229` | `0x0000_0239` | `0x0000_0281` | `0x0000_0239` | `0x0000_0239` | `0x0000_0225` | `0x0000_0239` | `0x0000_021D` | `0x0000_0239` |
| Timer1 vector (IRQ 9) | `0x0000_2311` (weak default) | `0x0000_1D61` (weak default) | `0x0000_1E3D` (weak default) | `0x0000_1D15` (weak default) | `0x0000_1AF5` (weak default) | `0x0000_1EA9` (weak default) | `0x0000_2239` (weak default) | `0x0000_21C9` (weak default) | `0x0000_1EC5` (weak default) | `0x0000_2BE1` (weak default) | `0x0000_027D` (strong handler) | `0x0000_0339` (strong handler) | `0x0000_205D` (weak default) |
| Reserved system entries (7-10, 13) | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` |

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
