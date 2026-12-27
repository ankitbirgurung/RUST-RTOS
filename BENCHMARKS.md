# NANO-RX Size and Performance Measurements (v0.1.0)

## Measurement environment

| Item | Value |
| --- | --- |
| Host | Windows, x86_64-pc-windows-msvc |
| Rust | `rustc 1.101.0 (4fe83d837 2026-12-22)` |
| Cargo | `cargo 1.101.0 (6b5fa4792 2026-12-16)` |
| LLVM tools | LLVM 23.1.8 (from the Rust `llvm-tools-preview` component) |
| Arm GNU Toolchain | 16.2.Rel1 (`arm-none-eabi-gcc 16.2.1 20261201`) |
| Target | `thumbv7em-none-eabihf` |
| Profile | `release` with `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `debug = true` |
| Measurement date | 2026-12-27 |

**No QEMU run was performed for v0.1.0 in this environment.** All numbers
below are static image measurements made on the host. Runtime timing figures
are nominal calculations, not observations. The user reported that an external
QEMU 8.2.2 run on commit `d4fe6db` (the prior stage) passed all ten exit-based
images then present (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and
`qemu-capi`) three runs each. That run predates the v0.1.0 kernel CPU
accounting, product shell, demo, reboot, and shutdown changes. The current
v0.1.0 images are **NOT RUN** here or externally. In particular, the per-task
CPU ticks/percentages and fill-pattern stack peaks that `nano-rx` `tasks`
prints have not been observed here.

## Method

`tools/build.ps1` builds the eleven QEMU firmware images and writes an ELF and a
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
   `qemu-preempt-queue.elf`, `qemu-preempt-isr-sleep.elf`, `nano-rx.elf`,
   and `qemu-capi.elf`.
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

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `nano-rx` | `qemu-capi` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17984 (`0x4640`) | 16124 (`0x3efc`) | 16336 (`0x3fd0`) | 15984 (`0x3e70`) | 15524 (`0x3ca4`) | 16568 (`0x40b8`) | 17524 (`0x4474`) | 17384 (`0x43e8`) | 16460 (`0x404c`) | 22076 (`0x563c`) | 19724 (`0x4d0c`) | Reset/boot, kernel, architecture, MPS2 platform, scenario/probe/shell code; `nano-rx` adds CPU reporting, the producer/consumer demo, reboot, and shutdown; `qemu-capi` adds the C ABI and C demo object. |
| `.rodata` | 4368 (`0x1110`) | 3860 (`0xf14`) | 4000 (`0xfa0`) | 3908 (`0xf44`) | 3684 (`0xe64`) | 3888 (`0xf30`) | 3852 (`0xf0c`) | 3836 (`0xefc`) | 3812 (`0xee4`) | 4712 (`0x1268`) | 3644 (`0xe3c`) | Formatting strings, test names, diagnostics tables, shell help/command text, C expected values. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | 124 (`0x7c`) | 108 (`0x6c`) | 108 (`0x6c`) | 116 (`0x74`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS` block with nonzero initial values; overflow, priority, and mutex images add nonzero-initialized atomics; `nano-rx` adds the 8-byte `DEMO_LOCK` mutex. |
| `.bss` | 1432 (`0x598`) | 9648 (`0x25b0`) | 9640 (`0x25a8`) | 9660 (`0x25bc`) | 9620 (`0x2594`) | 17888 (`0x45e0`) | 13796 (`0x35e4`) | 9688 (`0x25d8`) | 9652 (`0x25b4`) | 22264 (`0x56f8`) | 10528 (`0x2920`) | Platform/firmware statics and runtime idle stack; preemptive images include static 4 KiB task stacks (two in yield/slice/sleep/overflow/queue/isr-sleep, four in priority, three in mutex, five in `nano-rx`); `nano-rx` adds the 64-entry RX queue, 8-entry demo queue, shell state, and demo state; `qemu-capi` adds two 4 KiB C task stacks, two 80-word stacks (minimum-stack task and validation), probe bytes, and C objects/flags. |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |

### Image totals

| Metric | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `nano-rx` | `qemu-capi` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Flat binary (`.bin`, inspection only) | 22652 bytes (`0x587c`) | 20284 bytes (`0x4f3c`) | 20636 bytes (`0x509c`) | 20192 bytes (`0x4ee0`) | 19512 bytes (`0x4c38`) | 20760 bytes (`0x5118`) | 21692 bytes (`0x54bc`) | 21520 bytes (`0x5410`) | 20572 bytes (`0x505c`) | 27096 bytes (`0x69d8`) | 23668 bytes (`0x5c74`) |
| ELF on disk (`.elf`) | 628160 bytes | 580384 bytes | 582764 bytes | 584900 bytes | 576852 bytes | 592144 bytes | 547440 bytes | 623312 bytes | 608272 bytes | 717668 bytes | 638140 bytes |
| `llvm-size -B` `text` | 22544 | 20176 | 20528 | 20084 | 19400 | 20648 | 21568 | 21412 | 20464 | 26980 | 23560 |
| `llvm-size -B` `data` | 108 | 108 | 108 | 108 | 112 | 112 | 124 | 108 | 108 | 116 | 108 |
| `llvm-size -B` `bss` | 1432 | 9648 | 9640 | 9660 | 9620 | 17888 | 13796 | 9688 | 9652 | 22264 | 10528 |
| `llvm-size -B` `dec` | 24084 | 29932 | 30276 | 29852 | 29132 | 38648 | 35488 | 31208 | 30224 | 49360 | 34196 |
| Code region used of 4194304 bytes | 0.540% | 0.484% | 0.492% | 0.481% | 0.465% | 0.495% | 0.517% | 0.513% | 0.490% | 0.646% | 0.564% |
| Code region free | 4171652 bytes | 4174020 bytes | 4173668 bytes | 4174112 bytes | 4174792 bytes | 4173544 bytes | 4172612 bytes | 4172784 bytes | 4173732 bytes | 4167208 bytes | 4170636 bytes |
| Static RAM (`.data` + `.bss` + `.uninit`) | 1540 bytes | 9756 bytes | 9748 bytes | 9768 bytes | 9732 bytes | 18000 bytes | 13920 bytes | 9796 bytes | 9760 bytes | 22380 bytes | 10636 bytes |
| RAM free before stack (of 4194304) | 4192764 bytes | 4184548 bytes | 4184556 bytes | 4184536 bytes | 4184572 bytes | 4176304 bytes | 4180384 bytes | 4184508 bytes | 4184544 bytes | 4171924 bytes | 4183668 bytes |

Section addresses (VMA; `.data` also shows its load address in the code
region):

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4700` | `0x2000_0000` / `0x0000_5810` | `0x2000_0070` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3fbc` | `0x2000_0000` / `0x0000_4ed0` | `0x2000_0070` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4090` | `0x2000_0000` / `0x0000_5030` | `0x2000_0070` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f30` | `0x2000_0000` / `0x0000_4e74` | `0x2000_0070` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3d64` | `0x2000_0000` / `0x0000_4bc8` | `0x2000_0070` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4178` | `0x2000_0000` / `0x0000_50a8` | `0x2000_0070` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4534` | `0x2000_0000` / `0x0000_5440` | `0x2000_0080` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00c0` | `0x0000_44a8` | `0x2000_0000` / `0x0000_53a4` | `0x2000_0070` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_410c` | `0x2000_0000` / `0x0000_4ff0` | `0x2000_0070` |
| `nano-rx` | `0x0000_0000` | `0x0000_00c0` | `0x0000_56fc` | `0x2000_0000` / `0x0000_6964` | `0x2000_0078` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4dcc` | `0x2000_0000` / `0x0000_5c08` | `0x2000_0070` |

Notes:

- QEMU loads the ELF directly via `-kernel`; the flat `.bin` files are produced
  only for size and structural verification and are not used to run QEMU.
- The 108-byte `.data` is the kernel `DIAGNOSTICS` block (112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority`, 124 bytes in
  `qemu-preempt-mutex`, because each adds nonzero-initialized atomics:
  `EXPECTED_TASK_ID`, `IDLE_BEFORE_HIGH_WAKE`, and the mutex image's
  scenario/error flags, respectively; 116 bytes in `nano-rx`, which adds the
  8-byte `DEMO_LOCK` mutex). It has nonzero initial values (`u32::MAX`
  "no task" sentinels and `u8::MAX` task-state slots), so it is initialized data
  rather than `.bss`; `cortex-m-rt` copies its load image from the code region
  to `0x2000_0000` before `main`. `qemu-capi` and the remaining images keep the
  108-byte default.
- In `qemu-m3`, `.bss` includes the scenario-active flag, Timer0 self-test
  counters/flag, SysTick tick counter, fault hook pointers, the `IrqSignal<8>`
  mailbox, and the preemptive runtime cell with its stack bounds, task snapshot
  table (including per-task CPU ticks), priority array, and 1 KiB built-in idle
  stack.
- In the preemptive images, `.bss` additionally holds the static task stacks
  (8192 bytes for two tasks; 16384 bytes for the four tasks in
  `qemu-preempt-priority`; 12288 bytes for the three tasks in
  `qemu-preempt-mutex`; 20480 bytes for the five tasks in `nano-rx`), the 1 KiB
  idle stack, and small atomic scenario/progress state (wake/delta tables,
  error masks, canary address, completion flags, and the queue images' message
  queues). `nano-rx` also stores `uart_rx`'s `Queue<64>`, the 8-entry demo
  queue, RX loss counters, and shell/demo state in `.bss`. `qemu-capi` stores
  two static 4 KiB C task stacks (8192 bytes), two 80-word stacks (640 bytes
  total: the minimum-stack task and the validation stack), a 64-byte probe
  buffer, C mutex/queue objects, and scenario flags in `.bss`; there is no heap
  or C runtime allocation.
- Static RAM does not include the `qemu-m3` scenario task values, executor
  table, or stack frames in `main`; they live on the main stack.
- `qemu-m3.bin` is 22652 bytes: 192-byte vector table + 17984-byte `.text` +
  4368-byte `.rodata` + 108-byte `.data` load image. The preemptive images,
  including `nano-rx` (27096 = 192 + 22076 + 4712 + 116) and `qemu-capi`
  (23668 = 192 + 19724 + 3644 + 108), follow the same sum.
- The ELFs are dominated by DWARF debug information from `debug = true` and
  symbol tables; they should not be compared with the code region capacity.
- There is no heap and no allocator.

## Current SHA-256 (flat binary)

| File | SHA-256 |
| --- | --- |
| `qemu-m3.bin` | `f29adaa559959877346f417b6b54bdf1d666c1d5ed5735528925e792470043f2` |
| `qemu-preempt-yield.bin` | `ba9b7aa347f39a77c9160cd16342210c70c17b5de0c6615ec7211ce2bf946b65` |
| `qemu-preempt-slice.bin` | `45031b1147cd2d98950d9dd152f1b6a2c0dd4c6bef1be4027aea2d58ca6dab0d` |
| `qemu-preempt-sleep.bin` | `ca4a61b5f440d91c857053609f48db11fda2398538a53dde6950f09c393844fe` |
| `qemu-preempt-overflow.bin` | `2019b7c26c3955726f2e1491e92841940d1f9e0da64fc01ce04206ddefa0f920` |
| `qemu-preempt-priority.bin` | `4eb506612d92f6f96874fade4df176c4993bd9c800242e88d83402b3b482f79f` |
| `qemu-preempt-mutex.bin` | `51a5036fa684dfb12eeaaec78584d8399d00419d0c8e857380d71ed85e6cf0fa` |
| `qemu-preempt-queue.bin` | `ee0b3c0b46fd9f1fcc1e133697299548a0e3981d13c6fd7d6033f1c8d29376ae` |
| `qemu-preempt-isr-sleep.bin` | `4be744b148bf83a02aa05cd00fb07b5f7ddc436e11167a3267a4105c425255b4` |
| `nano-rx.bin` | `4a1aaea9261f6b0ab169afab9e14ec9850a43a547b1622821495d771f8d07c2b` |
| `qemu-capi.bin` | `79cf56a8298acc4de67f2fa5afa669a8ba21e16ecc9b341055f74d06a0aaae93` |

The hashes identify the binaries built for this report; they will change
whenever source, linker inputs, or toolchain versions change. QEMU runs the
`.elf` files, not these `.bin` files.

## Timing and runtime behavior

**No runtime benchmark has been executed.** In particular:

- No UART output, shell transcript, scheduler timing, context-switch timing,
  or interrupt timing has been observed in QEMU or on hardware for these
  images.
- No cycle count has been measured.
- No interrupt latency, scheduler overhead, context-switch cost, idle wake-up
  latency, or runtime stack high-water mark has been measured. The
  `nano-rx` `tasks` command is designed to report fill-pattern peak stack
  use, but no QEMU run has produced such output here.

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

`qemu-capi` uses the same 1 ms tick. The C demo (compiled with the Arm GNU
Toolchain for Cortex-M4 hard-float) first checks that `nano_rx_yield` and
`nano_rx_sleep` return `INVALID_TASK` before `nano_rx_start` (both with an
empty task table and after tasks exist). It then creates LOW (priority 1) and
HIGH (priority 3) tasks on static 4 KiB C stacks plus MIN (priority 0) on an
80-word minimum stack through the public C ABI. MIN stores a flag and spins in
a loop with no stack frame, so periodic SysTick/PendSV switches exercise the
minimum-stack save/restore. HIGH sleeps 2 ticks, blocks on a mutex held by LOW
while LOW sleeps 4 ticks, then yields and receives 11 queue messages; LOW
fills an 8-entry queue, triggers Timer0 for interrupt-context and full-queue
`send_from_isr` checks, blocks sending `100`, and triggers a final Timer0
`send_from_isr(0x5A)` that wakes HIGH. The Rust harness runs the boot
self-tests and Timer0 setup, checks the ABI version, requires MIN's flag to be
set, and requires zero kernel errors before printing `QEMU-CAPI RESULT: PASS`.
A 300-tick SysTick watchdog fails a hang. These are expected virtual-time
behaviors, not measurements; the image has not been executed here.

`nano-rx` uses the same 1 ms tick. The shell task (priority 3) blocks on the
64-entry UART RX queue; the heartbeat task (priority 2) sleeps 250 ticks, the
worker task (priority 1) sleeps 40 ticks, and the demo producer/consumer tasks
(priority 2) sleep 20 ticks while stopped and pace consumption at 2 ticks while
running. CPU ticks are attributed at each `PendSV` switch to the outgoing task
or idle; `tasks` reports each task's ticks and share plus idle, so the
heartbeat/worker/demo tasks and idle should all show nonzero counts after a
short run. Echo stops once the 64-byte line buffer is full; excess printable
bytes are counted but not echoed, and backspace discards excess bytes before
erasing visible text. The automated serial test runs QEMU with
`-icount shift=0,sleep=off`, paces input bytes 2 ms apart, waits for each
reply, checks demo progress, `reboot` back to a working prompt, and `shutdown`
exiting QEMU with status 0 (within the overall 30 s timeout). The interactive
`tools/run_shell.ps1` helper does not pass `-icount`. These are expected
behaviors, not measurements; the serial transcript has not been observed here.

## Planned benchmark work (not started)

After QEMU verification, the intended measurements are:

- SysTick interrupt entry/exit latency and worst-case handler duration.
- `PendSV` context-switch cycle count and round-trip latency.
- Executor pass overhead, idle wake-up latency, and notification latency.
- Per-image feature-level code-size breakdown (total flash and static RAM are
  already recorded above).
- Main-stack, idle-stack, and per-task stack high-water marks for all eleven
  images, including the `nano-rx` `tasks` output.

None of these runtime results exist yet.
