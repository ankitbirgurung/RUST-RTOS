# NANO-RX Memory Map (v0.2.0)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine, built as eighteen
images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
`nano-rx`, `robot_motor`, `qemu-capi`, `qemu-irq-priority`, `qemu-async-exec`,
`qemu-events-timeouts`, `qemu-timers-exit`, `qemu-mpu-guard`, and
`qemu-watchdog`). It is an Arm Cortex-M4 board model, not an STM32 and not an
x86 386.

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
the 88-word (352-byte: 8 MPU guard words + 80 usable words) minimum-stack task,
the 88-word validation stack, the C-owned mutex/queue/event/timer objects, the
watchdog-info snapshot and scenario flags all live in `.bss`; the C demo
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
static PSP stack plus a 32-byte MPU guard. Interrupts and `PendSV` continue to
use MSP. Each preemptive task stack and the idle stack starts with a 32-byte
no-access MPU guard region, followed by a canary word at word 8 and the usable
stack. `PendSV` reprograms MPU region 0 for the incoming task (or idle), and the
MPU is enabled with the first task's guard at `try_start`; the switch-time
canary/PSP check remains as after-the-fact detection for deliberate canary
damage or an out-of-bounds saved PSP.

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
  counter), and the built-in idle task's 32-byte-aligned 1 KiB (`256` x `u32`)
  usable stack preceded by a 32-byte guard. Each preemptive task's stack is a
  separate 32-byte-aligned static 4 KiB array supplied by the firmware, not a
  heap allocation. The first 8 words (32 bytes) are reserved as the no-access
  MPU guard; `spawn` requires at least 88 total words (8 guard words + 80
  usable words: canary + 52-word initial frame + 26-word full PendSV save + 1
  alignment-slack word) and a 32-byte-aligned stack base; the initial frame's
  top is rounded down to 8 bytes, so odd-word stacks such as 89 or 1031 words
  leave one word unused at the top. It fills the usable stack with
  `STACK_FILL_PATTERN = 0xA5A5_A5A5`, writes the canary at word 8 (the first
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
  and holder tasks), two 88-word stacks (the minimum-stack task and the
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
  `qemu-watchdog`; 4096 bytes for the single stack in `robot_motor`), the
  runtime's 1 KiB idle stack plus its 32-byte guard, platform statics, and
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
  88-word stacks (704 bytes total: the minimum-stack task and the validation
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

Measured from the release images built on `rustc 1.101.0` (see
[BENCHMARKS.md](BENCHMARKS.md) for exact commands, file sizes, and hashes).
QEMU was **not** run for v0.2.0 in this environment.

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `nano-rx` | `qemu-capi` | `qemu-irq-priority` | `qemu-async-exec` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 18236 (`0x473c`) | 16480 (`0x4060`) | 16700 (`0x413c`) | 16404 (`0x4014`) | 15888 (`0x3e10`) | 16972 (`0x424c`) | 17904 (`0x45f0`) | 17768 (`0x4568`) | 16852 (`0x41d4`) | 22632 (`0x5868`) | 20888 (`0x5198`) | 19164 (`0x4adc`) | 17440 (`0x4420`) | Reset/boot, kernel, architecture, MPS2 platform, firmware code; `nano-rx` adds the product shell, CPU reporting, demo, reboot, and shutdown; `qemu-capi` adds the C ABI and C demo object; `qemu-irq-priority` adds the urgent/kernel-aware interrupt priority scenario; `qemu-async-exec` adds the no-heap async executor scenario. |
| `.rodata` | 4368 (`0x1110`) | 3920 (`0xf50`) | 4060 (`0xfdc`) | 3968 (`0xf80`) | 3744 (`0xea0`) | 3948 (`0xf6c`) | 3912 (`0xf48`) | 3896 (`0xf38`) | 3872 (`0xf20`) | 4772 (`0x12a4`) | 3680 (`0xe60`) | 3928 (`0xf58`) | 4020 (`0xfb4`) | Strings, test names, and tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | 124 (`0x7c`) | 108 (`0x6c`) | 108 (`0x6c`) | 116 (`0x74`) | 108 (`0x6c`) | 116 (`0x74`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS`; overflow, priority, and mutex images add nonzero-initialized atomics; `nano-rx` adds the 8-byte `DEMO_LOCK`; `qemu-irq-priority` adds its 8-byte `MUTEX`. |
| `.bss` | 1432 (`0x598`) | 9648 (`0x25b0`) | 9640 (`0x25a8`) | 9660 (`0x25bc`) | 9620 (`0x2594`) | 17888 (`0x45e0`) | 13796 (`0x35e4`) | 9688 (`0x25d8`) | 9652 (`0x25b4`) | 22264 (`0x56f8`) | 10536 (`0x2928`) | 9660 (`0x25bc`) | 5568 (`0x15c0`) | Platform/firmware statics and runtime idle stack (with its 32-byte guard); preemptive images also include static 4 KiB task stacks with 32-byte guards (two in yield/slice/sleep/overflow/queue/isr-sleep/irq-priority, one in `qemu-async-exec`, four in priority, three in mutex, five in `nano-rx`); `qemu-capi` has two 4 KiB C stacks, two 88-word stacks (minimum-stack task and validation), probe bytes, and C objects. |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |
| **Flat binary (inspection only)** | **22904 (`0x5978`)** | **20700 (`0x50dc`)** | **21060 (`0x5244`)** | **20672 (`0x50c0`)** | **19936 (`0x4de0`)** | **21224 (`0x52e8`)** | **22132 (`0x5674`)** | **21964 (`0x55cc`)** | **21024 (`0x5220`)** | **27712 (`0x6c40`)** | **24868 (`0x6124`)** | **23400 (`0x5b68`)** | **21760 (`0x5500`)** | QEMU loads the ELF, not these `.bin` files. |
| **ELF file** | 635852 bytes on disk | 586456 bytes on disk | 588468 bytes on disk | 591240 bytes on disk | 582680 bytes on disk | 598240 bytes on disk | 552264 bytes on disk | 625132 bytes on disk | 610312 bytes on disk | 718644 bytes on disk | 645968 bytes on disk | 665012 bytes on disk | 629700 bytes on disk | Includes debug sections. |

Section addresses:

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_47FC` | `0x2000_0000` / `0x0000_590C` | `0x2000_0070` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4120` | `0x2000_0000` / `0x0000_5070` | `0x2000_0070` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_41FC` | `0x2000_0000` / `0x0000_51D8` | `0x2000_0070` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_40D4` | `0x2000_0000` / `0x0000_5054` | `0x2000_0070` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3ED0` | `0x2000_0000` / `0x0000_4D70` | `0x2000_0070` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_430C` | `0x2000_0000` / `0x0000_5278` | `0x2000_0070` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00c0` | `0x0000_46B0` | `0x2000_0000` / `0x0000_55F8` | `0x2000_0080` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4628` | `0x2000_0000` / `0x0000_5560` | `0x2000_0070` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4294` | `0x2000_0000` / `0x0000_51B4` | `0x2000_0070` |
| `nano-rx` | `0x0000_0000` | `0x0000_00c0` | `0x0000_5928` | `0x2000_0000` / `0x0000_6BCC` | `0x2000_0078` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00c0` | `0x0000_5258` | `0x2000_0000` / `0x0000_60B8` | `0x2000_0070` |
| `qemu-irq-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4B9C` | `0x2000_0000` / `0x0000_5AF4` | `0x2000_0078` |
| `qemu-async-exec` | `0x0000_0000` | `0x0000_00c0` | `0x0000_44E0` | `0x2000_0000` / `0x0000_5494` | `0x2000_0070` |

Notes on the table:

- `llvm-size -B` reports:
  - `qemu-m3`: `text = 22796`, `data = 108`, `bss = 1432`, `dec = 24336`.
  - `qemu-preempt-yield`: `text = 20592`, `data = 108`, `bss = 9648`,
    `dec = 30348`.
  - `qemu-preempt-slice`: `text = 20952`, `data = 108`, `bss = 9640`,
    `dec = 30700`.
  - `qemu-preempt-sleep`: `text = 20564`, `data = 108`, `bss = 9660`,
    `dec = 30332`.
  - `qemu-preempt-overflow`: `text = 19824`, `data = 112`, `bss = 9620`,
    `dec = 29556`.
  - `qemu-preempt-priority`: `text = 21112`, `data = 112`, `bss = 17888`,
    `dec = 39112`.
  - `qemu-preempt-mutex`: `text = 22008`, `data = 124`, `bss = 13796`,
    `dec = 35928`.
  - `qemu-preempt-queue`: `text = 21856`, `data = 108`, `bss = 9688`,
    `dec = 31652`.
  - `qemu-preempt-isr-sleep`: `text = 20916`, `data = 108`, `bss = 9652`,
    `dec = 30676`.
  - `nano-rx`: `text = 27596`, `data = 116`, `bss = 22264`,
    `dec = 49976`.
  - `qemu-capi`: `text = 24760`, `data = 108`, `bss = 10536`,
    `dec = 35404`.
  - `qemu-irq-priority`: `text = 23284`, `data = 116`, `bss = 9660`,
    `dec = 33060`.
  - `qemu-async-exec`: `text = 21652`, `data = 108`, `bss = 5568`,
    `dec = 27328`.
  `llvm-size`'s `text` column includes `.vector_table`, `.text`, and `.rodata`,
  but not the `.data` load image in the code region.
- The ELF `Total` from `llvm-size -A -x` includes `.debug_*`, `.comment`, and
  symbol tables. Those bytes are not part of the code-region image.
- `.data` is non-empty (108 bytes of `DIAGNOSTICS`; 112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority`; 124 bytes in
  `qemu-preempt-mutex`; 116 bytes in `nano-rx` and `qemu-irq-priority` for
  `DIAGNOSTICS` plus their 8-byte static mutexes; `qemu-capi` and the remaining
  images keep the 108-byte default). Its load
  address (LMA) is in the code region and
  `cortex-m-rt`'s `Reset` handler copies it to RAM at `0x2000_0000` before
  `main`. `tests/verify_image.ps1` includes `.data`'s LMA when checking the
  flat-binary length.
- The `.bin` files are inspection-only; QEMU is given the `.elf` files.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 22904 bytes (`0x5978`) | 4194304 bytes | 4171400 bytes | 0.546% |
| `qemu-preempt-yield` | 20700 bytes (`0x50dc`) | 4194304 bytes | 4173604 bytes | 0.494% |
| `qemu-preempt-slice` | 21060 bytes (`0x5244`) | 4194304 bytes | 4173244 bytes | 0.502% |
| `qemu-preempt-sleep` | 20672 bytes (`0x50c0`) | 4194304 bytes | 4173632 bytes | 0.493% |
| `qemu-preempt-overflow` | 19936 bytes (`0x4de0`) | 4194304 bytes | 4174368 bytes | 0.475% |
| `qemu-preempt-priority` | 21224 bytes (`0x52e8`) | 4194304 bytes | 4173080 bytes | 0.506% |
| `qemu-preempt-mutex` | 22132 bytes (`0x5674`) | 4194304 bytes | 4172172 bytes | 0.528% |
| `qemu-preempt-queue` | 21964 bytes (`0x55cc`) | 4194304 bytes | 4172340 bytes | 0.524% |
| `qemu-preempt-isr-sleep` | 21024 bytes (`0x5220`) | 4194304 bytes | 4173280 bytes | 0.501% |
| `nano-rx` | 27712 bytes (`0x6c40`) | 4194304 bytes | 4166592 bytes | 0.661% |
| `qemu-capi` | 24868 bytes (`0x6124`) | 4194304 bytes | 4169436 bytes | 0.593% |
| `qemu-irq-priority` | 23400 bytes (`0x5b68`) | 4194304 bytes | 4170904 bytes | 0.558% |
| `qemu-async-exec` | 21760 bytes (`0x5500`) | 4194304 bytes | 4172544 bytes | 0.519% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 1432 | 0 | 1540 bytes | 4192764 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-yield` | 108 | 9648 | 0 | 9756 bytes | 4184548 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-slice` | 108 | 9640 | 0 | 9748 bytes | 4184556 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-sleep` | 108 | 9660 | 0 | 9768 bytes | 4184536 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-overflow` | 112 | 9620 | 0 | 9732 bytes | 4184572 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-priority` | 112 | 17888 | 0 | 18000 bytes | 4176304 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-mutex` | 124 | 13796 | 0 | 13920 bytes | 4180384 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-queue` | 108 | 9688 | 0 | 9796 bytes | 4184508 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-isr-sleep` | 108 | 9652 | 0 | 9760 bytes | 4184544 bytes (of 4194304) | `0x2040_0000` |
| `nano-rx` | 116 | 22264 | 0 | 22380 bytes | 4171924 bytes (of 4194304) | `0x2040_0000` |
| `qemu-capi` | 108 | 10536 | 0 | 10644 bytes | 4183660 bytes (of 4194304) | `0x2040_0000` |
| `qemu-irq-priority` | 116 | 9660 | 0 | 9776 bytes | 4184528 bytes (of 4194304) | `0x2040_0000` |
| `qemu-async-exec` | 108 | 5568 | 0 | 5676 bytes | 4188628 bytes (of 4194304) | `0x2040_0000` |

- Static RAM usage is measured exactly from the ELF sections. Actual stack
  high-water use has **not** been measured in this environment because QEMU is
  not installed. `nano-rx` can report the fill-pattern peak per task at
  runtime through `tasks`; no such run has been collected here.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.
- `qemu-m3` has no per-task stacks; all cooperative tasks share MSP. All images
  include the preemptive runtime's 1 KiB idle stack in `.bss`. The yield,
  slice, sleep, overflow, queue, isr-sleep, and irq-priority images also place
  two static 4 KiB task stacks (8192 bytes) in `.bss`; `qemu-async-exec` places
  one static 4 KiB executor task stack (4096 bytes);
  `qemu-preempt-priority` places four (16384 bytes);
  `qemu-preempt-mutex` places four (16384 bytes); `nano-rx` places five
  (20480 bytes). `qemu-capi` places two static 4 KiB C task stacks (8192
  bytes), two 88-word stacks (704 bytes total: the minimum-stack task and the
  validation stack), a 64-byte probe buffer, and C ABI objects/flags in `.bss`
  (static RAM 10644 bytes).
- The "free before stack" figure is not a claim that all remaining RAM is safe
  for stack use; it is simply the space above static data.

### v1.0 item 3 measurements (host static image check, QEMU NOT RUN)

After adding event/timeout, software-timer, and task-exit code,
`tools/build.ps1` built and structurally verified all 16 images. The two new
images are `qemu-events-timeouts` (flash 25480 bytes, static RAM 9952 bytes:
`.data=120`, `.bss=9832`) and `qemu-timers-exit` (flash 23316 bytes, static RAM
18116 bytes: `.data=124`, `.bss=17992`). The product `nano-rx` image is flash
28220 bytes and static RAM 22556 bytes (`.data=116`, `.bss=22440`). Full
per-image numbers and SHA-256 hashes are recorded in `target/build-item3.log`
and refreshed in `BENCHMARKS.md`; QEMU execution remains **NOT RUN** because
`qemu-system-arm` is not installed.

### v1.0 item 4 measurements (host static image check, QEMU NOT RUN)

Nested mutex tracking adds a fixed held-mutex list, held count, and wait-edge
field per scheduler slot inside the existing runtime cell (no new heap or
external object storage; C mutex storage remains 2 words). After the item 4
change `tools/build.ps1` built and structurally verified all 16 images:
`nano-rx` is flash 28616 bytes and static RAM 22716 bytes (`.data=116`,
`.bss=22600`); `qemu-preempt-mutex` (now four 4 KiB task stacks) is flash 24148
bytes and static RAM 18384 bytes (`.data=140`, `.bss=18244`); `qemu-capi` is
flash 25788 bytes and static RAM 10980 bytes. Full numbers and hashes are in
`target/build-item4.log`; item 9 refreshes all tables. QEMU execution remains
**NOT RUN** because `qemu-system-arm` is not installed.


### v1.0 item 5 measurements (host static image check, QEMU NOT RUN)

MPU stack guards add 32 bytes of guard per task/idle stack inside the existing
stack allocations (no new `.bss` allocations) plus the MPU setup code and
`MemManage` diagnostics handling. After the item 5 change `tools/build.ps1`
built and structurally verified all 16 images: `nano-rx` is flash 29124 bytes
and static RAM 22780 bytes (`.data=116`, `.bss=22664`); `qemu-mpu-guard` is
flash 21376 bytes and static RAM 10100 bytes (`.data=108`, `.bss=9992`);
`qemu-capi` is flash 26296 bytes and static RAM 11084 bytes; and
`qemu-preempt-overflow` is flash 20920 bytes and static RAM 10100 bytes.
Full numbers and hashes are in `target/build-item5.log`; item 9 refreshes all
tables. QEMU execution remains **NOT RUN** because `qemu-system-arm` is not
installed.
### v1.0 item 6 measurements (host static image check, QEMU NOT RUN)

The critical-task watchdog adds a fixed 8-slot table inside the existing
preemptive runtime cell (no new heap or external allocations), tick-hook
polling, `FaultCode::WatchdogTimeout`/`ErrorCode::WatchdogTimeout`, and a
`[WATCHDOG]` reporter with `SYSRESETREQ` reset. After the item 6 change
`tools/build.ps1` built and structurally verified all 17 images: `nano-rx` is
flash 29736 bytes and static RAM 22944 bytes (`.data=116`, `.bss=22828`);
`qemu-watchdog` is flash 22328 bytes and static RAM 10296 bytes (`.data=112`
`.bss=10180`, `.uninit=4`); `qemu-mpu-guard` is flash 22064 bytes and static
RAM 10264 bytes (`.data=108`, `.bss=10156`); and `qemu-capi` is flash 26972
bytes and static RAM 11244 bytes (`.data=108`, `.bss=11136`). Full numbers and
hashes are in `target/build-item6.log`; item 9 refreshes all tables. QEMU
execution remains **NOT RUN** because `qemu-system-arm` is not installed.

### v1.0 item 7 measurements (host static image check, QEMU NOT RUN)

The robot motor demo adds the hardware-independent `kernel::motor` helpers and
the `robot_motor` image with one static 4 KiB task stack, a 300-tick watchdog,
and urgent Timer1 emergency-stop state; no heap or new region is added. After
the item 7 change `tools/build.ps1` built and structurally verified all 18
images: `robot_motor` is flash 22964 bytes (`0x59B4`) and static RAM 6172
bytes (`.data=108`, `.bss=6064`, `.uninit=0`); `nano-rx` is unchanged at flash
29736 bytes and static RAM 22944 bytes (`.data=116`, `.bss=22828`);
`qemu-watchdog` is unchanged at flash 22328 bytes and static RAM 10296 bytes
(`.data=112`, `.bss=10180`, `.uninit=4`); `qemu-mpu-guard` is unchanged at
flash 22064 bytes and static RAM 10264 bytes; and `qemu-capi` is unchanged at
flash 26972 bytes and static RAM 11244 bytes. Full numbers and hashes are in
`target/build-item7.log`; item 9 refreshes all tables. QEMU execution remains
**NOT RUN** because `qemu-system-arm` is not installed.

### v1.0 item 8 measurements (host static image check, QEMU NOT RUN)

The C ABI v4 additions and the shell event/timer/watchdog commands add caller-
owned event/timer storage, five-task C demo stacks, and static shell state but
no heap or new memory region. After the item 8 change `tools/build.ps1` built
and structurally verified all 18 images: `qemu-capi` is flash 33956 bytes
(`0x84A4`) and static RAM 13356 bytes (`.data=108`, `.bss=13248`,
`.uninit=0`); `nano-rx` is flash 36476 bytes (`0x8E7C`) and static RAM 22960
bytes (`.data=120`, `.bss=22840`, `.uninit=0`); `qemu-watchdog` is unchanged at
flash 22328 bytes and static RAM 10296 bytes (`.data=112`, `.bss=10180`,
`.uninit=4`); `qemu-mpu-guard` is unchanged at flash 22064 bytes and static RAM
10264 bytes (`.data=108`, `.bss=10156`); and `robot_motor` is unchanged at
flash 22964 bytes and static RAM 6172 bytes (`.data=108`, `.bss=6064`). Full
numbers and hashes are in `target/build-item8.log`; item 9 refreshes all
tables. QEMU execution remains **NOT RUN** because `qemu-system-arm` is not
installed.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. All eighteen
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

- One MPU region (region 0) guards the 32-byte region immediately below the
  running stack's canary. A write into that guard faults in `MemManage` with
  `DACCVIOL`/`MMARVALID` and `MMFAR` at the guard base before modifying memory.
  The guard does not isolate memory outside that 32-byte region; the `PendSV`
  canary and saved-PSP bounds check remains as after-the-fact detection for
  deliberate canary damage or an out-of-bounds saved PSP.
- Preemptive tasks have fixed 4 KiB stacks (8 guard words + 1016 usable words),
  except the `qemu-capi` minimum-stack task, which uses an 88-word stack (8
  guard words + 80 usable words); the built-in idle task has a fixed 1 KiB
  usable stack plus its 32-byte guard. `nano-rx` reports fill-pattern peak stack
  use for its five tasks at runtime, but actual stack depth for all images is
  unmeasured in this environment, and the static `.bss`/`.data` sizes do not
  bound stack usage.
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
