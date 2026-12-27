# NANO-RX Memory Map (v0.1.0)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine, built as eleven
images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
`nano-rx`, and `qemu-capi`). It is an Arm Cortex-M4 board model, not an STM32
and not an x86 386.

| Region | Address range | Size | Use |
| --- | --- | --- | --- |
| ZBT SSRAM1 (code) | `0x0000_0000` - `0x003F_FFFF` | 4 MiB | Vector table, `.text`, `.rodata`, and `.data` load image. QEMU loads the ELF here. |
| ZBT SSRAM2&3 (RAM) | `0x2000_0000` - `0x203F_FFFF` | 4 MiB | `.data`, `.bss`, `.uninit`, main stack, and static preemptive task/idle stacks. |

The `nano-rx` image adds no new memory region: its five 4 KiB task stacks,
the 1 KiB idle stack, the 64-entry UART RX queue, the 8-entry demo queue, and
the fixed 64-byte shell line buffer all live in `.bss`; the 8-byte demo mutex
lives in `.data`.

The `qemu-capi` image also adds no new memory region: its two 4 KiB C task
stacks, the 80-word (320-byte) minimum-stack task, the 80-word validation
stack, the C-owned mutex/queue objects, and the scenario flags all live in
`.bss`; the C demo object's `.rodata` (expected values) is in the code region.
There is no heap and no C runtime allocation.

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
using static per-task stacks; the built-in idle task has its own 1 KiB static
PSP stack. Interrupts and `PendSV` continue to use MSP. There is no guard page
or MPU. Each preemptive task stack and the idle stack has a low-end canary word
and recorded bounds; every `PendSV` switch checks the outgoing canary and saved
PSP, which detects overflow **after the fact** and halts the system rather than
preventing the overflow.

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
  (including the idle stack's canary and bounds and the idle CPU tick counter),
  and the built-in idle task's 8-byte-aligned 1 KiB
  (`256` x `u32`) stack. Each preemptive task's stack is a separate
  8-byte-aligned static 4 KiB array supplied by the firmware, not a heap
  allocation. `spawn` requires at least 80 words (canary + 52-word initial
  frame + 26-word full PendSV save + 1 alignment-slack word) and an
  8-byte-aligned stack base; the initial frame's top is rounded down to 8
  bytes, so odd-word stacks such as 81 or 1023 words leave one word unused at
  the top. It fills the stack with `STACK_FILL_PATTERN = 0xA5A5_A5A5`, writes
  the canary at the low word, and records the task's fixed priority.
  `preempt::task_info` scans that fill
  pattern from the canary upward without writing memory. The latest tick
  (`TICK`), the `STARTED` flag, and the CPU-accounting baseline are in
  `cortex_m_arch::preempt`; the platform `timer::init` resets the tick and
  baseline through `preempt::reset_tick()` on every timer restart.
- A `MutexState` (wrapped by `cortex_m_arch::preempt::Mutex`) is a small static
  value with an atomic owner word and a 32-bit waiter mask. No heap is used.
- A `kernel::queue::MessageQueue<CAP>` (wrapped by
  `cortex_m_arch::preempt::Queue<CAP>`) is a fixed-capacity ring buffer of
  `u32` messages: `CAP` message slots, head/tail/length atomics, and separate
  32-bit send and receive waiter masks. The `qemu-preempt-queue` image uses
  `Queue<2>`, `qemu-preempt-isr-sleep` uses `Queue<1>`, and `nano-rx` uses
  `Queue<64>` (256 bytes of message slots plus bookkeeping) as static values;
  no heap is used.
- The shell line editor (`kernel::shell::LineEditor`) is a fixed 64-byte buffer
  and length/state fields held on the shell task's stack; `parse_command`
  returns a borrowed command slice. No `String`, `Vec`, or allocator is used.
  Once 64 bytes are stored, further printable bytes increment an overflow
  counter instead of being stored or echoed; backspace discards overflow bytes
  before removing stored characters.
- The C ABI uses caller-owned storage: `nano_rx_mutex_t` is 8 bytes
  (`2` x `u32`, 4-byte aligned) and matches `preempt::Mutex`; `nano_rx_queue_t`
  is 52 bytes (`13` x `u32`, 4-byte aligned, capacity 8) and matches
  `preempt::Queue<8>`. In `qemu-capi`, two mutexes (`g_mutex`, `g_mutex2`), one
  queue (`g_queue`), and two dummy objects for interrupt-context init checks
  are static `.bss` values, as are two 1024-word C task stacks, two 80-word
  stacks (the minimum-stack task and the validation stack), a 64-byte
  alignment-probe buffer, and the volatile scenario flags/received array. The
  Rust `qemu-capi` binary adds no heap; the C demo is
  compiled freestanding with `-fno-builtin` and has no libc startup or
  allocation.
- `kernel::diag::DIAGNOSTICS` is a 108-byte (`0x6c`) static block with nonzero
  initial values (`u32::MAX` current/last task sentinels and `u8::MAX`
  task-state slots). It is therefore placed in `.data`, with a load image in
  the code region that `cortex-m-rt` copies to `0x2000_0000` before `main`.
  `nano-rx` also places its 8-byte `DEMO_LOCK` mutex in `.data`, making that
  image's `.data` 116 bytes (`0x74`).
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
  `qemu-preempt-priority`; 12288 bytes for three tasks in
  `qemu-preempt-mutex`; 20480 bytes for five tasks in `nano-rx`; 8192 bytes
  for two tasks in `qemu-preempt-queue` and `qemu-preempt-isr-sleep`), the
  runtime's 1 KiB idle stack, platform statics, and small atomic scenario state
  (progress counters, wake/delta tables, error masks, canary address, queue
  state, and completion flags). `nano-rx` additionally stores `uart_rx`'s
  `Queue<64>`, the 8-entry demo queue, RX loss counters, and the shell/demo
  state in `.bss`. `qemu-capi`
  stores two 4 KiB C task stacks (8192 bytes), two 80-word stacks (640 bytes
  total: the minimum-stack task and the validation stack), a 64-byte probe
  buffer, C mutex/queue objects, and scenario flags in `.bss`. In
  `qemu-preempt-overflow`, `EXPECTED_TASK_ID` has a nonzero
  initial value (`u32::MAX`); in `qemu-preempt-priority`, `IDLE_BEFORE_HIGH_WAKE`
  is initialized to `u32::MAX`; `qemu-preempt-mutex` adds nonzero-initialized
  scenario/error flags. Each adds to `.data`: 112 bytes for overflow/priority
  and 124 bytes for mutex; `nano-rx` is 116 bytes (108-byte `DIAGNOSTICS` plus
  the 8-byte `DEMO_LOCK`); `qemu-capi`, queue, and ISR-sleep images keep the
  108-byte default.
- Task objects are borrowed for the executor's lifetime. Completed task slots
  remain occupied, so the table never grows or reuses slots.
- Actual main-stack, idle-stack, and per-task stack high-water use has **not**
  been measured in this environment because QEMU is not installed. The
  fill-pattern peak is available at runtime through `preempt::task_info` and
  the `nano-rx` `tasks` command, but no runtime transcript has been
  collected here. The "free RAM before stack" figure is the space available
  above static data, not a claim that all of it is safe to use.

## Section layout and measured usage

Measured from the release images built on `rustc 1.101.0` (see
[BENCHMARKS.md](BENCHMARKS.md) for exact commands, file sizes, and hashes).

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `nano-rx` | `qemu-capi` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17984 (`0x4640`) | 16124 (`0x3efc`) | 16336 (`0x3fd0`) | 15984 (`0x3e70`) | 15524 (`0x3ca4`) | 16568 (`0x40b8`) | 17524 (`0x4474`) | 17384 (`0x43e8`) | 16460 (`0x404c`) | 22076 (`0x563c`) | 19724 (`0x4d0c`) | Reset/boot, kernel, architecture, MPS2 platform, firmware code; `nano-rx` adds the product shell, CPU reporting, demo, reboot, and shutdown; `qemu-capi` adds the C ABI and C demo object. |
| `.rodata` | 4368 (`0x1110`) | 3860 (`0xf14`) | 4000 (`0xfa0`) | 3908 (`0xf44`) | 3684 (`0xe64`) | 3888 (`0xf30`) | 3852 (`0xf0c`) | 3836 (`0xefc`) | 3812 (`0xee4`) | 4712 (`0x1268`) | 3644 (`0xe3c`) | Strings, test names, and tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | 124 (`0x7c`) | 108 (`0x6c`) | 108 (`0x6c`) | 116 (`0x74`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS`; overflow, priority, and mutex images add nonzero-initialized atomics; `nano-rx` adds the 8-byte `DEMO_LOCK`. |
| `.bss` | 1432 (`0x598`) | 9648 (`0x25b0`) | 9640 (`0x25a8`) | 9660 (`0x25bc`) | 9620 (`0x2594`) | 17888 (`0x45e0`) | 13796 (`0x35e4`) | 9688 (`0x25d8`) | 9652 (`0x25b4`) | 22264 (`0x56f8`) | 10528 (`0x2920`) | Platform/firmware statics and runtime idle stack; preemptive images also include static 4 KiB task stacks (two in yield/slice/sleep/overflow/queue/isr-sleep, four in priority, three in mutex, five in `nano-rx`); `qemu-capi` has two 4 KiB C stacks, two 80-word stacks (minimum-stack task and validation), probe bytes, and C objects. |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |
| **Flat binary (inspection only)** | **22652 (`0x587c`)** | **20284 (`0x4f3c`)** | **20636 (`0x509c`)** | **20192 (`0x4ee0`)** | **19512 (`0x4c38`)** | **20760 (`0x5118`)** | **21692 (`0x54bc`)** | **21520 (`0x5410`)** | **20572 (`0x505c`)** | **27096 (`0x69d8`)** | **23668 (`0x5c74`)** | QEMU loads the ELF, not these `.bin` files. |
| **ELF file** | 628160 bytes on disk | 580384 bytes on disk | 582764 bytes on disk | 584900 bytes on disk | 576852 bytes on disk | 592144 bytes on disk | 547440 bytes on disk | 623312 bytes on disk | 608272 bytes on disk | 717668 bytes on disk | 638140 bytes on disk | Includes debug sections. |

Section addresses:

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` | `.uninit` |
| --- | --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4700` | `0x2000_0000` / `0x0000_5810` | `0x2000_0070` | `0x2000_0608` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3fbc` | `0x2000_0000` / `0x0000_4ed0` | `0x2000_0070` | `0x2000_2620` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4090` | `0x2000_0000` / `0x0000_5030` | `0x2000_0070` | `0x2000_2618` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f30` | `0x2000_0000` / `0x0000_4e74` | `0x2000_0070` | `0x2000_262c` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3d64` | `0x2000_0000` / `0x0000_4bc8` | `0x2000_0070` | `0x2000_2604` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4178` | `0x2000_0000` / `0x0000_50a8` | `0x2000_0070` | `0x2000_4650` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4534` | `0x2000_0000` / `0x0000_5440` | `0x2000_0080` | `0x2000_3664` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00c0` | `0x0000_44a8` | `0x2000_0000` / `0x0000_53a4` | `0x2000_0070` | `0x2000_2648` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_410c` | `0x2000_0000` / `0x0000_4ff0` | `0x2000_0070` | `0x2000_2624` |
| `nano-rx` | `0x0000_0000` | `0x0000_00c0` | `0x0000_56fc` | `0x2000_0000` / `0x0000_6964` | `0x2000_0078` | `0x2000_5770` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4dcc` | `0x2000_0000` / `0x0000_5c08` | `0x2000_0070` | `0x2000_2990` |

Notes on the table:

- `llvm-size -B` reports:
  - `qemu-m3`: `text = 22544`, `data = 108`, `bss = 1432`, `dec = 24084`.
  - `qemu-preempt-yield`: `text = 20176`, `data = 108`, `bss = 9648`,
    `dec = 29932`.
  - `qemu-preempt-slice`: `text = 20528`, `data = 108`, `bss = 9640`,
    `dec = 30276`.
  - `qemu-preempt-sleep`: `text = 20084`, `data = 108`, `bss = 9660`,
    `dec = 29852`.
  - `qemu-preempt-overflow`: `text = 19400`, `data = 112`, `bss = 9620`,
    `dec = 29132`.
  - `qemu-preempt-priority`: `text = 20648`, `data = 112`, `bss = 17888`,
    `dec = 38648`.
  - `qemu-preempt-mutex`: `text = 21568`, `data = 124`, `bss = 13796`,
    `dec = 35488`.
  - `qemu-preempt-queue`: `text = 21412`, `data = 108`, `bss = 9688`,
    `dec = 31208`.
  - `qemu-preempt-isr-sleep`: `text = 20464`, `data = 108`, `bss = 9652`,
    `dec = 30224`.
  - `nano-rx`: `text = 26980`, `data = 116`, `bss = 22264`,
    `dec = 49360`.
  - `qemu-capi`: `text = 23560`, `data = 108`, `bss = 10528`,
    `dec = 34196`.
  `llvm-size`'s `text` column includes `.vector_table`, `.text`, and `.rodata`,
  but not the `.data` load image in the code region.
- The ELF `Total` from `llvm-size -A -x` includes `.debug_*`, `.comment`, and
  symbol tables. Those bytes are not part of the code-region image.
- `.data` is non-empty (108 bytes of `DIAGNOSTICS`; 112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority`; 124 bytes in
  `qemu-preempt-mutex`; 116 bytes in `nano-rx` for `DIAGNOSTICS` plus the
  8-byte `DEMO_LOCK`; `qemu-capi` keeps the 108-byte default). Its load
  address (LMA) is in the code region and
  `cortex-m-rt`'s `Reset` handler copies it to RAM at `0x2000_0000` before
  `main`. `tests/verify_image.ps1` includes `.data`'s LMA when checking the
  flat-binary length.
- The `.bin` files are inspection-only; QEMU is given the `.elf` files.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 22652 bytes (`0x587c`) | 4194304 bytes | 4171652 bytes | 0.540% |
| `qemu-preempt-yield` | 20284 bytes (`0x4f3c`) | 4194304 bytes | 4174020 bytes | 0.484% |
| `qemu-preempt-slice` | 20636 bytes (`0x509c`) | 4194304 bytes | 4173668 bytes | 0.492% |
| `qemu-preempt-sleep` | 20192 bytes (`0x4ee0`) | 4194304 bytes | 4174112 bytes | 0.481% |
| `qemu-preempt-overflow` | 19512 bytes (`0x4c38`) | 4194304 bytes | 4174792 bytes | 0.465% |
| `qemu-preempt-priority` | 20760 bytes (`0x5118`) | 4194304 bytes | 4173544 bytes | 0.495% |
| `qemu-preempt-mutex` | 21692 bytes (`0x54bc`) | 4194304 bytes | 4172612 bytes | 0.517% |
| `qemu-preempt-queue` | 21520 bytes (`0x5410`) | 4194304 bytes | 4172784 bytes | 0.513% |
| `qemu-preempt-isr-sleep` | 20572 bytes (`0x505c`) | 4194304 bytes | 4173732 bytes | 0.490% |
| `nano-rx` | 27096 bytes (`0x69d8`) | 4194304 bytes | 4167208 bytes | 0.646% |
| `qemu-capi` | 23668 bytes (`0x5c74`) | 4194304 bytes | 4170636 bytes | 0.564% |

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
| `qemu-capi` | 108 | 10528 | 0 | 10636 bytes | 4183668 bytes (of 4194304) | `0x2040_0000` |

- Static RAM usage is measured exactly from the ELF sections. Actual stack
  high-water use has **not** been measured in this environment because QEMU is
  not installed. `nano-rx` can report the fill-pattern peak per task at
  runtime through `tasks`; no such run has been collected here.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.
- `qemu-m3` has no per-task stacks; all cooperative tasks share MSP. All images
  include the preemptive runtime's 1 KiB idle stack in `.bss`. The yield,
  slice, sleep, overflow, queue, and isr-sleep images also place two static
  4 KiB task stacks (8192 bytes) in `.bss`; `qemu-preempt-priority` places four
  (16384 bytes); `qemu-preempt-mutex` places three (12288 bytes); `nano-rx`
  places five (20480 bytes). `qemu-capi` places two static 4 KiB C task stacks
  (8192 bytes), two 80-word stacks (640 bytes total: the minimum-stack task and
  the validation stack), a 64-byte probe buffer, and C ABI objects/flags in
  `.bss` (static RAM 10636 bytes).
- The "free before stack" figure is not a claim that all remaining RAM is safe
  for stack use; it is simply the space above static data.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. All eleven
images override `SVCall`, `PendSV`, `SysTick` (core exceptions 11, 14, 15) and
`TIMER0` (external IRQ 8). `nano-rx` also provides a strong `UART0RX`
handler (external IRQ 0, vector index 16); the other images keep the weak
default handler at that slot and never enable the RX interrupt.

| Field | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `nano-rx` | `qemu-capi` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Initial MSP | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` |
| Reset vector | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` |
| HardFault vector | `0x0000_46db` | `0x0000_3f9d` | `0x0000_4071` | `0x0000_3f11` | `0x0000_3d45` | `0x0000_4157` | `0x0000_4515` | `0x0000_4489` | `0x0000_40ed` | `0x0000_56e1` | `0x0000_4dab` |
| SVCall vector | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` |
| PendSV vector | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` |
| SysTick vector | `0x0000_01e1` | `0x0000_0409` | `0x0000_0409` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` |
| UART0RX vector (IRQ 0) | `0x0000_224d` (weak default) | `0x0000_1c41` (weak default) | `0x0000_1d15` (weak default) | `0x0000_1bb5` (weak default) | `0x0000_19d1` (weak default) | `0x0000_1d65` (weak default) | `0x0000_2101` (weak default) | `0x0000_2059` (weak default) | `0x0000_1d8d` (weak default) | `0x0000_0255` (strong handler) | `0x0000_19bd` (weak default) |
| Reserved system entries (7-10, 13) | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` |

All non-reserved entries point into the code region with the Thumb bit (bit 0)
set. `tests/verify_image.ps1` checks the initial SP, Reset and HardFault
vectors, every non-zero vector's Thumb bit and code-region range, and the
section bounds. This is a host-side structural check; it does not execute the
image.

## Memory limitations

- No MPU regions or stack guard. Overflow is detected after the fact by a
  low-end canary and saved-PSP bounds check on every `PendSV` switch (including
  the idle stack); it is reported and halted, not prevented.
- Preemptive tasks have fixed 4 KiB stacks (except the `qemu-capi`
  minimum-stack task, which uses an 80-word stack) and the built-in idle task
  has a fixed 1 KiB stack. `nano-rx` reports fill-pattern peak stack use for its
  five tasks at runtime, but actual stack depth for all images is unmeasured
  in this environment, and the static `.bss`/`.data` sizes do not bound stack
  usage.
- The `nano-rx` RX path is a fixed 64-entry queue and 64-byte line buffer;
  bytes arriving faster than the shell drains them are counted as dropped, and
  there is no flow control or dynamic buffering.
- Completed executor slots are retained; task capacity cannot be reclaimed at
  runtime.
- MPS2 memory sizes are model properties, not physical hardware limits.
