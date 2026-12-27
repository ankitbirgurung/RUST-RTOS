# NANO-RX Size and Performance Measurements (Milestone 5)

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
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`,
`qemu-shell`, and images changed afterward have not been run here or
externally. In particular, the per-task fill-pattern stack peaks that
`qemu-shell` `tasks` prints have not been observed here.

## Method

`tools/build.ps1` builds the ten QEMU firmware images and writes an ELF and a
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
   `qemu-preempt-queue.elf`, `qemu-preempt-isr-sleep.elf`, and
   `qemu-shell.elf`.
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

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `qemu-shell` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17848 (`0x45b8`) | 15868 (`0x3dfc`) | 16080 (`0x3ed0`) | 15728 (`0x3d70`) | 15260 (`0x3b9c`) | 16312 (`0x3fb8`) | 17268 (`0x4374`) | 17128 (`0x42e8`) | 16204 (`0x3f4c`) | 17684 (`0x4514`) | Reset/boot, kernel, architecture, MPS2 platform, scenario/probe/shell code. |
| `.rodata` | 4368 (`0x1110`) | 3724 (`0xe8c`) | 3864 (`0xf18`) | 3772 (`0xebc`) | 3548 (`0xddc`) | 3752 (`0xea8`) | 3716 (`0xe84`) | 3700 (`0xe74`) | 3676 (`0xe5c`) | 4176 (`0x1050`) | Formatting strings, test names, diagnostics tables, shell help/command text. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | 124 (`0x7c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS` block with nonzero initial values; overflow, priority, and mutex images add nonzero-initialized atomics. |
| `.bss` | 1392 (`0x570`) | 9608 (`0x2588`) | 9600 (`0x2580`) | 9620 (`0x2594`) | 9580 (`0x256c`) | 17848 (`0x45b8`) | 13756 (`0x35bc`) | 9648 (`0x25b0`) | 9612 (`0x258c`) | 13968 (`0x3690`) | Platform/firmware statics and runtime idle stack; preemptive images include static 4 KiB task stacks (two in yield/slice/sleep/overflow/queue/isr-sleep, four in priority, three in mutex and shell); `qemu-shell` adds the 64-entry RX queue and shell state. |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |

### Image totals

| Metric | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `qemu-shell` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Flat binary (`.bin`, inspection only) | 22516 bytes (`0x57f4`) | 19892 bytes (`0x4db4`) | 20244 bytes (`0x4f14`) | 19800 bytes (`0x4d58`) | 19112 bytes (`0x4aa8`) | 20368 bytes (`0x4f90`) | 21300 bytes (`0x5334`) | 21128 bytes (`0x5288`) | 20180 bytes (`0x4ed4`) | 22160 bytes (`0x5690`) |
| ELF on disk (`.elf`) | 622844 bytes | 572680 bytes | 575072 bytes | 577192 bytes | 569320 bytes | 584464 bytes | 539716 bytes | 615580 bytes | 600572 bytes | 645056 bytes |
| `llvm-size -B` `text` | 22408 | 19784 | 20136 | 19692 | 19000 | 20256 | 21176 | 21020 | 20072 | 22052 |
| `llvm-size -B` `data` | 108 | 108 | 108 | 108 | 112 | 112 | 124 | 108 | 108 | 108 |
| `llvm-size -B` `bss` | 1392 | 9608 | 9600 | 9620 | 9580 | 17848 | 13756 | 9648 | 9612 | 13968 |
| `llvm-size -B` `dec` | 23908 | 29500 | 29844 | 29420 | 28692 | 38216 | 35056 | 30776 | 29792 | 36128 |
| Code region used of 4194304 bytes | 0.537% | 0.474% | 0.483% | 0.472% | 0.456% | 0.486% | 0.508% | 0.504% | 0.481% | 0.528% |
| Code region free | 4171788 bytes | 4174412 bytes | 4174060 bytes | 4174504 bytes | 4175192 bytes | 4173936 bytes | 4173004 bytes | 4173176 bytes | 4174124 bytes | 4172144 bytes |
| Static RAM (`.data` + `.bss` + `.uninit`) | 1500 bytes | 9716 bytes | 9708 bytes | 9728 bytes | 9692 bytes | 17960 bytes | 13880 bytes | 9756 bytes | 9720 bytes | 14076 bytes |
| RAM free before stack (of 4194304) | 4192804 bytes | 4184588 bytes | 4184596 bytes | 4184576 bytes | 4184612 bytes | 4176344 bytes | 4180424 bytes | 4184548 bytes | 4184584 bytes | 4180228 bytes |

Section addresses (VMA; `.data` also shows its load address in the code
region):

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4678` | `0x2000_0000` / `0x0000_5788` | `0x2000_0070` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3ebc` | `0x2000_0000` / `0x0000_4d48` | `0x2000_0070` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f90` | `0x2000_0000` / `0x0000_4ea8` | `0x2000_0070` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3e30` | `0x2000_0000` / `0x0000_4cec` | `0x2000_0070` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3c5c` | `0x2000_0000` / `0x0000_4a38` | `0x2000_0070` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4078` | `0x2000_0000` / `0x0000_4f20` | `0x2000_0070` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4434` | `0x2000_0000` / `0x0000_52b8` | `0x2000_0080` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00c0` | `0x0000_43a8` | `0x2000_0000` / `0x0000_521c` | `0x2000_0070` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_400c` | `0x2000_0000` / `0x0000_4e68` | `0x2000_0070` |
| `qemu-shell` | `0x0000_0000` | `0x0000_00c0` | `0x0000_45d4` | `0x2000_0000` / `0x0000_5624` | `0x2000_0070` |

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
  to `0x2000_0000` before `main`. `qemu-shell` keeps the 108-byte default.
- In `qemu-m3`, `.bss` includes the scenario-active flag, Timer0 self-test
  counters/flag, SysTick tick counter, fault hook pointers, the `IrqSignal<8>`
  mailbox, and the preemptive runtime cell with its stack bounds, task snapshot
  table, priority array, and 1 KiB built-in idle stack.
- In the preemptive images, `.bss` additionally holds the static task stacks
  (8192 bytes for two tasks; 16384 bytes for the four tasks in
  `qemu-preempt-priority`; 12288 bytes for the three tasks in
  `qemu-preempt-mutex` and `qemu-shell`), the 1 KiB idle stack, and small atomic
  scenario/progress state (wake/delta tables, error masks, canary address,
  completion flags, and the queue images' message queues). `qemu-shell` also
  stores `uart_rx`'s `Queue<64>` and RX loss counters in `.bss`.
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
| `qemu-m3.bin` | `5b7beac00617ce267db4540beb80c4dcf18b45b3ffdb75ca858b186fa22eabcb` |
| `qemu-preempt-yield.bin` | `08f1a33224fb7f63de88f938151cfd2c326aecbbd5c3f8f8b900568665eec147` |
| `qemu-preempt-slice.bin` | `fe26cb24e51c49219c5142fc2e934600f985dc9bae3f800ba5698e800cc069e4` |
| `qemu-preempt-sleep.bin` | `3ae3213e5ad87d39862c9f6176063cec23f1cbdec9c78386b56bd39d273bb624` |
| `qemu-preempt-overflow.bin` | `900a59695575d39d52f5c3f714bc99958da8316d403efa7e0558a6f82366a88e` |
| `qemu-preempt-priority.bin` | `c5ebab1dd25d5b14d6d6f1346b92b6fb87fd33164b37ea3c4e61e90bf325523d` |
| `qemu-preempt-mutex.bin` | `68145988b2277eeedd0f94f5dd8abc32655c17f11df73fd05b2291aadd31d8f4` |
| `qemu-preempt-queue.bin` | `04a784a9e7c6f1d1754d16f6b6861f50869a521a09f84f250ce444fbc9053719` |
| `qemu-preempt-isr-sleep.bin` | `1e9b35422e5f91fc45b20983355880026987069c46c34cabab619920ee537d64` |
| `qemu-shell.bin` | `d3ae3b0031af2ec2c64ec9f105d538279edbd4484d255256e3bca773e4230004` |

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
  `qemu-shell` `tasks` command is designed to report fill-pattern peak stack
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

`qemu-shell` uses the same 1 ms tick. The shell task (priority 3) blocks on the
64-entry UART RX queue; the heartbeat task (priority 2) sleeps 250 ticks and the
worker task (priority 1) sleeps 40 ticks, so they alternate between sleeping
and running while the shell waits. The automated serial test runs QEMU with
`-icount shift=0,sleep=off`, paces input bytes 2 ms apart, waits for each
reply, and terminates QEMU at the overall timeout (default 30 s) because the
shell has no exit command. The interactive `tools/run_shell.ps1` helper does
not pass `-icount`. These are expected behaviors, not measurements; the serial
transcript has not been observed here.

## Planned benchmark work (not started)

After QEMU verification, the intended measurements are:

- SysTick interrupt entry/exit latency and worst-case handler duration.
- `PendSV` context-switch cycle count and round-trip latency.
- Executor pass overhead, idle wake-up latency, and notification latency.
- Per-image feature-level code-size breakdown (total flash and static RAM are
  already recorded above).
- Main-stack, idle-stack, and per-task stack high-water marks for all ten
  images, including the `qemu-shell` `tasks` output.

None of these runtime results exist yet.
