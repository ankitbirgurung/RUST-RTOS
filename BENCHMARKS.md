# NANO-RX Size and Performance Measurements (Milestone 3)

## Measurement environment

| Item | Value |
| --- | --- |
| Host | Windows, x86_64-pc-windows-msvc |
| Rust | `rustc 1.101.0 (4fe83d837 2026-12-22)` |
| Cargo | `cargo 1.101.0 (6b5fa4792 2026-12-16)` |
| LLVM tools | LLVM 23.1.8 (from the Rust `llvm-tools-preview` component) |
| Target | `thumbv7em-none-eabihf` |
| Profile | `release` with `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `debug = true` |
| Measurement date | 2026-12-26 |

**No QEMU run was performed.** All numbers below are static image measurements
made on the host. Runtime timing figures are nominal calculations, not
observations.

## Method

`tools/build.ps1` builds the single QEMU firmware image and writes two files to
`target/firmware/`:

1. Builds the image:

   ```powershell
   cargo build --release --locked --target thumbv7em-none-eabihf `
     -p qemu-m3 --features firmware
   ```

2. Clears `target/firmware/` and copies the ELF there as `qemu-m3.elf`.
3. Converts the ELF with `llvm-objcopy -O binary` to `qemu-m3.bin` for size and
   structural verification (QEMU loads the ELF directly).
4. Prints `llvm-size -A -x` section sizes.
5. Runs `tests/verify_image.ps1 -Elf target/firmware/qemu-m3.elf -Bin
   target/firmware/qemu-m3.bin`.
6. Prints the SHA-256 of `qemu-m3.bin`.

Reproduce with:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build.ps1
```

`llvm-size -A -x` output includes debug sections because `debug = true` is part
of the required release profile. Debug sections are stored in the ELF on the
host and are not part of the flat binary.

## QEMU MPS2 AN386 firmware size

### Section breakdown

| Section | `qemu-m3` | Notes |
| --- | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 16460 (`0x404c`) | Reset/boot, kernel, architecture, MPS2 platform, scenario code. |
| `.rodata` | 4088 (`0xff8`) | Formatting strings, test names, diagnostics tables. |
| `.gnu.sgstubs` | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | Kernel `DIAGNOSTICS` block with nonzero initial values. |
| `.bss` | 36 (`0x24`) | Platform/firmware statics. |
| `.uninit` | 0 | No uninitialized static data. |

### Image totals

| Metric | `qemu-m3` |
| --- | ---: |
| Flat binary (`.bin`, inspection only) | 20848 bytes (`0x5170`) |
| ELF on disk (`.elf`) | 578336 bytes |
| `llvm-size -B` `text` | 20740 |
| `llvm-size -B` `data` | 108 |
| `llvm-size -B` `bss` | 36 |
| `llvm-size -B` `dec` | 20884 |
| Code region used of 4194304 bytes | 0.497% |
| Code region free | 4173456 bytes |
| Static RAM (`.data` + `.bss` + `.uninit`) | 144 bytes |
| RAM free before stack (of 4194304) | 4194160 bytes |

Section addresses (VMA; `.data` also shows its load address in the code
region):

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_410c` | `0x2000_0000` / `0x0000_5104` | `0x2000_006c` |

Notes:

- QEMU loads the ELF directly via `-kernel`; the flat `.bin` file is produced
  only for size and structural verification and is not used to run QEMU.
- The 108-byte `.data` is the kernel `DIAGNOSTICS` block. It has nonzero initial
  values (`u32::MAX` "no task" sentinels and `u8::MAX` task-state slots), so it
  is initialized data rather than `.bss`; `cortex-m-rt` copies its load image
  from the code region to `0x2000_0000` before `main`.
- `.bss` includes the scenario-active flag, Timer0 self-test counters/flag,
  SysTick tick counter, fault hook pointers, and the `IrqSignal<8>` mailbox.
- Static RAM does not include the six scenario task values, executor table, or
  stack frames in `main`; they live on the main stack.
- `qemu-m3.bin` is 20848 bytes: 192-byte vector table + 16460-byte `.text` +
  4088-byte `.rodata` + 108-byte `.data` load image.
- The ELF is dominated by DWARF debug information from `debug = true` and
  symbol tables; it should not be compared with the code region capacity.
- There is no heap and no allocator.

## Current SHA-256 (flat binary)

| File | SHA-256 |
| --- | --- |
| `qemu-m3.bin` | `baad4a9db6263a76636b1984b18f12ee91b9f360f96a87d82b9d05a2b0836545` |

The hash identifies the binary built for this report; it will change whenever
source, linker inputs, or toolchain versions change. QEMU runs
`qemu-m3.elf`, not this `.bin`.

## Timing and runtime behavior

**No runtime benchmark has been executed.** In particular:

- No UART output, scheduler timing, or interrupt timing has been observed in
  QEMU or on hardware.
- No cycle count has been measured.
- No interrupt latency, scheduler overhead, or stack high-water mark has been
  measured.

### Nominal `qemu-m3` timing (unmeasured, virtual time only)

`qemu-m3` configures SysTick for a 1 ms virtual tick from QEMU's 25 MHz AN386
system clock:

```text
SYSTICK_RELOAD = 25,000,000 / 1,000 - 1 = 24,999
```

The scenario sleeps 5 ticks and notifies every 2 ticks. Under
`-icount shift=0,sleep=off`, SysTick and Timer0 advance deterministically with
executed instructions, so the scenario checks a sleep delta of 5 to 6 ticks
rather than wall-clock time. These are expected virtual-time behaviors, not
measurements; the image has not been executed here.

## Planned benchmark work (not started)

After QEMU verification, the intended measurements are:

- SysTick interrupt entry/exit latency and worst-case handler duration.
- Executor pass overhead, idle wake-up latency, and notification latency.
- Flash and static RAM size per firmware image.
- Main-stack high-water marks for `qemu-m3`.

None of these runtime results exist yet.
