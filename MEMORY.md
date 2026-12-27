# NANO-RX Memory Map (Milestone 4)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine, built as six
images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`). It is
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
  stack bounds, and fixed priorities), the pending task action, the latest
  tick, idle bookkeeping (including the idle stack's canary and bounds), and
  the built-in idle task's 8-byte-aligned 1 KiB (`256` x `u32`) stack. Each
  preemptive task's stack is a separate 8-byte-aligned static 4 KiB array
  supplied by the firmware, not a heap allocation. `spawn` requires at least 79
  words (canary + 52-word initial frame + 26-word full PendSV save), writes the
  canary at the low word, and records the task's fixed priority.
- `kernel::diag::DIAGNOSTICS` is a 108-byte (`0x6c`) static block with nonzero
  initial values (`u32::MAX` current/last task sentinels and `u8::MAX`
  task-state slots). It is therefore placed in `.data`, with a load image in
  the code region that `cortex-m-rt` copies to `0x2000_0000` before `main`.
- In `qemu-m3`, the six scenario task values, the `Executor::<8>` value, and
  the platform/clock handles are local variables in `main`, so they live on the
  **main stack** (MSP), not in `.bss`. They are statically sized and never
  heap-allocated, but they are not included in the ELF `.bss` measurement.
- Static globals in `qemu-m3` account for 1312 bytes of `.bss`: the
  scenario-active flag, Timer0 self-test state, SysTick tick counter, fault
  hook pointers, the `IrqSignal<8>` mailbox, and the preemptive runtime cell
  (including its stack bounds, priority array, and 1 KiB idle stack).
- In the preemptive images, `.bss` includes the static 4 KiB task stacks
  (8192 bytes total for two tasks; 16384 bytes for four tasks in
  `qemu-preempt-priority`), the runtime's 1 KiB idle stack, platform statics,
  and small atomic scenario state (progress counters, wake/delta tables, error
  masks, canary address, and completion flags). In `qemu-preempt-overflow`,
  `EXPECTED_TASK_ID` has a nonzero initial value (`u32::MAX`); in
  `qemu-preempt-priority`, `IDLE_BEFORE_HIGH_WAKE` is initialized to
  `u32::MAX`. Each adds 4 bytes to `.data`, making it 112 bytes.
- Task objects are borrowed for the executor's lifetime. Completed task slots
  remain occupied, so the table never grows or reuses slots.
- Actual main-stack, idle-stack, and per-task stack high-water use has **not**
  been measured. It requires running on an emulator. The "free RAM before stack"
  figure is the space available above static data, not a claim that all of it
  is safe to use.

## Section layout and measured usage

Measured from the release images built on `rustc 1.101.0` (see
[BENCHMARKS.md](BENCHMARKS.md) for exact commands, file sizes, and hashes).

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17792 (`0x4580`) | 15472 (`0x3c70`) | 15720 (`0x3d68`) | 15356 (`0x3bfc`) | 14848 (`0x3a00`) | 15956 (`0x3e54`) | Reset/boot, kernel, architecture, MPS2 platform, firmware code. |
| `.rodata` | 4352 (`0x1100`) | 3708 (`0xe7c`) | 3848 (`0xf08`) | 3756 (`0xeac`) | 3532 (`0xdcc`) | 3736 (`0xe98`) | Strings and tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | Kernel `DIAGNOSTICS`; overflow and priority images each add a nonzero-initialized atomic. |
| `.bss` | 1312 (`0x520`) | 9528 (`0x2538`) | 9520 (`0x2530`) | 9540 (`0x2544`) | 9500 (`0x251c`) | 17768 (`0x4568`) | Platform/firmware statics and runtime idle stack; preemptive images also include static 4 KiB task stacks (two in yield/slice/sleep/overflow, four in priority). |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |
| **Flat binary (inspection only)** | **22444 (`0x57ac`)** | **19480 (`0x4c18`)** | **19868 (`0x4d9c`)** | **19412 (`0x4bd4`)** | **18684 (`0x48fc`)** | **19996 (`0x4e1c`)** | QEMU loads the ELF, not these `.bin` files. |
| **ELF file** | 617116 bytes on disk | 560752 bytes on disk | 563372 bytes on disk | 565056 bytes on disk | 557400 bytes on disk | 572736 bytes on disk | Includes debug sections. |

Section addresses:

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` | `.uninit` |
| --- | --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4640` | `0x2000_0000` / `0x0000_5740` | `0x2000_0070` | `0x2000_0590` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3d30` | `0x2000_0000` / `0x0000_4bac` | `0x2000_0070` | `0x2000_25a8` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3e28` | `0x2000_0000` / `0x0000_4d30` | `0x2000_0070` | `0x2000_25a0` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3cbc` | `0x2000_0000` / `0x0000_4b68` | `0x2000_0070` | `0x2000_25b4` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3ac0` | `0x2000_0000` / `0x0000_488c` | `0x2000_0070` | `0x2000_258c` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f14` | `0x2000_0000` / `0x0000_4dac` | `0x2000_0070` | `0x2000_45d8` |

Notes on the table:

- `llvm-size -B` reports:
  - `qemu-m3`: `text = 22336`, `data = 108`, `bss = 1312`, `dec = 23756`.
  - `qemu-preempt-yield`: `text = 19372`, `data = 108`, `bss = 9528`,
    `dec = 29008`.
  - `qemu-preempt-slice`: `text = 19760`, `data = 108`, `bss = 9520`,
    `dec = 29388`.
  - `qemu-preempt-sleep`: `text = 19304`, `data = 108`, `bss = 9540`,
    `dec = 28952`.
  - `qemu-preempt-overflow`: `text = 18572`, `data = 112`, `bss = 9500`,
    `dec = 28184`.
  - `qemu-preempt-priority`: `text = 19884`, `data = 112`, `bss = 17768`,
    `dec = 37764`.
  `llvm-size`'s `text` column includes `.vector_table`, `.text`, and `.rodata`,
  but not the `.data` load image in the code region.
- The ELF `Total` from `llvm-size -A -x` includes `.debug_*`, `.comment`, and
  symbol tables. Those bytes are not part of the code-region image.
- `.data` is non-empty (108 bytes of `DIAGNOSTICS`; 112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority`). Its load address (LMA)
  is in the code region and `cortex-m-rt`'s `Reset` handler copies it to RAM at
  `0x2000_0000` before `main`. `tests/verify_image.ps1` includes `.data`'s LMA
  when checking the flat-binary length.
- The `.bin` files are inspection-only; QEMU is given the `.elf` files.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 22444 bytes (`0x57ac`) | 4194304 bytes | 4171860 bytes | 0.535% |
| `qemu-preempt-yield` | 19480 bytes (`0x4c18`) | 4194304 bytes | 4174824 bytes | 0.464% |
| `qemu-preempt-slice` | 19868 bytes (`0x4d9c`) | 4194304 bytes | 4174436 bytes | 0.474% |
| `qemu-preempt-sleep` | 19412 bytes (`0x4bd4`) | 4194304 bytes | 4174892 bytes | 0.463% |
| `qemu-preempt-overflow` | 18684 bytes (`0x48fc`) | 4194304 bytes | 4175620 bytes | 0.445% |
| `qemu-preempt-priority` | 19996 bytes (`0x4e1c`) | 4194304 bytes | 4174308 bytes | 0.477% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 1312 | 0 | 1420 bytes | 4192884 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-yield` | 108 | 9528 | 0 | 9636 bytes | 4184668 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-slice` | 108 | 9520 | 0 | 9628 bytes | 4184676 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-sleep` | 108 | 9540 | 0 | 9648 bytes | 4184656 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-overflow` | 112 | 9500 | 0 | 9612 bytes | 4184692 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-priority` | 112 | 17768 | 0 | 17880 bytes | 4176424 bytes (of 4194304) | `0x2040_0000` |

- Static RAM usage is measured exactly from the ELF sections. Actual stack
  high-water use has **not** been measured: it requires running on an emulator.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.
- `qemu-m3` has no per-task stacks; all cooperative tasks share MSP. All images
  include the preemptive runtime's 1 KiB idle stack in `.bss`. The yield,
  slice, sleep, and overflow images also place two static 4 KiB task stacks
  (8192 bytes) in `.bss`; `qemu-preempt-priority` places four (16384 bytes).
- The "free before stack" figure is not a claim that all remaining RAM is safe
  for stack use; it is simply the space above static data.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. All six images
override `SVCall`, `PendSV`, `SysTick` (core exceptions 11, 14, 15) and
`TIMER0` (external IRQ 8).

| Field | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` |
| --- | --- | --- | --- | --- | --- | --- |
| Initial MSP | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` |
| Reset vector | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` |
| HardFault vector | `0x0000_4621` | `0x0000_3d11` | `0x0000_3e09` | `0x0000_3c9d` | `0x0000_3a9f` | `0x0000_3ef3` |
| SVCall vector | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` |
| PendSV vector | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` |
| SysTick vector | `0x0000_01e1` | `0x0000_0409` | `0x0000_0409` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` |
| Reserved system entries (7-10, 13) | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` |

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
