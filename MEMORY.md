# NANO-RX Memory Map (Milestone 4)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine, built as four
images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`). It is an Arm Cortex-M4 board model, not an STM32 and not
an x86 386.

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
or stack-overflow detection.

## Kernel memory model

Milestone 4 adds no heap:

- `Executor<'a, const N: usize>` contains a fixed-size `Scheduler<'a, N>` with
  a pure `Schedule<N>` (states, deadlines, notification flags, cursor) and a
  `[Option<&'a mut dyn Task>; N]` storage array. `N` is chosen at compile time.
  There is no `Box`, `Vec`, `String`, or allocator.
- The preemptive runtime is a fixed static cell containing a
  `PreemptScheduler<8>` (108 bytes), the pending task action, the latest tick,
  idle bookkeeping, and the built-in idle task's 8-byte-aligned 1 KiB
  (`256` x `u32`) stack. Each preemptive task's stack is a separate
  8-byte-aligned static 4 KiB array supplied by the firmware, not a heap
  allocation.
- `kernel::diag::DIAGNOSTICS` is a 108-byte (`0x6c`) static block with nonzero
  initial values (`u32::MAX` current/last task sentinels and `u8::MAX`
  task-state slots). It is therefore placed in `.data`, with a load image in
  the code region that `cortex-m-rt` copies to `0x2000_0000` before `main`.
- In `qemu-m3`, the six scenario task values, the `Executor::<8>` value, and
  the platform/clock handles are local variables in `main`, so they live on the
  **main stack** (MSP), not in `.bss`. They are statically sized and never
  heap-allocated, but they are not included in the ELF `.bss` measurement.
- Static globals in `qemu-m3` account for 1188 bytes of `.bss`: the
  scenario-active flag, Timer0 self-test state, SysTick tick counter, fault
  hook pointers, the `IrqSignal<8>` mailbox, and the preemptive runtime cell
  (including its 1 KiB idle stack).
- In the preemptive images, `.bss` includes the two static 4 KiB task stacks
  (8192 bytes total), the runtime's 1 KiB idle stack, platform statics, and
  small atomic scenario state (progress counters, wake/delta tables, error
  masks, and completion flags).
- Task objects are borrowed for the executor's lifetime. Completed task slots
  remain occupied, so the table never grows or reuses slots.
- Actual main-stack, idle-stack, and per-task stack high-water use has **not**
  been measured. It requires running on an emulator. The "free RAM before stack"
  figure is the space available above static data, not a claim that all of it
  is safe to use.

## Section layout and measured usage

Measured from the release images built on `rustc 1.101.0` (see
[BENCHMARKS.md](BENCHMARKS.md) for exact commands, file sizes, and hashes).

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | Notes |
| --- | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17036 (`0x428c`) | 14660 (`0x3944`) | 14908 (`0x3a3c`) | 14544 (`0x38d0`) | Reset/boot, kernel, architecture, MPS2 platform, firmware code. |
| `.rodata` | 4104 (`0x1008`) | 3408 (`0xd50`) | 3548 (`0xddc`) | 3456 (`0xd80`) | Strings and tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS`. |
| `.bss` | 1188 (`0x4a4`) | 9404 (`0x24bc`) | 9396 (`0x24b4`) | 9416 (`0x24c8`) | Platform/firmware statics and runtime idle stack; preemptive images also include two 4 KiB task stacks. |
| `.uninit` | 0 | 0 | 0 | 0 | No uninitialized static data. |
| **Flat binary (inspection only)** | **21440 (`0x53c0`)** | **18368 (`0x47c0`)** | **18756 (`0x4944`)** | **18300 (`0x477c`)** | QEMU loads the ELF, not these `.bin` files. |
| **ELF file** | 603728 bytes on disk | 546640 bytes on disk | 549252 bytes on disk | 550944 bytes on disk | Includes debug sections. |

Section addresses:

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` | `.uninit` |
| --- | --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_434c` | `0x2000_0000` / `0x0000_5354` | `0x2000_0070` | `0x2000_0514` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3a04` | `0x2000_0000` / `0x0000_4754` | `0x2000_0070` | `0x2000_252c` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3afc` | `0x2000_0000` / `0x0000_48d8` | `0x2000_0070` | `0x2000_2524` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3990` | `0x2000_0000` / `0x0000_4710` | `0x2000_0070` | `0x2000_2538` |

Notes on the table:

- `llvm-size -B` reports:
  - `qemu-m3`: `text = 21332`, `data = 108`, `bss = 1188`, `dec = 22628`.
  - `qemu-preempt-yield`: `text = 18260`, `data = 108`, `bss = 9404`,
    `dec = 27772`.
  - `qemu-preempt-slice`: `text = 18648`, `data = 108`, `bss = 9396`,
    `dec = 28152`.
  - `qemu-preempt-sleep`: `text = 18192`, `data = 108`, `bss = 9416`,
    `dec = 27716`.
  `llvm-size`'s `text` column includes `.vector_table`, `.text`, and `.rodata`,
  but not the `.data` load image in the code region.
- The ELF `Total` from `llvm-size -A -x` includes `.debug_*`, `.comment`, and
  symbol tables. Those bytes are not part of the code-region image.
- `.data` is non-empty (108 bytes of `DIAGNOSTICS`). Its load address (LMA) is
  in the code region and `cortex-m-rt`'s `Reset` handler copies it to RAM at
  `0x2000_0000` before `main`. `tests/verify_image.ps1` includes `.data`'s LMA
  when checking the flat-binary length.
- The `.bin` files are inspection-only; QEMU is given the `.elf` files.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 21440 bytes (`0x53c0`) | 4194304 bytes | 4172864 bytes | 0.511% |
| `qemu-preempt-yield` | 18368 bytes (`0x47c0`) | 4194304 bytes | 4175936 bytes | 0.438% |
| `qemu-preempt-slice` | 18756 bytes (`0x4944`) | 4194304 bytes | 4175548 bytes | 0.447% |
| `qemu-preempt-sleep` | 18300 bytes (`0x477c`) | 4194304 bytes | 4176004 bytes | 0.436% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 1188 | 0 | 1296 bytes | 4193008 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-yield` | 108 | 9404 | 0 | 9512 bytes | 4184792 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-slice` | 108 | 9396 | 0 | 9504 bytes | 4184800 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-sleep` | 108 | 9416 | 0 | 9524 bytes | 4184780 bytes (of 4194304) | `0x2040_0000` |

- Static RAM usage is measured exactly from the ELF sections. Actual stack
  high-water use has **not** been measured: it requires running on an emulator.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.
- `qemu-m3` has no per-task stacks; all cooperative tasks share MSP. All images
  include the preemptive runtime's 1 KiB idle stack in `.bss`. The preemptive
  images also place two static 4 KiB task stacks (8192 bytes) in `.bss`.
- The "free before stack" figure is not a claim that all remaining RAM is safe
  for stack use; it is simply the space above static data.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. All four images
override `SVCall`, `PendSV`, `SysTick` (core exceptions 11, 14, 15) and
`TIMER0` (external IRQ 8).

| Field | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` |
| --- | --- | --- | --- | --- |
| Initial MSP | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` |
| Reset vector | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` |
| HardFault vector | `0x0000_432b` | `0x0000_39e3` | `0x0000_3adb` | `0x0000_396f` |
| SVCall vector | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` |
| PendSV vector | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` |
| SysTick vector | `0x0000_01e1` | `0x0000_0409` | `0x0000_0409` | `0x0000_01e1` |
| Reserved system entries (7-10, 13) | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` |

All non-reserved entries point into the code region with the Thumb bit (bit 0)
set. `tests/verify_image.ps1` checks the initial SP, Reset and HardFault
vectors, every non-zero vector's Thumb bit and code-region range, and the
section bounds. This is a host-side structural check; it does not execute the
image.

## Memory limitations

- No MPU regions, stack guard, or overflow detection.
- Preemptive tasks have fixed 4 KiB stacks and the built-in idle task has a
  fixed 1 KiB stack; actual stack depth for all images is unmeasured, and the
  static `.bss`/`.data` sizes do not bound stack usage.
- Completed executor slots are retained; task capacity cannot be reclaimed at
  runtime.
- MPS2 memory sizes are model properties, not physical hardware limits.
