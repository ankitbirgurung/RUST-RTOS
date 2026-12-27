# NANO-RX Memory Map (Milestone 5)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine, built as eleven
images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
`qemu-shell`, and `qemu-capi`). It is an Arm Cortex-M4 board model, not an STM32
and not an x86 386.

| Region | Address range | Size | Use |
| --- | --- | --- | --- |
| ZBT SSRAM1 (code) | `0x0000_0000` - `0x003F_FFFF` | 4 MiB | Vector table, `.text`, `.rodata`, and `.data` load image. QEMU loads the ELF here. |
| ZBT SSRAM2&3 (RAM) | `0x2000_0000` - `0x203F_FFFF` | 4 MiB | `.data`, `.bss`, `.uninit`, main stack, and static preemptive task/idle stacks. |

The `qemu-shell` image adds no new memory region: its three 4 KiB task stacks,
the 1 KiB idle stack, the 64-entry UART RX queue, and the fixed 64-byte shell
line buffer all live in `.bss`.

The `qemu-capi` image also adds no new memory region: its two 4 KiB C task
stacks, the 79-word (316-byte) validation stack, the C-owned mutex/queue
objects, and the scenario flags all live in `.bss`; the C demo object's
`.rodata` (expected values) is in the code region. There is no heap and no C
runtime allocation.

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

Milestone 4 adds no heap:

- `Executor<'a, const N: usize>` contains a fixed-size `Scheduler<'a, N>` with
  a pure `Schedule<N>` (states, deadlines, notification flags, cursor) and a
  `[Option<&'a mut dyn Task>; N]` storage array. `N` is chosen at compile time.
  There is no `Box`, `Vec`, `String`, or allocator.
- The preemptive runtime is a fixed static cell containing a
  `PreemptScheduler<8>` (fixed-size scheduler state with saved SPs, per-task
  stack bounds and retained stack slices for read-only peak scanning, fixed
  base and effective priorities, mutex ownership state, and queue waiter
  bitmasks), the pending task action, idle bookkeeping (including the idle
  stack's canary and bounds), and the built-in idle task's 8-byte-aligned 1 KiB
  (`256` x `u32`) stack. Each preemptive task's stack is a separate
  8-byte-aligned static 4 KiB array supplied by the firmware, not a heap
  allocation. `spawn` requires at least 79 words (canary + 52-word initial
  frame + 26-word full PendSV save), fills the stack with
  `STACK_FILL_PATTERN = 0xA5A5_A5A5`, writes the canary at the low word, and
  records the task's fixed priority. `preempt::task_info` scans that fill
  pattern from the canary upward without writing memory. The latest tick
  (`TICK`) and the `STARTED` flag are separate atomics in
  `cortex_m_arch::preempt`.
- A `MutexState` (wrapped by `cortex_m_arch::preempt::Mutex`) is a small static
  value with an atomic owner word and a 32-bit waiter mask. No heap is used.
- A `kernel::queue::MessageQueue<CAP>` (wrapped by
  `cortex_m_arch::preempt::Queue<CAP>`) is a fixed-capacity ring buffer of
  `u32` messages: `CAP` message slots, head/tail/length atomics, and separate
  32-bit send and receive waiter masks. The `qemu-preempt-queue` image uses
  `Queue<2>`, `qemu-preempt-isr-sleep` uses `Queue<1>`, and `qemu-shell` uses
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
  are static `.bss` values, as are two 1024-word C task stacks, a 79-word
  validation stack, a 64-byte alignment-probe buffer, and the volatile scenario
  flags/received array. The Rust `qemu-capi` binary adds no heap; the C demo is
  compiled freestanding with `-fno-builtin` and has no libc startup or
  allocation.
- `kernel::diag::DIAGNOSTICS` is a 108-byte (`0x6c`) static block with nonzero
  initial values (`u32::MAX` current/last task sentinels and `u8::MAX`
  task-state slots). It is therefore placed in `.data`, with a load image in
  the code region that `cortex-m-rt` copies to `0x2000_0000` before `main`.
- In `qemu-m3`, the six scenario task values, the `Executor::<8>` value, and
  the platform/clock handles are local variables in `main`, so they live on the
  **main stack** (MSP), not in `.bss`. They are statically sized and never
  heap-allocated, but they are not included in the ELF `.bss` measurement.
- Static globals in `qemu-m3` account for 1392 bytes of `.bss`: the
  scenario-active flag, Timer0 self-test state, SysTick tick counter, fault
  hook pointers, the `IrqSignal<8>` mailbox, and the preemptive runtime cell
  (including its stack bounds, task snapshot table, priority array, and 1 KiB
  idle stack).
- In the preemptive images, `.bss` includes the static 4 KiB task stacks
  (8192 bytes total for two tasks; 16384 bytes for four tasks in
  `qemu-preempt-priority`; 12288 bytes for three tasks in
  `qemu-preempt-mutex` and `qemu-shell`; 8192 bytes for two tasks in
  `qemu-preempt-queue` and `qemu-preempt-isr-sleep`), the runtime's 1 KiB idle
  stack, platform statics, and small atomic scenario state (progress counters,
  wake/delta tables, error masks, canary address, queue state, and completion
  flags). `qemu-shell` additionally stores `uart_rx`'s `Queue<64>`, RX loss
  counters, and the shell's command/serialization state in `.bss`. `qemu-capi`
  stores two 4 KiB C task stacks (8192 bytes), a 79-word validation stack
  (316 bytes), a 64-byte probe buffer, C mutex/queue objects, and scenario
  flags in `.bss`. In `qemu-preempt-overflow`, `EXPECTED_TASK_ID` has a nonzero
  initial value (`u32::MAX`); in `qemu-preempt-priority`, `IDLE_BEFORE_HIGH_WAKE`
  is initialized to `u32::MAX`; `qemu-preempt-mutex` adds nonzero-initialized
  scenario/error flags. Each adds to `.data`: 112 bytes for overflow/priority
  and 124 bytes for mutex; `qemu-shell`, `qemu-capi`, queue, and ISR-sleep
  images keep the 108-byte default.
- Task objects are borrowed for the executor's lifetime. Completed task slots
  remain occupied, so the table never grows or reuses slots.
- Actual main-stack, idle-stack, and per-task stack high-water use has **not**
  been measured in this environment because QEMU is not installed. The
  fill-pattern peak is available at runtime through `preempt::task_info` and
  the `qemu-shell` `tasks` command, but no runtime transcript has been
  collected here. The "free RAM before stack" figure is the space available
  above static data, not a claim that all of it is safe to use.

## Section layout and measured usage

Measured from the release images built on `rustc 1.101.0` (see
[BENCHMARKS.md](BENCHMARKS.md) for exact commands, file sizes, and hashes).

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `qemu-shell` | `qemu-capi` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17848 (`0x45b8`) | 15796 (`0x3db4`) | 16008 (`0x3e88`) | 15656 (`0x3d28`) | 15188 (`0x3b54`) | 16240 (`0x3f70`) | 17196 (`0x432c`) | 17056 (`0x42a0`) | 16132 (`0x3f04`) | 17588 (`0x44b4`) | 19248 (`0x4b30`) | Reset/boot, kernel, architecture, MPS2 platform, firmware code; `qemu-capi` adds the C ABI and C demo object. |
| `.rodata` | 4368 (`0x1110`) | 3672 (`0xe58`) | 3808 (`0xee0`) | 3716 (`0xe84`) | 3492 (`0xda4`) | 3700 (`0xe74`) | 3664 (`0xe50`) | 3648 (`0xe40`) | 3624 (`0xe28`) | 4120 (`0x1018`) | 3456 (`0xd80`) | Strings, test names, and tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | 124 (`0x7c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS`; overflow, priority, and mutex images add nonzero-initialized atomics. |
| `.bss` | 1392 (`0x570`) | 9608 (`0x2588`) | 9600 (`0x2580`) | 9620 (`0x2594`) | 9580 (`0x256c`) | 17848 (`0x45b8`) | 13756 (`0x35bc`) | 9648 (`0x25b0`) | 9612 (`0x258c`) | 13968 (`0x3690`) | 10160 (`0x27b0`) | Platform/firmware statics and runtime idle stack; preemptive images also include static 4 KiB task stacks (two in yield/slice/sleep/overflow/queue/isr-sleep, four in priority, three in mutex and shell); `qemu-capi` has two 4 KiB C stacks, a 79-word validation stack, probe bytes, and C objects. |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |
| **Flat binary (inspection only)** | **22516 (`0x57f4`)** | **19768 (`0x4d38`)** | **20116 (`0x4e94`)** | **19672 (`0x4cd8`)** | **18984 (`0x4a28`)** | **20244 (`0x4f14`)** | **21176 (`0x52b8`)** | **21004 (`0x520c`)** | **20056 (`0x4e58`)** | **22008 (`0x55f8`)** | **23004 (`0x59dc`)** | QEMU loads the ELF, not these `.bin` files. |
| **ELF file** | 622920 bytes on disk | 572500 bytes on disk | 574892 bytes on disk | 576996 bytes on disk | 569144 bytes on disk | 584272 bytes on disk | 539524 bytes on disk | 615364 bytes on disk | 600376 bytes on disk | 645132 bytes on disk | 629736 bytes on disk | Includes debug sections. |

Section addresses:

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` | `.uninit` |
| --- | --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4678` | `0x2000_0000` / `0x0000_5788` | `0x2000_0070` | `0x2000_05e0` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3e74` | `0x2000_0000` / `0x0000_4ccc` | `0x2000_0070` | `0x2000_25f8` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f48` | `0x2000_0000` / `0x0000_4e28` | `0x2000_0070` | `0x2000_25f0` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3de8` | `0x2000_0000` / `0x0000_4c6c` | `0x2000_0070` | `0x2000_2604` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3c14` | `0x2000_0000` / `0x0000_49b8` | `0x2000_0070` | `0x2000_25dc` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4030` | `0x2000_0000` / `0x0000_4ea4` | `0x2000_0070` | `0x2000_4628` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00c0` | `0x0000_43ec` | `0x2000_0000` / `0x0000_523c` | `0x2000_0080` | `0x2000_363c` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4360` | `0x2000_0000` / `0x0000_51a0` | `0x2000_0070` | `0x2000_2620` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3fc4` | `0x2000_0000` / `0x0000_4dec` | `0x2000_0070` | `0x2000_25fc` |
| `qemu-shell` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4574` | `0x2000_0000` / `0x0000_558c` | `0x2000_0070` | `0x2000_3700` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4bf0` | `0x2000_0000` / `0x0000_5970` | `0x2000_0070` | `0x2000_2820` |

Notes on the table:

- `llvm-size -B` reports:
  - `qemu-m3`: `text = 22408`, `data = 108`, `bss = 1392`, `dec = 23908`.
  - `qemu-preempt-yield`: `text = 19660`, `data = 108`, `bss = 9608`,
    `dec = 29376`.
  - `qemu-preempt-slice`: `text = 20008`, `data = 108`, `bss = 9600`,
    `dec = 29716`.
  - `qemu-preempt-sleep`: `text = 19564`, `data = 108`, `bss = 9620`,
    `dec = 29292`.
  - `qemu-preempt-overflow`: `text = 18872`, `data = 112`, `bss = 9580`,
    `dec = 28564`.
  - `qemu-preempt-priority`: `text = 20132`, `data = 112`, `bss = 17848`,
    `dec = 38092`.
  - `qemu-preempt-mutex`: `text = 21052`, `data = 124`, `bss = 13756`,
    `dec = 34932`.
  - `qemu-preempt-queue`: `text = 20896`, `data = 108`, `bss = 9648`,
    `dec = 30652`.
  - `qemu-preempt-isr-sleep`: `text = 19948`, `data = 108`, `bss = 9612`,
    `dec = 29668`.
  - `qemu-shell`: `text = 21900`, `data = 108`, `bss = 13968`,
    `dec = 35976`.
  - `qemu-capi`: `text = 22896`, `data = 108`, `bss = 10160`,
    `dec = 33164`.
  `llvm-size`'s `text` column includes `.vector_table`, `.text`, and `.rodata`,
  but not the `.data` load image in the code region.
- The ELF `Total` from `llvm-size -A -x` includes `.debug_*`, `.comment`, and
  symbol tables. Those bytes are not part of the code-region image.
- `.data` is non-empty (108 bytes of `DIAGNOSTICS`; 112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority`; 124 bytes in
  `qemu-preempt-mutex`; `qemu-capi` keeps the 108-byte default). Its load
  address (LMA) is in the code region and
  `cortex-m-rt`'s `Reset` handler copies it to RAM at `0x2000_0000` before
  `main`. `tests/verify_image.ps1` includes `.data`'s LMA when checking the
  flat-binary length.
- The `.bin` files are inspection-only; QEMU is given the `.elf` files.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 22516 bytes (`0x57f4`) | 4194304 bytes | 4171788 bytes | 0.537% |
| `qemu-preempt-yield` | 19768 bytes (`0x4d38`) | 4194304 bytes | 4174536 bytes | 0.471% |
| `qemu-preempt-slice` | 20116 bytes (`0x4e94`) | 4194304 bytes | 4174188 bytes | 0.480% |
| `qemu-preempt-sleep` | 19672 bytes (`0x4cd8`) | 4194304 bytes | 4174632 bytes | 0.469% |
| `qemu-preempt-overflow` | 18984 bytes (`0x4a28`) | 4194304 bytes | 4175320 bytes | 0.453% |
| `qemu-preempt-priority` | 20244 bytes (`0x4f14`) | 4194304 bytes | 4174060 bytes | 0.483% |
| `qemu-preempt-mutex` | 21176 bytes (`0x52b8`) | 4194304 bytes | 4173128 bytes | 0.505% |
| `qemu-preempt-queue` | 21004 bytes (`0x520c`) | 4194304 bytes | 4173300 bytes | 0.501% |
| `qemu-preempt-isr-sleep` | 20056 bytes (`0x4e58`) | 4194304 bytes | 4174248 bytes | 0.478% |
| `qemu-shell` | 22008 bytes (`0x55f8`) | 4194304 bytes | 4172296 bytes | 0.525% |
| `qemu-capi` | 23004 bytes (`0x59dc`) | 4194304 bytes | 4171300 bytes | 0.548% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 1392 | 0 | 1500 bytes | 4192804 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-yield` | 108 | 9608 | 0 | 9716 bytes | 4184588 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-slice` | 108 | 9600 | 0 | 9708 bytes | 4184596 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-sleep` | 108 | 9620 | 0 | 9728 bytes | 4184576 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-overflow` | 112 | 9580 | 0 | 9692 bytes | 4184612 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-priority` | 112 | 17848 | 0 | 17960 bytes | 4176344 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-mutex` | 124 | 13756 | 0 | 13880 bytes | 4180424 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-queue` | 108 | 9648 | 0 | 9756 bytes | 4184548 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-isr-sleep` | 108 | 9612 | 0 | 9720 bytes | 4184584 bytes (of 4194304) | `0x2040_0000` |
| `qemu-shell` | 108 | 13968 | 0 | 14076 bytes | 4180228 bytes (of 4194304) | `0x2040_0000` |
| `qemu-capi` | 108 | 10160 | 0 | 10268 bytes | 4184036 bytes (of 4194304) | `0x2040_0000` |

- Static RAM usage is measured exactly from the ELF sections. Actual stack
  high-water use has **not** been measured in this environment because QEMU is
  not installed. `qemu-shell` can report the fill-pattern peak per task at
  runtime through `tasks`; no such run has been collected here.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.
- `qemu-m3` has no per-task stacks; all cooperative tasks share MSP. All images
  include the preemptive runtime's 1 KiB idle stack in `.bss`. The yield,
  slice, sleep, overflow, queue, and isr-sleep images also place two static
  4 KiB task stacks (8192 bytes) in `.bss`; `qemu-preempt-priority` places four
  (16384 bytes); `qemu-preempt-mutex` and `qemu-shell` place three (12288
  bytes). `qemu-capi` places two static 4 KiB C task stacks (8192 bytes), a
  79-word (316-byte) validation stack, a 64-byte probe buffer, and C ABI
  objects/flags in `.bss` (static RAM 10268 bytes).
- The "free before stack" figure is not a claim that all remaining RAM is safe
  for stack use; it is simply the space above static data.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. All eleven
images override `SVCall`, `PendSV`, `SysTick` (core exceptions 11, 14, 15) and
`TIMER0` (external IRQ 8). `qemu-shell` also provides a strong `UART0RX`
handler (external IRQ 0, vector index 16); the other images keep the weak
default handler at that slot and never enable the RX interrupt.

| Field | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `qemu-shell` | `qemu-capi` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Initial MSP | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` |
| Reset vector | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` |
| HardFault vector | `0x0000_4659` | `0x0000_3e53` | `0x0000_3f27` | `0x0000_3dc7` | `0x0000_3bf3` | `0x0000_4011` | `0x0000_43cb` | `0x0000_433f` | `0x0000_3fa3` | `0x0000_4555` | `0x0000_4bcf` |
| SVCall vector | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` |
| PendSV vector | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` |
| SysTick vector | `0x0000_01e1` | `0x0000_0409` | `0x0000_0409` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` |
| UART0RX vector (IRQ 0) | `0x0000_21d5` (weak default) | `0x0000_1b25` (weak default) | `0x0000_1bf9` (weak default) | `0x0000_1a99` (weak default) | `0x0000_18ad` (weak default) | `0x0000_1c4d` (weak default) | `0x0000_1fe5` (weak default) | `0x0000_1f3d` (weak default) | `0x0000_1c71` (weak default) | `0x0000_0255` (strong handler) | `0x0000_18ad` (weak default) |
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
- Preemptive tasks have fixed 4 KiB stacks and the built-in idle task has a
  fixed 1 KiB stack. `qemu-shell` reports fill-pattern peak stack use for its
  three tasks at runtime, but actual stack depth for all images is unmeasured
  in this environment, and the static `.bss`/`.data` sizes do not bound stack
  usage.
- The `qemu-shell` RX path is a fixed 64-entry queue and 64-byte line buffer;
  bytes arriving faster than the shell drains them are counted as dropped, and
  there is no flow control or dynamic buffering.
- Completed executor slots are retained; task capacity cannot be reclaimed at
  runtime.
- MPS2 memory sizes are model properties, not physical hardware limits.
