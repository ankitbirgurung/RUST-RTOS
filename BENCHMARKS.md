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
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and
images changed afterward have not been run here or externally.

## Method

`tools/build.ps1` builds the nine QEMU firmware images and writes an ELF and a
flat `.bin` for each to `target/firmware/`:

1. Builds all binaries in the firmware package:

   ```powershell
   cargo build --release --locked --target thumbv7em-none-eabihf `
     -p qemu-m3 --features firmware --bins
   ```

2. Clears `target/firmware/` and copies each ELF there as
   `qemu-m3.elf`, `qemu-preempt-yield.elf`, `qemu-preempt-slice.elf`,
   `qemu-preempt-sleep.elf`, `qemu-preempt-overflow.elf`,
   `qemu-preempt-priority.elf`, `qemu-preempt-mutex.elf`,
   `qemu-preempt-queue.elf`, and `qemu-preempt-isr-sleep.elf`.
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

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17848 (`0x45b8`) | 15640 (`0x3d18`) | 15852 (`0x3dec`) | 15500 (`0x3c8c`) | 15032 (`0x3ab8`) | 16088 (`0x3ed8`) | 17040 (`0x4290`) | 16900 (`0x4204`) | 15976 (`0x3e68`) | Reset/boot, kernel, architecture, MPS2 platform, scenario/probe code. |
| `.rodata` | 4368 (`0x1110`) | 3724 (`0xe8c`) | 3864 (`0xf18`) | 3772 (`0xebc`) | 3548 (`0xddc`) | 3752 (`0xea8`) | 3716 (`0xe84`) | 3700 (`0xe74`) | 3676 (`0xe5c`) | Formatting strings, test names, diagnostics tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | 124 (`0x7c`) | 108 (`0x6c`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS` block with nonzero initial values; overflow, priority, and mutex images add nonzero-initialized atomics. |
| `.bss` | 1328 (`0x530`) | 9544 (`0x2548`) | 9536 (`0x2540`) | 9556 (`0x2554`) | 9516 (`0x252c`) | 17784 (`0x4578`) | 13692 (`0x357c`) | 9584 (`0x2570`) | 9548 (`0x254c`) | Platform/firmware statics and runtime idle stack; preemptive images include static 4 KiB task stacks (two in yield/slice/sleep/overflow/queue/isr-sleep, four in priority, three in mutex). |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |

### Image totals

| Metric | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Flat binary (`.bin`, inspection only) | 22516 bytes (`0x57f4`) | 19664 bytes (`0x4cd0`) | 20016 bytes (`0x4e30`) | 19572 bytes (`0x4c74`) | 18884 bytes (`0x49c4`) | 20144 bytes (`0x4eb0`) | 21072 bytes (`0x5250`) | 20900 bytes (`0x51a4`) | 19952 bytes (`0x4df0`) |
| ELF on disk (`.elf`) | 621628 bytes | 568804 bytes | 571196 bytes | 573316 bytes | 565440 bytes | 580564 bytes | 535788 bytes | 610728 bytes | 596252 bytes |
| `llvm-size -B` `text` | 22408 | 19556 | 19908 | 19464 | 18772 | 20032 | 20948 | 20792 | 19844 |
| `llvm-size -B` `data` | 108 | 108 | 108 | 108 | 112 | 112 | 124 | 108 | 108 |
| `llvm-size -B` `bss` | 1328 | 9544 | 9536 | 9556 | 9516 | 17784 | 13692 | 9584 | 9548 |
| `llvm-size -B` `dec` | 23844 | 29208 | 29552 | 29128 | 28400 | 37928 | 34764 | 30484 | 29500 |
| Code region used of 4194304 bytes | 0.537% | 0.469% | 0.477% | 0.467% | 0.450% | 0.480% | 0.502% | 0.498% | 0.476% |
| Code region free | 4171788 bytes | 4174640 bytes | 4174288 bytes | 4174732 bytes | 4175420 bytes | 4174160 bytes | 4173232 bytes | 4173404 bytes | 4174352 bytes |
| Static RAM (`.data` + `.bss` + `.uninit`) | 1436 bytes | 9652 bytes | 9644 bytes | 9664 bytes | 9628 bytes | 17896 bytes | 13816 bytes | 9692 bytes | 9656 bytes |
| RAM free before stack (of 4194304) | 4192868 bytes | 4184652 bytes | 4184660 bytes | 4184640 bytes | 4184676 bytes | 4176408 bytes | 4180488 bytes | 4184612 bytes | 4184648 bytes |

Section addresses (VMA; `.data` also shows its load address in the code
region):

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4678` | `0x2000_0000` / `0x0000_5788` | `0x2000_0070` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3dd8` | `0x2000_0000` / `0x0000_4c64` | `0x2000_0070` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3eac` | `0x2000_0000` / `0x0000_4dc4` | `0x2000_0070` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3d4c` | `0x2000_0000` / `0x0000_4c08` | `0x2000_0070` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3b78` | `0x2000_0000` / `0x0000_4954` | `0x2000_0070` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f98` | `0x2000_0000` / `0x0000_4e40` | `0x2000_0070` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4350` | `0x2000_0000` / `0x0000_51d4` | `0x2000_0080` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00c0` | `0x0000_42c4` | `0x2000_0000` / `0x0000_5138` | `0x2000_0070` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f28` | `0x2000_0000` / `0x0000_4d84` | `0x2000_0070` |

Notes:

- QEMU loads the ELF directly via `-kernel`; the flat `.bin` files are produced
  only for size and structural verification and are not used to run QEMU.
- The 108-byte `.data` is the kernel `DIAGNOSTICS` block (112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority`, 124 bytes in
  `qemu-preempt-mutex`, because each adds nonzero-initialized atomics:
  `EXPECTED_TASK_ID`, `IDLE_BEFORE_HIGH_WAKE`, and the mutex image's
  scenario/error flags, respectively). It has nonzero initial values (`u32::MAX`
  "no task" sentinels and `u8::MAX` task-state slots), so it is initialized data
  rather than `.bss`; `cortex-m-rt` copies its load image from the code region
  to `0x2000_0000` before `main`.
- In `qemu-m3`, `.bss` includes the scenario-active flag, Timer0 self-test
  counters/flag, SysTick tick counter, fault hook pointers, the `IrqSignal<8>`
  mailbox, and the preemptive runtime cell with its stack bounds, priority
  array, and 1 KiB built-in idle stack.
- In the preemptive images, `.bss` additionally holds the static task stacks
  (8192 bytes for two tasks; 16384 bytes for the four tasks in
  `qemu-preempt-priority`; 12288 bytes for the three tasks in
  `qemu-preempt-mutex`), the 1 KiB idle stack, and small atomic
  scenario/progress state (wake/delta tables, error masks, canary address,
  completion flags, and the queue images' message queues).
- Static RAM does not include the `qemu-m3` scenario task values, executor
  table, or stack frames in `main`; they live on the main stack.
- `qemu-m3.bin` is 22516 bytes: 192-byte vector table + 17848-byte `.text` +
  4368-byte `.rodata` + 108-byte `.data` load image. The preemptive image sizes
  follow the same sum.
- The ELFs are dominated by DWARF debug information from `debug = true` and
  symbol tables; they should not be compared with the code region capacity.
- There is no heap and no allocator.

## Current SHA-256 (flat binary)

| File | SHA-256 |
| --- | --- |
| `qemu-m3.bin` | `68007fe03ba5eadacc0f246a6f30a727163d82ca9de3d0faeaf45280445266db` |
| `qemu-preempt-yield.bin` | `e1192544d9fd218792b9fd0287473c4ea3498e3a0e82e77be197b565201a78cb` |
| `qemu-preempt-slice.bin` | `04249327a4227b6c4d0dadc8a95a6198a1d7ff0059241afe8b0b468306a0f448` |
| `qemu-preempt-sleep.bin` | `8892f3ff092d764d6f0bb5258b62cd5eca2b4a19eebac98c45274c58c356ee2a` |
| `qemu-preempt-overflow.bin` | `be8fe463b4c0e4f6735e58fb5aff7eac0b42c09fb67f1fcb779985dea47e2b62` |
| `qemu-preempt-priority.bin` | `b3151d21402b6fa3d396cc08ef73895e7e1a5586b9c571172ee408ac03e1d15c` |
| `qemu-preempt-mutex.bin` | `1f2ec6d3cebdd1254c18ca3c98c23eb9884b2d9a3e0a5cc949f502191934424e` |
| `qemu-preempt-queue.bin` | `59529b011c6e5097e5b8a76b8786edf4f648091fd48a5ab029c94bd79d2b1b11` |
| `qemu-preempt-isr-sleep.bin` | `e7c57f9e81d467e1c4ac6a2bbfe7379fee64a8121ea244063e5c0ffdae296f87` |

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

`qemu-preempt-slice` calls `preempt::on_tick(now)` on every SysTick tick, which
pends `PendSV` for a 1 ms virtual-time slice. Its two tasks each run 4 spin
probes of 3,000,000 loop iterations, so the image executes roughly 48 million
loop instructions in total; under the harness's `-icount shift=0` this is
expected to span well over 1 ms of virtual time and stay below the 300-tick
watchdog. These are expected virtual-time behaviors, not measurements; the
image has not been executed here.

`qemu-preempt-sleep` calls `preempt::on_tick(now)` every tick, which records the
tick and pends `PendSV`. Task A sleeps 5 then 3 ticks (nominal wake ticks 5 and
8); task B sleeps 9 then 2 ticks (nominal wake ticks 9 and 11). Each measured
delta is required to lie in `requested..=requested+3` ticks; the critical
section around reading the start tick and arming the sleep keeps the nominal
delta at exactly the requested tick count (plus at most one tick if SysTick
runs before `PendSV` applies the action). The watchdog fires at 300 ticks if
both tasks do not finish. While both tasks sleep, the runtime switches to the
built-in idle task (`WFI` loop); SysTick wakes it every tick so `PendSV` can
check for expired sleepers. These are expected virtual-time behaviors, not
measurements.

`qemu-preempt-priority` uses the same 1 ms tick. Every tick calls
`preempt::on_tick(now)`, which pends `PendSV` and lets a waking HIGH preempt
busy-looping LOW. HIGH sleeps for 4 ticks, so its measured wake delta is
required to be `4..=7` ticks (4 requested plus up to 3 ticks of tolerance).
After HIGH wakes it sleeps 5 ticks and LOW sleeps 3 ticks, so LOW wakes first
and HIGH second while the idle task runs `WFI` in between. The scenario's
300-tick watchdog is nominal virtual time. These are expected virtual-time
behaviors, not measurements.

`qemu-preempt-mutex` uses the same 1 ms tick. HIGH sleeps 4 ticks, MID sleeps 2
ticks, and LOW holds the mutex until HIGH blocks on it. Once HIGH blocks,
priority inheritance makes LOW runnable at HIGH's priority, so LOW unlocks and
hands the mutex to HIGH before MID can run. The image's 300-tick watchdog is
nominal virtual time. These are expected virtual-time behaviors, not
measurements.

`qemu-preempt-queue` uses the same 1 ms tick. HIGH blocks on an empty 2-message
queue, LOW sends and wakes it, and HIGH sleeps 3 ticks while LOW fills the
queue. A Timer0 interrupt (pended from LOW and taken through the NVIC) performs
a non-blocking send to the full queue and must get `Full` without blocking;
LOW then blocks sending until HIGH wakes and dequeues. A second Timer0 send
wakes HIGH with the final message. The image's 300-tick watchdog is nominal
virtual time. These are expected virtual-time behaviors, not measurements.

`qemu-preempt-isr-sleep` uses the same 1 ms tick. HIGH blocks on an empty
1-message queue. LOW records `sleep(50)` and pends Timer0 in one critical
section; the Timer0 handler's `send_from_isr` wakes HIGH but must only set
`PendSV` pending, leaving the recorded sleep action intact. LOW must resume at
least 50 ticks after it went to sleep, while HIGH receives the message and then
blocks again and the idle task runs `WFI`. The 300-tick watchdog is nominal
virtual time. Before the `try_send` fix, the handler overwrote the pending
sleep with `Yield`, so LOW resumed immediately with a delta below 50 and the
image failed; after the fix it passes. These are expected virtual-time
behaviors, not measurements.

## Planned benchmark work (not started)

After QEMU verification, the intended measurements are:

- SysTick interrupt entry/exit latency and worst-case handler duration.
- `PendSV` context-switch cycle count and round-trip latency.
- Executor pass overhead, idle wake-up latency, and notification latency.
- Flash and static RAM size per firmware image.
- Main-stack, idle-stack, and per-task stack high-water marks for all nine
  images.

None of these runtime results exist yet.
