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

**No QEMU run was performed for these images in this environment.** All numbers
below are static image measurements made on the host. Runtime timing figures
are nominal calculations, not observations. Earlier revisions of the images were
run externally in QEMU 8.2.2 (see [README.md](README.md)); the current images,
including the sleep/idle image and the frame-layout and start-race fixes, have
not been run here.

## Method

`tools/build.ps1` builds the four QEMU firmware images and writes an ELF and a
flat `.bin` for each to `target/firmware/`:

1. Builds all binaries in the firmware package:

   ```powershell
   cargo build --release --locked --target thumbv7em-none-eabihf `
     -p qemu-m3 --features firmware --bins
   ```

2. Clears `target/firmware/` and copies each ELF there as
   `qemu-m3.elf`, `qemu-preempt-yield.elf`, `qemu-preempt-slice.elf`, and
   `qemu-preempt-sleep.elf`.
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

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | Notes |
| --- | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17036 (`0x428c`) | 14660 (`0x3944`) | 14908 (`0x3a3c`) | 14544 (`0x38d0`) | Reset/boot, kernel, architecture, MPS2 platform, scenario/probe code. |
| `.rodata` | 4104 (`0x1008`) | 3408 (`0xd50`) | 3548 (`0xddc`) | 3456 (`0xd80`) | Formatting strings, test names, diagnostics tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS` block with nonzero initial values. |
| `.bss` | 1188 (`0x4a4`) | 9404 (`0x24bc`) | 9396 (`0x24b4`) | 9416 (`0x24c8`) | Platform/firmware statics and runtime idle stack; preemptive images include two static 4 KiB task stacks (8192 bytes). |
| `.uninit` | 0 | 0 | 0 | 0 | No uninitialized static data. |

### Image totals

| Metric | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` |
| --- | ---: | ---: | ---: | ---: |
| Flat binary (`.bin`, inspection only) | 21440 bytes (`0x53c0`) | 18368 bytes (`0x47c0`) | 18756 bytes (`0x4944`) | 18300 bytes (`0x477c`) |
| ELF on disk (`.elf`) | 603728 bytes | 546640 bytes | 549252 bytes | 550944 bytes |
| `llvm-size -B` `text` | 21332 | 18260 | 18648 | 18192 |
| `llvm-size -B` `data` | 108 | 108 | 108 | 108 |
| `llvm-size -B` `bss` | 1188 | 9404 | 9396 | 9416 |
| `llvm-size -B` `dec` | 22628 | 27772 | 28152 | 27716 |
| Code region used of 4194304 bytes | 0.511% | 0.438% | 0.447% | 0.436% |
| Code region free | 4172864 bytes | 4175936 bytes | 4175548 bytes | 4176004 bytes |
| Static RAM (`.data` + `.bss` + `.uninit`) | 1296 bytes | 9512 bytes | 9504 bytes | 9524 bytes |
| RAM free before stack (of 4194304) | 4193008 bytes | 4184792 bytes | 4184800 bytes | 4184780 bytes |

Section addresses (VMA; `.data` also shows its load address in the code
region):

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_434c` | `0x2000_0000` / `0x0000_5354` | `0x2000_0070` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3a04` | `0x2000_0000` / `0x0000_4754` | `0x2000_0070` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3afc` | `0x2000_0000` / `0x0000_48d8` | `0x2000_0070` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3990` | `0x2000_0000` / `0x0000_4710` | `0x2000_0070` |

Notes:

- QEMU loads the ELF directly via `-kernel`; the flat `.bin` files are produced
  only for size and structural verification and are not used to run QEMU.
- The 108-byte `.data` is the kernel `DIAGNOSTICS` block. It has nonzero initial
  values (`u32::MAX` "no task" sentinels and `u8::MAX` task-state slots), so it
  is initialized data rather than `.bss`; `cortex-m-rt` copies its load image
  from the code region to `0x2000_0000` before `main`.
- In `qemu-m3`, `.bss` includes the scenario-active flag, Timer0 self-test
  counters/flag, SysTick tick counter, fault hook pointers, the `IrqSignal<8>`
  mailbox, and the preemptive runtime cell with its 1 KiB built-in idle stack.
- In the preemptive images, `.bss` additionally holds the two 8192 bytes of
  static task stacks, the 1 KiB idle stack, and small atomic scenario/progress
  state (wake/delta tables, error masks, completion flags).
- Static RAM does not include the `qemu-m3` scenario task values, executor
  table, or stack frames in `main`; they live on the main stack.
- `qemu-m3.bin` is 21440 bytes: 192-byte vector table + 17036-byte `.text` +
  4104-byte `.rodata` + 108-byte `.data` load image. The preemptive image sizes
  follow the same sum.
- The ELFs are dominated by DWARF debug information from `debug = true` and
  symbol tables; they should not be compared with the code region capacity.
- There is no heap and no allocator.

## Current SHA-256 (flat binary)

| File | SHA-256 |
| --- | --- |
| `qemu-m3.bin` | `490d751639ef0dd5312e365f513a0b8ecbe5ec89116afaddc780dca8d5235892` |
| `qemu-preempt-yield.bin` | `76c91c4e17bde3f096f21a6cb6b46e33f48bd1f274b2477e91dafad66afb4a0e` |
| `qemu-preempt-slice.bin` | `2a22a7433f05c59fc8fd5f606d6bd6acf38fb377c797115bea06a42c6437943f` |
| `qemu-preempt-sleep.bin` | `54556f14d13f61b0787005d4f37129a58e2be5c2a3289718441a0b9acaa8d1fe` |

The hashes identify the binaries built for this report; they will change
whenever source, linker inputs, or toolchain versions change. QEMU runs the
`.elf` files, not these `.bin` files.

## Timing and runtime behavior

**No runtime benchmark has been executed.** In particular:

- No UART output, scheduler timing, context-switch timing, or interrupt timing
  has been observed in QEMU or on hardware for these images.
- No cycle count has been measured.
- No interrupt latency, scheduler overhead, context-switch cost, idle wake-up
  latency, or stack high-water mark has been measured.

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

`qemu-preempt-sleep` calls `preempt::set_tick(now)` every tick and pends
`PendSV` every tick while the scenario is active. Task A sleeps 5 then 3 ticks
(nominal wake ticks 5 and 8); task B sleeps 9 then 2 ticks (nominal wake ticks 9
and 11). Each measured delta is required to lie in `requested..=requested+3`
ticks; the critical section around reading the start tick and arming the sleep
keeps the nominal delta at exactly the requested tick count (plus at most one
tick if SysTick runs before `PendSV` applies the action). The watchdog fires at
300 ticks if both tasks do not finish. While both tasks sleep, the runtime
switches to the built-in idle task (`WFI` loop); SysTick wakes it every tick so
`PendSV` can check for expired sleepers. These are expected virtual-time
behaviors, not measurements.

## Planned benchmark work (not started)

After QEMU verification, the intended measurements are:

- SysTick interrupt entry/exit latency and worst-case handler duration.
- `PendSV` context-switch cycle count and round-trip latency.
- Executor pass overhead, idle wake-up latency, and notification latency.
- Flash and static RAM size per firmware image.
- Main-stack, idle-stack, and per-task stack high-water marks for all four
  images.

None of these runtime results exist yet.
