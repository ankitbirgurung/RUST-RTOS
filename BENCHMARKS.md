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

**No QEMU run was performed in this environment.** All numbers below are static
image measurements made on the host. Runtime timing figures are nominal
calculations, not observations. The user reported that the four images built
before the spawn-lifetime change (`qemu-m3`, `qemu-preempt-yield`,
`qemu-preempt-slice`, `qemu-preempt-sleep`) pass in an external QEMU 8.2.2 run
(see [README.md](README.md)); `qemu-preempt-overflow`, `qemu-preempt-priority`,
and images changed afterward have not been run here or externally.

## Method

`tools/build.ps1` builds the six QEMU firmware images and writes an ELF and a
flat `.bin` for each to `target/firmware/`:

1. Builds all binaries in the firmware package:

   ```powershell
   cargo build --release --locked --target thumbv7em-none-eabihf `
     -p qemu-m3 --features firmware --bins
   ```

2. Clears `target/firmware/` and copies each ELF there as
   `qemu-m3.elf`, `qemu-preempt-yield.elf`, `qemu-preempt-slice.elf`,
   `qemu-preempt-sleep.elf`, `qemu-preempt-overflow.elf`, and
   `qemu-preempt-priority.elf`.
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

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17792 (`0x4580`) | 15472 (`0x3c70`) | 15720 (`0x3d68`) | 15356 (`0x3bfc`) | 14848 (`0x3a00`) | 15956 (`0x3e54`) | Reset/boot, kernel, architecture, MPS2 platform, scenario/probe code. |
| `.rodata` | 4352 (`0x1100`) | 3708 (`0xe7c`) | 3848 (`0xf08`) | 3756 (`0xeac`) | 3532 (`0xdcc`) | 3736 (`0xe98`) | Formatting strings, test names, diagnostics tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | Kernel `DIAGNOSTICS` block with nonzero initial values; overflow and priority images each add a nonzero-initialized atomic. |
| `.bss` | 1312 (`0x520`) | 9528 (`0x2538`) | 9520 (`0x2530`) | 9540 (`0x2544`) | 9500 (`0x251c`) | 17768 (`0x4568`) | Platform/firmware statics and runtime idle stack; preemptive images include static 4 KiB task stacks (two in yield/slice/sleep/overflow, four in priority). |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |

### Image totals

| Metric | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Flat binary (`.bin`, inspection only) | 22444 bytes (`0x57ac`) | 19480 bytes (`0x4c18`) | 19868 bytes (`0x4d9c`) | 19412 bytes (`0x4bd4`) | 18684 bytes (`0x48fc`) | 19996 bytes (`0x4e1c`) |
| ELF on disk (`.elf`) | 617116 bytes | 560752 bytes | 563372 bytes | 565056 bytes | 557400 bytes | 572736 bytes |
| `llvm-size -B` `text` | 22336 | 19372 | 19760 | 19304 | 18572 | 19884 |
| `llvm-size -B` `data` | 108 | 108 | 108 | 108 | 112 | 112 |
| `llvm-size -B` `bss` | 1312 | 9528 | 9520 | 9540 | 9500 | 17768 |
| `llvm-size -B` `dec` | 23756 | 29008 | 29388 | 28952 | 28184 | 37764 |
| Code region used of 4194304 bytes | 0.535% | 0.464% | 0.474% | 0.463% | 0.445% | 0.477% |
| Code region free | 4171860 bytes | 4174824 bytes | 4174436 bytes | 4174892 bytes | 4175620 bytes | 4174308 bytes |
| Static RAM (`.data` + `.bss` + `.uninit`) | 1420 bytes | 9636 bytes | 9628 bytes | 9648 bytes | 9612 bytes | 17880 bytes |
| RAM free before stack (of 4194304) | 4192884 bytes | 4184668 bytes | 4184676 bytes | 4184656 bytes | 4184692 bytes | 4176424 bytes |

Section addresses (VMA; `.data` also shows its load address in the code
region):

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4640` | `0x2000_0000` / `0x0000_5740` | `0x2000_0070` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3d30` | `0x2000_0000` / `0x0000_4bac` | `0x2000_0070` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3e28` | `0x2000_0000` / `0x0000_4d30` | `0x2000_0070` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3cbc` | `0x2000_0000` / `0x0000_4b68` | `0x2000_0070` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3ac0` | `0x2000_0000` / `0x0000_488c` | `0x2000_0070` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f14` | `0x2000_0000` / `0x0000_4dac` | `0x2000_0070` |

Notes:

- QEMU loads the ELF directly via `-kernel`; the flat `.bin` files are produced
  only for size and structural verification and are not used to run QEMU.
- The 108-byte `.data` is the kernel `DIAGNOSTICS` block (112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority` because each adds a
  nonzero-initialized atomic: `EXPECTED_TASK_ID` and `IDLE_BEFORE_HIGH_WAKE`,
  respectively). It has nonzero initial values (`u32::MAX` "no task" sentinels
  and `u8::MAX` task-state slots), so it is initialized data rather than
  `.bss`; `cortex-m-rt` copies its load image from the code region to
  `0x2000_0000` before `main`.
- In `qemu-m3`, `.bss` includes the scenario-active flag, Timer0 self-test
  counters/flag, SysTick tick counter, fault hook pointers, the `IrqSignal<8>`
  mailbox, and the preemptive runtime cell with its stack bounds, priority
  array, and 1 KiB built-in idle stack.
- In the preemptive images, `.bss` additionally holds the static task stacks
  (8192 bytes for two tasks; 16384 bytes for the four tasks in
  `qemu-preempt-priority`), the 1 KiB idle stack, and small atomic
  scenario/progress state (wake/delta tables, error masks, canary address,
  completion flags).
- Static RAM does not include the `qemu-m3` scenario task values, executor
  table, or stack frames in `main`; they live on the main stack.
- `qemu-m3.bin` is 22444 bytes: 192-byte vector table + 17792-byte `.text` +
  4352-byte `.rodata` + 108-byte `.data` load image. The preemptive image sizes
  follow the same sum.
- The ELFs are dominated by DWARF debug information from `debug = true` and
  symbol tables; they should not be compared with the code region capacity.
- There is no heap and no allocator.

## Current SHA-256 (flat binary)

| File | SHA-256 |
| --- | --- |
| `qemu-m3.bin` | `4a765f9213a4e5dc2a41949fd6f06bc45cd9836b9126b490e7fd31b427b2daa8` |
| `qemu-preempt-yield.bin` | `edcbd4e82725fb22fa2d8dd5597bddcd07e58b41241c6e2e8ea7ef40f9ba47ff` |
| `qemu-preempt-slice.bin` | `e660628257a3c9169973d2bb59815952da61f3a8ea11d5623cc098f353713fff` |
| `qemu-preempt-sleep.bin` | `53b8d009a6ca7e514979752ec42a952edfcd1456d0c10d8067108be7e5cd1882` |
| `qemu-preempt-overflow.bin` | `272111c1dd5bcf888996d0f4c01e5863b1d8d243ed236c2581fd45b42a7472e9` |
| `qemu-preempt-priority.bin` | `53e49704f6d3213d21ed006a04f16419be64877e430f480f86a815ba167f2c99` |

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

`qemu-preempt-priority` uses the same 1 ms tick. Tick-driven switching is
enabled when LOW (priority 0) begins busy-looping; HIGH sleeps for 4 ticks, so
its measured wake delta is required to be `4..=7` ticks (4 requested plus up to
3 ticks of tolerance). After HIGH wakes it sleeps 5 ticks and LOW sleeps 3
ticks, so LOW wakes first and HIGH second while the idle task runs `WFI` in
between. The scenario's 300-tick watchdog is nominal virtual time. These are
expected virtual-time behaviors, not measurements.

## Planned benchmark work (not started)

After QEMU verification, the intended measurements are:

- SysTick interrupt entry/exit latency and worst-case handler duration.
- `PendSV` context-switch cycle count and round-trip latency.
- Executor pass overhead, idle wake-up latency, and notification latency.
- Flash and static RAM size per firmware image.
- Main-stack, idle-stack, and per-task stack high-water marks for all six
  images.

None of these runtime results exist yet.
