# NANO-RX Memory Map (Milestone 3)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine. It is an Arm
Cortex-M4 board model, not an STM32 and not an x86 386.

| Region | Address range | Size | Use |
| --- | --- | --- | --- |
| ZBT SSRAM1 (code) | `0x0000_0000` - `0x003F_FFFF` | 4 MiB | Vector table, `.text`, `.rodata`, and `.data` load image. QEMU loads the ELF here. |
| ZBT SSRAM2&3 (RAM) | `0x2000_0000` - `0x203F_FFFF` | 4 MiB | `.data`, `.bss`, `.uninit`, and main stack. |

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

The stack is the Cortex-M main stack (MSP) and grows downward from the stack
top. There is no guard page or stack-overflow detection.

## Kernel memory model

Milestone 4 adds no heap:

- `Executor<'a, const N: usize>` contains a fixed-size `Scheduler<'a, N>` with
  a pure `Schedule<N>` (states, deadlines, notification flags, cursor) and a
  `[Option<&'a mut dyn Task>; N]` storage array. `N` is chosen at compile time.
  There is no `Box`, `Vec`, `String`, or allocator.
- The preemptive runtime adds a fixed `PreemptScheduler<8>` static (108 bytes)
  in `.bss`; each preemptive task's stack is a separate 8-byte-aligned static
  4 KiB array supplied by the firmware, not a heap allocation.
- `kernel::diag::DIAGNOSTICS` is a 108-byte (`0x6c`) static block with nonzero
  initial values (`u32::MAX` current/last task sentinels and `u8::MAX`
  task-state slots). It is therefore placed in `.data`, with a load image in
  the code region that `cortex-m-rt` copies to `0x2000_0000` before `main`.
- In the `qemu-m3` firmware, the six scenario task values, the
  `Executor::<8>` value, and the platform/clock handles are local variables in
  `main`, so they live on the **main stack** (MSP), not in `.bss`. They are
  statically sized and never heap-allocated, but they are not included in the
  ELF `.bss` measurement.
- Static globals in `qemu-m3` account for 144 bytes of `.bss`: the
  scenario-active flag, Timer0 self-test state, SysTick tick counter, fault
  hook pointers, the `IrqSignal<8>` mailbox, and the 108-byte preemptive
  runtime scheduler state.
- Task objects are borrowed for the executor's lifetime. Completed task slots
  remain occupied, so the table never grows or reuses slots.
- Actual main-stack high-water use (including task objects, executor tables,
  and call frames) has **not** been measured. It requires running on an
  emulator. The "free RAM before stack" figure is the space available to the
  stack, not a claim that all of it is safe to use.

## Section layout and measured usage

Measured from the release image built on `rustc 1.101.0` (see
[BENCHMARKS.md](BENCHMARKS.md) for exact commands, file sizes, and hashes).

| Section | `qemu-m3` | Notes |
| --- | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 16460 (`0x404c`) | Reset/boot, kernel, architecture, MPS2 platform, firmware code. |
| `.rodata` | 4088 (`0xff8`) | Strings and tables. |
| `.gnu.sgstubs` | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | Kernel `DIAGNOSTICS`. |
| `.bss` | 36 (`0x24`) | Platform/firmware statics. |
| `.uninit` | 0 | No uninitialized static data. |
| **Flat binary (inspection only)** | **20848 (`0x5170`)** | QEMU loads the ELF, not this `.bin`. |
| **ELF file** | 578336 bytes on disk | Includes debug sections. |

Section addresses:

- `qemu-m3`: `.vector_table` at `0x0000_0000`, `.text` at `0x0000_00c0`,
  `.rodata` at `0x0000_410c`, `.data` VMA `0x2000_0000` / LMA `0x0000_5104`,
  `.bss` at `0x2000_006c`, `.uninit` at `0x2000_0090`.

Notes on the table:

- `llvm-size -B` reports `text = 20740`, `data = 108`, `bss = 36`,
  `dec = 20884` for `qemu-m3`. `llvm-size`'s `text` column includes
  `.vector_table`, `.text`, and `.rodata`, but not the `.data` load image in
  the code region.
- The ELF `Total` from `llvm-size -A -x` includes `.debug_*`, `.comment`, and
  symbol tables. Those bytes are not part of the code-region image.
- `.data` is non-empty (108 bytes of `DIAGNOSTICS`). Its load address (LMA) is
  in the code region and `cortex-m-rt`'s `Reset` handler copies it to RAM at
  `0x2000_0000` before `main`. `tests/verify_image.ps1` includes `.data`'s LMA
  when checking the flat-binary length.
- `qemu-m3.bin` is inspection-only; QEMU is given `qemu-m3.elf`.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 20848 bytes (`0x5170`) | 4194304 bytes | 4173456 bytes | 0.497% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 36 | 0 | 144 bytes | 4194160 bytes (of 4194304) | `0x2040_0000` |

- Static RAM usage is measured exactly from the ELF sections. Actual stack
  high-water use has **not** been measured: it requires running on an emulator.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.
- There are no per-task stacks. All tasks share MSP.
- The "free before stack" figure is not a claim that all remaining RAM is safe
  for stack use; it is simply the space above static data.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. `qemu-m3`
overrides `SysTick` (core exception 15) and `TIMER0` (external IRQ 8).

| Field | `qemu-m3` |
| --- | --- |
| Initial MSP | `0x2040_0000` |
| Reset vector | `0x0000_00c1` |
| HardFault vector | `0x0000_40eb` |
| Reserved system entries (7-10, 13) | `0x0000_0000` |

All non-reserved entries point into the code region with the Thumb bit (bit 0)
set. `tests/verify_image.ps1` checks the initial SP, Reset and HardFault
vectors, every non-zero vector's Thumb bit and code-region range, and the
section bounds. This is a host-side structural check; it does not execute the
image.

## Memory limitations

- No MPU regions, stack guard, or overflow detection.
- No per-task stacks, so there is no per-task stack budget; all tasks share MSP.
- Actual stack depth for `qemu-m3` is unmeasured; the static `.bss`/`.data`
  sizes do not bound stack usage.
- Completed executor slots are retained; task capacity cannot be reclaimed at
  runtime.
- MPS2 memory sizes are model properties, not physical hardware limits.
