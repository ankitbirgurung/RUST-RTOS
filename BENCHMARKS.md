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
(see [README.md](README.md)); `qemu-preempt-overflow` and images changed
afterward have not been run here or externally.

## Method

`tools/build.ps1` builds the five QEMU firmware images and writes an ELF and a
flat `.bin` for each to `target/firmware/`:

1. Builds all binaries in the firmware package:

   ```powershell
   cargo build --release --locked --target thumbv7em-none-eabihf `
     -p qemu-m3 --features firmware --bins
   ```

2. Clears `target/firmware/` and copies each ELF there as
   `qemu-m3.elf`, `qemu-preempt-yield.elf`, `qemu-preempt-slice.elf`,
   `qemu-preempt-sleep.elf`, and `qemu-preempt-overflow.elf`.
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

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17608 (`0x44c8`) | 15336 (`0x3be8`) | 15680 (`0x3ce0`) | 15220 (`0x3b74`) | 14716 (`0x397c`) | Reset/boot, kernel, architecture, MPS2 platform, scenario/probe code. |
| `.rodata` | 4336 (`0x10f0`) | 3692 (`0xe6c`) | 3832 (`0xef8`) | 3740 (`0xe9c`) | 3516 (`0xdbc`) | Formatting strings, test names, diagnostics tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | Kernel `DIAGNOSTICS` block with nonzero initial values; overflow image also has a nonzero-initialized expected-task atomic. |
| `.bss` | 1304 (`0x518`) | 9520 (`0x2530`) | 9512 (`0x2528`) | 9532 (`0x253c`) | 9492 (`0x2514`) | Platform/firmware statics and runtime idle stack; preemptive images include two static 4 KiB task stacks (8192 bytes). |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |

### Image totals

| Metric | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` |
| --- | ---: | ---: | ---: | ---: | ---: |
| Flat binary (`.bin`, inspection only) | 22244 bytes (`0x56e4`) | 19328 bytes (`0x4b80`) | 19716 bytes (`0x4d04`) | 19260 bytes (`0x4b3c`) | 18536 bytes (`0x4868`) |
| ELF on disk (`.elf`) | 613060 bytes | 557824 bytes | 560448 bytes | 562128 bytes | 554472 bytes |
| `llvm-size -B` `text` | 22136 | 19220 | 19608 | 19152 | 18424 |
| `llvm-size -B` `data` | 108 | 108 | 108 | 108 | 112 |
| `llvm-size -B` `bss` | 1304 | 9520 | 9512 | 9532 | 9492 |
| `llvm-size -B` `dec` | 23548 | 28848 | 29228 | 28792 | 28028 |
| Code region used of 4194304 bytes | 0.530% | 0.461% | 0.470% | 0.459% | 0.442% |
| Code region free | 4172060 bytes | 4174976 bytes | 4174588 bytes | 4175044 bytes | 4175768 bytes |
| Static RAM (`.data` + `.bss` + `.uninit`) | 1412 bytes | 9628 bytes | 9620 bytes | 9640 bytes | 9604 bytes |
| RAM free before stack (of 4194304) | 4192892 bytes | 4184676 bytes | 4184684 bytes | 4184664 bytes | 4184700 bytes |

Section addresses (VMA; `.data` also shows its load address in the code
region):

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4588` | `0x2000_0000` / `0x0000_5678` | `0x2000_0070` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3ca8` | `0x2000_0000` / `0x0000_4b14` | `0x2000_0070` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3da0` | `0x2000_0000` / `0x0000_4c98` | `0x2000_0070` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3c34` | `0x2000_0000` / `0x0000_4ad0` | `0x2000_0070` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3a3c` | `0x2000_0000` / `0x0000_47f8` | `0x2000_0070` |

Notes:

- QEMU loads the ELF directly via `-kernel`; the flat `.bin` files are produced
  only for size and structural verification and are not used to run QEMU.
- The 108-byte `.data` is the kernel `DIAGNOSTICS` block (112 bytes in
  `qemu-preempt-overflow` because `EXPECTED_TASK_ID` has a nonzero initial
  value). It has nonzero initial values (`u32::MAX` "no task" sentinels and
  `u8::MAX` task-state slots), so it is initialized data rather than `.bss`;
  `cortex-m-rt` copies its load image from the code region to `0x2000_0000`
  before `main`.
- In `qemu-m3`, `.bss` includes the scenario-active flag, Timer0 self-test
  counters/flag, SysTick tick counter, fault hook pointers, the `IrqSignal<8>`
  mailbox, and the preemptive runtime cell with its stack bounds and 1 KiB
  built-in idle stack.
- In the preemptive images, `.bss` additionally holds the two 8192 bytes of
  static task stacks, the 1 KiB idle stack, and small atomic scenario/progress
  state (wake/delta tables, error masks, canary address, completion flags).
- Static RAM does not include the `qemu-m3` scenario task values, executor
  table, or stack frames in `main`; they live on the main stack.
- `qemu-m3.bin` is 22244 bytes: 192-byte vector table + 17608-byte `.text` +
  4336-byte `.rodata` + 108-byte `.data` load image. The preemptive image sizes
  follow the same sum.
- The ELFs are dominated by DWARF debug information from `debug = true` and
  symbol tables; they should not be compared with the code region capacity.
- There is no heap and no allocator.

## Current SHA-256 (flat binary)

| File | SHA-256 |
| --- | --- |
| `qemu-m3.bin` | `acc4cd1ce20cf128495342cce5183d1e1fbed7471bfb93ccddc59bfc23c95a70` |
| `qemu-preempt-yield.bin` | `7201d32179fa39941e83291f46616597ac32a87c3be0cf5eabea13e27f8a9b8e` |
| `qemu-preempt-slice.bin` | `38b93bc0ea8c78d2e4d9e894fcb7e31be46bfae48c0ed67fe80e5c3b380f254c` |
| `qemu-preempt-sleep.bin` | `e39b42b4e870d31e66e234ab08bf574dfa2a91b3af530f0a4d359496ad44c2ee` |
| `qemu-preempt-overflow.bin` | `b2bede898445389f0ea1c7ada68adf65ad10e735f85b4f3b221b236cbfd3a46e` |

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
- Main-stack, idle-stack, and per-task stack high-water marks for all five
  images.

None of these runtime results exist yet.
