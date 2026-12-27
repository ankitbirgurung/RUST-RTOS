# NANO-RX Memory Map (Milestone 4)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine, built as nine
images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`). It is
an Arm Cortex-M4 board model, not an STM32 and not an x86 386.

| Region | Address range | Size | Use |
| --- | --- | --- | --- |
| ZBT SSRAM1 (code) | `0x0000_0000` - `0x003F_FFFF` | 4 MiB | Vector table, `.text`, `.rodata`, and `.data` load image. QEMU loads the ELF here. |
| ZBT SSRAM2&3 (RAM) | `0x2000_0000` - `0x203F_FFFF` | 4 MiB | `.data`, `.bss`, `.uninit`, main stack, and static preemptive task/idle stacks. |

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
  stack bounds, fixed base and effective priorities, mutex ownership state, and
  queue waiter bitmasks), the pending task action, idle bookkeeping (including
  the idle stack's canary and bounds), and the built-in idle task's
  8-byte-aligned 1 KiB (`256` x `u32`) stack. Each preemptive task's stack is a
  separate 8-byte-aligned static 4 KiB array supplied by the firmware, not a
  heap allocation. `spawn` requires at least 79 words (canary + 52-word initial
  frame + 26-word full PendSV save), writes the canary at the low word, and
  records the task's fixed priority. The latest tick (`TICK`) and the
  `STARTED` flag are separate atomics in `cortex_m_arch::preempt`.
- A `MutexState` (wrapped by `cortex_m_arch::preempt::Mutex`) is a small static
  value with an atomic owner word and a 32-bit waiter mask. No heap is used.
- A `kernel::queue::MessageQueue<CAP>` (wrapped by
  `cortex_m_arch::preempt::Queue<CAP>`) is a fixed-capacity ring buffer of
  `u32` messages: `CAP` message slots, head/tail/length atomics, and separate
  32-bit send and receive waiter masks. The `qemu-preempt-queue` image uses
  `Queue<2>` and `qemu-preempt-isr-sleep` uses `Queue<1>` as static values; no
  heap is used.
- `kernel::diag::DIAGNOSTICS` is a 108-byte (`0x6c`) static block with nonzero
  initial values (`u32::MAX` current/last task sentinels and `u8::MAX`
  task-state slots). It is therefore placed in `.data`, with a load image in
  the code region that `cortex-m-rt` copies to `0x2000_0000` before `main`.
- In `qemu-m3`, the six scenario task values, the `Executor::<8>` value, and
  the platform/clock handles are local variables in `main`, so they live on the
  **main stack** (MSP), not in `.bss`. They are statically sized and never
  heap-allocated, but they are not included in the ELF `.bss` measurement.
- Static globals in `qemu-m3` account for 1328 bytes of `.bss`: the
  scenario-active flag, Timer0 self-test state, SysTick tick counter, fault
  hook pointers, the `IrqSignal<8>` mailbox, and the preemptive runtime cell
  (including its stack bounds, priority array, and 1 KiB idle stack).
- In the preemptive images, `.bss` includes the static 4 KiB task stacks
  (8192 bytes total for two tasks; 16384 bytes for four tasks in
  `qemu-preempt-priority`; 12288 bytes for three tasks in
  `qemu-preempt-mutex`; 8192 bytes for two tasks in `qemu-preempt-queue` and
  `qemu-preempt-isr-sleep`), the runtime's 1 KiB idle stack, platform statics,
  and small atomic scenario state (progress counters, wake/delta tables, error
  masks, canary address, queue state, and completion flags). In
  `qemu-preempt-overflow`, `EXPECTED_TASK_ID` has a nonzero initial value
  (`u32::MAX`); in `qemu-preempt-priority`, `IDLE_BEFORE_HIGH_WAKE` is
  initialized to `u32::MAX`; `qemu-preempt-mutex` adds nonzero-initialized
  scenario/error flags. Each adds to `.data`: 112 bytes for overflow/priority
  and 124 bytes for mutex; the queue and ISR-sleep images keep the 108-byte
  default.
- Task objects are borrowed for the executor's lifetime. Completed task slots
  remain occupied, so the table never grows or reuses slots.
- Actual main-stack, idle-stack, and per-task stack high-water use has **not**
  been measured. It requires running on an emulator. The "free RAM before stack"
  figure is the space available above static data, not a claim that all of it
  is safe to use.

## Section layout and measured usage

Measured from the release images built on `rustc 1.101.0` (see
[BENCHMARKS.md](BENCHMARKS.md) for exact commands, file sizes, and hashes).

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17848 (`0x45b8`) | 15640 (`0x3d18`) | 15852 (`0x3dec`) | 15500 (`0x3c8c`) | 15032 (`0x3ab8`) | 16088 (`0x3ed8`) | 17040 (`0x4290`) | 16900 (`0x4204`) | 15976 (`0x3e68`) | Reset/boot, kernel, architecture, MPS2 platform, firmware code. |
| `.rodata` | 4368 (`0x1110`) | 3724 (`0xe8c`) | 3864 (`0xf18`) | 3772 (`0xebc`) | 3548 (`0xddc`) | 3752 (`0xea8`) | 3716 (`0xe84`) | 3700 (`0xe74`) | 3676 (`0xe5c`) | Strings and tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | 124 (`0x7c`) | 108 (`0x6c`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS`; overflow, priority, and mutex images add nonzero-initialized atomics. |
| `.bss` | 1328 (`0x530`) | 9544 (`0x2548`) | 9536 (`0x2540`) | 9556 (`0x2554`) | 9516 (`0x252c`) | 17784 (`0x4578`) | 13692 (`0x357c`) | 9584 (`0x2570`) | 9548 (`0x254c`) | Platform/firmware statics and runtime idle stack; preemptive images also include static 4 KiB task stacks (two in yield/slice/sleep/overflow/queue/isr-sleep, four in priority, three in mutex). |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |
| **Flat binary (inspection only)** | **22516 (`0x57f4`)** | **19664 (`0x4cd0`)** | **20016 (`0x4e30`)** | **19572 (`0x4c74`)** | **18884 (`0x49c4`)** | **20144 (`0x4eb0`)** | **21072 (`0x5250`)** | **20900 (`0x51a4`)** | **19952 (`0x4df0`)** | QEMU loads the ELF, not these `.bin` files. |
| **ELF file** | 621628 bytes on disk | 568804 bytes on disk | 571196 bytes on disk | 573316 bytes on disk | 565440 bytes on disk | 580564 bytes on disk | 535788 bytes on disk | 610728 bytes on disk | 596252 bytes on disk | Includes debug sections. |

Section addresses:

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` | `.uninit` |
| --- | --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4678` | `0x2000_0000` / `0x0000_5788` | `0x2000_0070` | `0x2000_05a0` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3dd8` | `0x2000_0000` / `0x0000_4c64` | `0x2000_0070` | `0x2000_25b8` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3eac` | `0x2000_0000` / `0x0000_4dc4` | `0x2000_0070` | `0x2000_25b0` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3d4c` | `0x2000_0000` / `0x0000_4c08` | `0x2000_0070` | `0x2000_25c4` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3b78` | `0x2000_0000` / `0x0000_4954` | `0x2000_0070` | `0x2000_259c` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f98` | `0x2000_0000` / `0x0000_4e40` | `0x2000_0070` | `0x2000_45e8` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4350` | `0x2000_0000` / `0x0000_51d4` | `0x2000_0080` | `0x2000_35fc` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00c0` | `0x0000_42c4` | `0x2000_0000` / `0x0000_5138` | `0x2000_0070` | `0x2000_25e0` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f28` | `0x2000_0000` / `0x0000_4d84` | `0x2000_0070` | `0x2000_25bc` |

Notes on the table:

- `llvm-size -B` reports:
  - `qemu-m3`: `text = 22408`, `data = 108`, `bss = 1328`, `dec = 23844`.
  - `qemu-preempt-yield`: `text = 19556`, `data = 108`, `bss = 9544`,
    `dec = 29208`.
  - `qemu-preempt-slice`: `text = 19908`, `data = 108`, `bss = 9536`,
    `dec = 29552`.
  - `qemu-preempt-sleep`: `text = 19464`, `data = 108`, `bss = 9556`,
    `dec = 29128`.
  - `qemu-preempt-overflow`: `text = 18772`, `data = 112`, `bss = 9516`,
    `dec = 28400`.
  - `qemu-preempt-priority`: `text = 20032`, `data = 112`, `bss = 17784`,
    `dec = 37928`.
  - `qemu-preempt-mutex`: `text = 20948`, `data = 124`, `bss = 13692`,
    `dec = 34764`.
  - `qemu-preempt-queue`: `text = 20792`, `data = 108`, `bss = 9584`,
    `dec = 30484`.
  - `qemu-preempt-isr-sleep`: `text = 19844`, `data = 108`, `bss = 9548`,
    `dec = 29500`.
  `llvm-size`'s `text` column includes `.vector_table`, `.text`, and `.rodata`,
  but not the `.data` load image in the code region.
- The ELF `Total` from `llvm-size -A -x` includes `.debug_*`, `.comment`, and
  symbol tables. Those bytes are not part of the code-region image.
- `.data` is non-empty (108 bytes of `DIAGNOSTICS`; 112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority`; 124 bytes in
  `qemu-preempt-mutex`). Its load address (LMA) is in the code region and
  `cortex-m-rt`'s `Reset` handler copies it to RAM at `0x2000_0000` before
  `main`. `tests/verify_image.ps1` includes `.data`'s LMA when checking the
  flat-binary length.
- The `.bin` files are inspection-only; QEMU is given the `.elf` files.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 22516 bytes (`0x57f4`) | 4194304 bytes | 4171788 bytes | 0.537% |
| `qemu-preempt-yield` | 19664 bytes (`0x4cd0`) | 4194304 bytes | 4174640 bytes | 0.469% |
| `qemu-preempt-slice` | 20016 bytes (`0x4e30`) | 4194304 bytes | 4174288 bytes | 0.477% |
| `qemu-preempt-sleep` | 19572 bytes (`0x4c74`) | 4194304 bytes | 4174732 bytes | 0.467% |
| `qemu-preempt-overflow` | 18884 bytes (`0x49c4`) | 4194304 bytes | 4175420 bytes | 0.450% |
| `qemu-preempt-priority` | 20144 bytes (`0x4eb0`) | 4194304 bytes | 4174160 bytes | 0.480% |
| `qemu-preempt-mutex` | 21072 bytes (`0x5250`) | 4194304 bytes | 4173232 bytes | 0.502% |
| `qemu-preempt-queue` | 20900 bytes (`0x51a4`) | 4194304 bytes | 4173404 bytes | 0.498% |
| `qemu-preempt-isr-sleep` | 19952 bytes (`0x4df0`) | 4194304 bytes | 4174352 bytes | 0.476% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 1328 | 0 | 1436 bytes | 4192868 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-yield` | 108 | 9544 | 0 | 9652 bytes | 4184652 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-slice` | 108 | 9536 | 0 | 9644 bytes | 4184660 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-sleep` | 108 | 9556 | 0 | 9664 bytes | 4184640 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-overflow` | 112 | 9516 | 0 | 9628 bytes | 4184676 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-priority` | 112 | 17784 | 0 | 17896 bytes | 4176408 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-mutex` | 124 | 13692 | 0 | 13816 bytes | 4180488 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-queue` | 108 | 9584 | 0 | 9692 bytes | 4184612 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-isr-sleep` | 108 | 9548 | 0 | 9656 bytes | 4184648 bytes (of 4194304) | `0x2040_0000` |

- Static RAM usage is measured exactly from the ELF sections. Actual stack
  high-water use has **not** been measured: it requires running on an emulator.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.
- `qemu-m3` has no per-task stacks; all cooperative tasks share MSP. All images
  include the preemptive runtime's 1 KiB idle stack in `.bss`. The yield,
  slice, sleep, overflow, queue, and isr-sleep images also place two static
  4 KiB task stacks (8192 bytes) in `.bss`; `qemu-preempt-priority` places four
  (16384 bytes); `qemu-preempt-mutex` places three (12288 bytes).
- The "free before stack" figure is not a claim that all remaining RAM is safe
  for stack use; it is simply the space above static data.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. All nine images
override `SVCall`, `PendSV`, `SysTick` (core exceptions 11, 14, 15) and
`TIMER0` (external IRQ 8).

| Field | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Initial MSP | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` |
| Reset vector | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` |
| HardFault vector | `0x0000_4659` | `0x0000_3db9` | `0x0000_3e8d` | `0x0000_3d2d` | `0x0000_3b59` | `0x0000_3f77` | `0x0000_4331` | `0x0000_42a5` | `0x0000_3f09` |
| SVCall vector | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` |
| PendSV vector | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` |
| SysTick vector | `0x0000_01e1` | `0x0000_0409` | `0x0000_0409` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` |
| Reserved system entries (7-10, 13) | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` |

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
  fixed 1 KiB stack; actual stack depth for all images is unmeasured, and the
  static `.bss`/`.data` sizes do not bound stack usage.
- Completed executor slots are retained; task capacity cannot be reclaimed at
  runtime.
- MPS2 memory sizes are model properties, not physical hardware limits.
