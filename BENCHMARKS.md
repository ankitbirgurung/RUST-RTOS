# NANO-RX Size and Performance Measurements (Milestone 4)

## Measurement environment

| Item | Value |
| --- | --- |
| Host | Windows, x86_64-pc-windows-msvc |
| Rust | `rustc 1.101.0 (4fe83d837 2026-12-22)` |
| Cargo | `cargo 1.101.0 (6b5fa4792 2026-12-16)` |
| LLVM tools | LLVM 23.1.8 (from the Rust `llvm-tools-preview` component) |
| Target | `thumbv7em-none-eabihf` |
| Profile | `release` with `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `debug = true` |
| Measurement date | 2026-12-27 |

**No QEMU run was performed.** All numbers below are static image measurements
made on the host. Runtime timing figures are nominal calculations, not
observations.

## Method

`tools/build.ps1` builds the three QEMU firmware images and writes an ELF and a
flat `.bin` for each to `target/firmware/`:

1. Builds all binaries in the firmware package:

   ```powershell
   cargo build --release --locked --target thumbv7em-none-eabihf `
     -p qemu-m3 --features firmware --bins
   ```

2. Clears `target/firmware/` and copies each ELF there as
   `qemu-m3.elf`, `qemu-preempt-yield.elf`, and `qemu-preempt-slice.elf`.
3. Converts each ELF with `llvm-objcopy -O binary` to a matching `.bin` for
   size and structural verification (QEMU loads the ELF directly).
4. Prints `llvm-size -A -x` section sizes for each image.
5. Runs `tests/verify_image.ps1 -Elf <image>.elf -Bin <image>.bin` for each
   image.
6. Prints the SHA-256 of each `.bin`.

Reproduce with:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\build.ps1
```

`llvm-size -A -x` output includes debug sections because `debug = true` is part
of the required release profile. Debug sections are stored in the ELF on the
host and are not part of the flat binary.

## QEMU MPS2 AN386 firmware size

### Section breakdown

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | Notes |
| --- | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 16892 (`0x41fc`) | 14308 (`0x37e4`) | 14552 (`0x38d8`) | Reset/boot, kernel, architecture, MPS2 platform, scenario/probe code. |
| `.rodata` | 4104 (`0x1008`) | 3364 (`0xd24`) | 3504 (`0xdb0`) | Formatting strings, test names, diagnostics tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS` block with nonzero initial values. |
| `.bss` | 144 (`0x90`) | 8356 (`0x20a4`) | 8348 (`0x209c`) | Platform/firmware statics; preemptive images include two static 4 KiB task stacks (8192 bytes). |
| `.uninit` | 0 | 0 | 0 | No uninitialized static data. |

### Image totals

| Metric | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` |
| --- | ---: | ---: | ---: |
| Flat binary (`.bin`, inspection only) | 21296 bytes (`0x5330`) | 17972 bytes (`0x4634`) | 18356 bytes (`0x47b4`) |
| ELF on disk (`.elf`) | 601000 bytes | 540948 bytes | 543488 bytes |
| `llvm-size -B` `text` | 21188 | 17864 | 18248 |
| `llvm-size -B` `data` | 108 | 108 | 108 |
| `llvm-size -B` `bss` | 144 | 8356 | 8348 |
| `llvm-size -B` `dec` | 21440 | 26328 | 26704 |
| Code region used of 4194304 bytes | 0.508% | 0.429% | 0.438% |
| Code region free | 4173008 bytes | 4176332 bytes | 4175948 bytes |
| Static RAM (`.data` + `.bss` + `.uninit`) | 252 bytes | 8464 bytes | 8456 bytes |
| RAM free before stack (of 4194304) | 4194052 bytes | 4185840 bytes | 4185848 bytes |

Section addresses (VMA; `.data` also shows its load address in the code
region):

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_42bc` | `0x2000_0000` / `0x0000_52c4` | `0x2000_006c` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_38a4` | `0x2000_0000` / `0x0000_45c8` | `0x2000_0070` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3998` | `0x2000_0000` / `0x0000_4748` | `0x2000_0070` |

Notes:

- QEMU loads the ELF directly via `-kernel`; the flat `.bin` files are produced
  only for size and structural verification and are not used to run QEMU.
- The 108-byte `.data` is the kernel `DIAGNOSTICS` block. It has nonzero initial
  values (`u32::MAX` "no task" sentinels and `u8::MAX` task-state slots), so it
  is initialized data rather than `.bss`; `cortex-m-rt` copies its load image
  from the code region to `0x2000_0000` before `main`.
- In `qemu-m3`, `.bss` includes the scenario-active flag, Timer0 self-test
  counters/flag, SysTick tick counter, fault hook pointers, the `IrqSignal<8>`
  mailbox, and the 108-byte preemptive runtime scheduler state.
- In the preemptive images, `.bss` additionally holds the two 8192 bytes of
  static task stacks, plus small atomic scenario/progress state.
- Static RAM does not include the `qemu-m3` scenario task values, executor
  table, or stack frames in `main`; they live on the main stack.
- `qemu-m3.bin` is 21296 bytes: 192-byte vector table + 16892-byte `.text` +
  4104-byte `.rodata` + 108-byte `.data` load image. The preemptive image sizes
  follow the same sum.
- The ELFs are dominated by DWARF debug information from `debug = true` and
  symbol tables; they should not be compared with the code region capacity.
- There is no heap and no allocator.

## Current SHA-256 (flat binary)

| File | SHA-256 |
| --- | --- |
| `qemu-m3.bin` | `30a7a6f1d2841244268de0220e72ab2b5edbe4d7b195f2727e461e55b4220f7a` |
| `qemu-preempt-yield.bin` | `979a1afec23e19108594d3c2d0f6267f0f7d192479b1cc2eba60e1f6645bb509` |
| `qemu-preempt-slice.bin` | `8d74a05d47981fb6a51a1b49cb8d0f2ec8b7e23db086e8f6e67964c75a42f065` |

The hashes identify the binaries built for this report; they will change
whenever source, linker inputs, or toolchain versions change. QEMU runs the
`.elf` files, not these `.bin` files.

## Timing and runtime behavior

**No runtime benchmark has been executed.** In particular:

- No UART output, scheduler timing, context-switch timing, or interrupt timing
  has been observed in QEMU or on hardware.
- No cycle count has been measured.
- No interrupt latency, scheduler overhead, context-switch cost, or stack
  high-water mark has been measured.

### Nominal timing (unmeasured, virtual time only)

All images configure SysTick for a 1 ms virtual tick from QEMU's 25 MHz AN386
system clock:

```text
SYSTICK_RELOAD = 25,000,000 / 1,000 - 1 = 24,999
```

`qemu-m3`'s scenario sleeps 5 ticks and notifies every 2 ticks. Under
`-icount shift=0,sleep=off`, SysTick and Timer0 advance deterministically with
executed instructions, so the scenario checks a sleep delta of 5 to 6 ticks
rather than wall-clock time.

`qemu-preempt-slice` pends `PendSV` on every 5th SysTick tick (5 ms virtual
time). Its two tasks each run 4 spin probes of 3,000,000 loop iterations, so
the image executes roughly 48 million loop instructions in total; under the
harness's `-icount shift=0` this is expected to span well over 5 ms of virtual
time and stay below the 300-tick watchdog. These are expected virtual-time
behaviors, not measurements; the image has not been executed here.

## Planned benchmark work (not started)

After QEMU verification, the intended measurements are:

- SysTick interrupt entry/exit latency and worst-case handler duration.
- `PendSV` context-switch cycle count and round-trip latency.
- Executor pass overhead, idle wake-up latency, and notification latency.
- Flash and static RAM size per firmware image.
- Main-stack and per-task stack high-water marks for all three images.

None of these runtime results exist yet.
