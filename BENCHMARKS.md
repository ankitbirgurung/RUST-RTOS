# NANO-RX Size and Performance Measurements (v0.2.0)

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

**No QEMU run was performed for v0.2.0 in this environment.** All numbers
below are static image measurements made on the host. Runtime timing figures
are nominal calculations, not observations. The user reported that an external
QEMU 8.2.2 run on commit `d4fe6db` (the prior stage) passed all ten exit-based
images then present (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and
`qemu-capi`) three runs each. That run predates v0.1.0 and v0.2.0, including
the BASEPRI interrupt-priority model, the ABI v2/v3/v4 urgent-context error, and the
new `qemu-irq-priority` image; the stage 2 async executor (`qemu-async-exec`)
is newer still. The current v0.2.0 images are **NOT RUN** here or externally. In particular, the per-task CPU ticks/percentages and
fill-pattern stack peaks that `nano-rx` `tasks` prints have not been observed
here, and no interrupt-latency or real-time figure is claimed from QEMU.

## Method

`tools/build.ps1` builds the eighteen QEMU firmware images and writes an ELF
and a flat `.bin` for each to `target/firmware/`:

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
   `qemu-capi.elf`, `qemu-irq-priority.elf`, `qemu-async-exec.elf`,
   `qemu-events-timeouts.elf`, `qemu-timers-exit.elf`,
   `qemu-mpu-guard.elf`, `qemu-watchdog.elf`, and `robot_motor.elf`.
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

## Flash and RAM before / after v0.2.0

The v0.2.0 changes add the explicit interrupt-priority model (`BASEPRI`
critical sections, urgent-context checks in Rust and C, ABI v2/v3/v4), the
kernel-aware `uart::with_console` masking, Timer1 support, the
`qemu-irq-priority` image, the no-heap async executor (`kernel::async_exec`,
the Cortex-M static waker, the async wake channel, and `qemu-async-exec`).
Flash grew on existing images because the kernel, architecture, platform, and
C ABI code grew; static RAM is unchanged except for 8 bytes of urgent-hook
state in `qemu-capi` and the new images' own static allocations. The
`qemu-irq-priority` and `qemu-async-exec` images are new in v0.2.0, so they
have no v0.1.0 baseline.

| Image | v0.1.0 Flash (`.bin`) | v0.2.0 Flash (`.bin`) | Flash delta | v0.1.0 static RAM | v0.2.0 static RAM | RAM delta |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `qemu-m3` | 22652 (`0x587c`) | 22904 (`0x5978`) | +252 | 1540 | 1540 | 0 |
| `qemu-preempt-yield` | 20284 (`0x4f3c`) | 20700 (`0x50dc`) | +416 | 9756 | 9756 | 0 |
| `qemu-preempt-slice` | 20636 (`0x509c`) | 21060 (`0x5244`) | +424 | 9748 | 9748 | 0 |
| `qemu-preempt-sleep` | 20192 (`0x4ee0`) | 20672 (`0x50c0`) | +480 | 9768 | 9768 | 0 |
| `qemu-preempt-overflow` | 19512 (`0x4c38`) | 19936 (`0x4de0`) | +424 | 9732 | 9732 | 0 |
| `qemu-preempt-priority` | 20760 (`0x5118`) | 21224 (`0x52e8`) | +464 | 18000 | 18000 | 0 |
| `qemu-preempt-mutex` | 21692 (`0x54bc`) | 22132 (`0x5674`) | +440 | 13920 | 13920 | 0 |
| `qemu-preempt-queue` | 21520 (`0x5410`) | 21964 (`0x55cc`) | +444 | 9796 | 9796 | 0 |
| `qemu-preempt-isr-sleep` | 20572 (`0x505c`) | 21024 (`0x5220`) | +452 | 9760 | 9760 | 0 |
| `nano-rx` | 27096 (`0x69d8`) | 27712 (`0x6c40`) | +616 | 22380 | 22380 | 0 |
| `qemu-capi` | 23668 (`0x5c74`) | 24868 (`0x6124`) | +1200 | 10636 | 10644 | +8 |
| `qemu-irq-priority` | — (new) | 23400 (`0x5b68`) | new | — (new) | 9776 | new |
| `qemu-async-exec` | — (new) | 21760 (`0x5500`) | new | — (new) | 5676 | new |

The product `nano-rx` image grew by 616 bytes of Flash (2.27%) with no static
RAM change. `qemu-capi` grew the most among existing images because it adds
the urgent Timer1 C hook and its check flags. For reference, the stripped
v0.2.0 package ELF `nano-rx.elf` is 151768 bytes (SHA-256
`1359c25111e40244a79f41c060717816beed3063fcc4f83e5fd40892c9f1686b`); the
v0.1.0 stripped ELF was 151184 bytes, so stripping removes most of the debug
growth.

### v1.0 item 5 size check (QEMU NOT RUN)

MPU stack guards keep each task's existing stack allocation and reserve its
first 32 bytes as the guard (no new `.bss` arrays). After item 5,
`tools/build.ps1` built and structurally verified all 16 images:
`nano-rx` is flat-binary 29124 bytes and static RAM 22780 bytes
(`.data=116`, `.bss=22664`); `qemu-mpu-guard` is 21376 bytes flat and 10100
bytes static RAM (`.data=108`, `.bss=9992`); `qemu-capi` is 26296 bytes flat
and 11084 bytes static RAM; `qemu-preempt-overflow` is 20920 bytes flat and
10100 bytes static RAM. Full per-image section sizes and hashes are in
`target/build-item5.log`; item 9 refreshes every table below. QEMU execution
remains **NOT RUN** because `qemu-system-arm` is not installed.

### v1.0 item 6 size check (QEMU NOT RUN)

The critical-task watchdog adds a fixed 8-slot table inside the existing
preemptive runtime cell, tick-hook polling, and the `[WATCHDOG]` reporter/reset
path. After item 6, `tools/build.ps1` built and structurally verified all 17
images:

| Image | Flash (`.bin`) | Static RAM (`.data` + `.bss` + `.uninit`) | Notes |
| --- | ---: | ---: | --- |
| `nano-rx` | 29736 (`0x7428`) | 22944 (`.data=116`, `.bss=22828`) | Product image |
| `qemu-watchdog` | 22328 (`0x5738`) | 10296 (`.data=112`, `.bss=10180`, `.uninit=4`) | Two static 4 KiB task stacks; 4-byte `.uninit` reset marker |
| `qemu-mpu-guard` | 22064 (`0x5630`) | 10264 (`.data=108`, `.bss=10156`) | Two static 4 KiB task stacks |
| `qemu-capi` | 26972 (`0x695C`) | 11244 (`.data=108`, `.bss=11136`) | C ABI and C demo |

Full per-image section sizes and hashes are in `target/build-item6.log`; item 9
refreshes every table below. QEMU execution remains **NOT RUN** because
`qemu-system-arm` is not installed.

### v1.0 item 7 size check (QEMU NOT RUN)

The robot motor demo adds the hardware-independent `kernel::motor` helpers and
the `robot_motor` image (one static 4 KiB task stack, 300-tick watchdog, and
urgent Timer1 emergency-stop state). After item 7, `tools/build.ps1` built and
structurally verified all 18 images:

| Image | Flash (`.bin`) | Static RAM (`.data` + `.bss` + `.uninit`) | Notes |
| --- | ---: | ---: | --- |
| `robot_motor` | 22964 (`0x59B4`) | 6172 (`.data=108`, `.bss=6064`) | One static 4 KiB task stack; fixed-rate control and urgent stop |
| `nano-rx` | 29736 (`0x7428`) | 22944 (`.data=116`, `.bss=22828`) | Product image; unchanged |
| `qemu-watchdog` | 22328 (`0x5738`) | 10296 (`.data=112`, `.bss=10180`, `.uninit=4`) | Two static 4 KiB task stacks; `.uninit` reset marker |
| `qemu-mpu-guard` | 22064 (`0x5630`) | 10264 (`.data=108`, `.bss=10156`) | Two static 4 KiB task stacks |
| `qemu-capi` | 26972 (`0x695C`) | 11244 (`.data=108`, `.bss=11136`) | C ABI and C demo |

Full per-image section sizes and hashes are in `target/build-item7.log`; item 9
refreshes every table below. QEMU execution remains **NOT RUN** because
`qemu-system-arm` is not installed.

### v1.0 item 8 size check (QEMU NOT RUN)

The C ABI v4 additions (event/timer storage, bounded waits, watchdog
registration) and the product shell event/timer/watchdog commands add no heap
and no new memory region. After item 8, `tools/build.ps1` built and
structurally verified all 18 images:

| Image | Flash (`.bin`) | Static RAM (`.data` + `.bss` + `.uninit`) | Notes |
| --- | ---: | ---: | --- |
| `nano-rx` | 36476 (`0x8E7C`) | 22960 (`.data=120`, `.bss=22840`) | Product image with shell event/timer/watchdog commands |
| `qemu-capi` | 33956 (`0x84A4`) | 13356 (`.data=108`, `.bss=13248`) | C ABI v4 and five-task C demo |
| `qemu-watchdog` | 22328 (`0x5738`) | 10296 (`.data=112`, `.bss=10180`, `.uninit=4`) | Unchanged; two static 4 KiB task stacks; `.uninit` reset marker |
| `qemu-mpu-guard` | 22064 (`0x5630`) | 10264 (`.data=108`, `.bss=10156`) | Unchanged; two static 4 KiB task stacks |
| `robot_motor` | 22964 (`0x59B4`) | 6172 (`.data=108`, `.bss=6064`) | Unchanged; one static 4 KiB task stack |

Full per-image section sizes and hashes are in `target/build-item8.log`; item 9
refreshes every table below. QEMU execution remains **NOT RUN** because
`qemu-system-arm` is not installed.

## QEMU MPS2 AN386 firmware size

### Section breakdown

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `nano-rx` | `qemu-capi` | `qemu-irq-priority` | `qemu-async-exec` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 18236 (`0x473c`) | 16480 (`0x4060`) | 16700 (`0x413c`) | 16404 (`0x4014`) | 15888 (`0x3e10`) | 16972 (`0x424c`) | 17904 (`0x45f0`) | 17768 (`0x4568`) | 16852 (`0x41d4`) | 22632 (`0x5868`) | 20888 (`0x5198`) | 19164 (`0x4adc`) | 17440 (`0x4420`) | Reset/boot, kernel, architecture, MPS2 platform, scenario/probe/shell code; `nano-rx` adds CPU reporting, the producer/consumer demo, reboot, and shutdown; `qemu-capi` adds the C ABI and C demo object; `qemu-irq-priority` adds the urgent/kernel-aware interrupt priority scenario; `qemu-async-exec` adds the no-heap async executor scenario. |
| `.rodata` | 4368 (`0x1110`) | 3920 (`0xf50`) | 4060 (`0xfdc`) | 3968 (`0xf80`) | 3744 (`0xea0`) | 3948 (`0xf6c`) | 3912 (`0xf48`) | 3896 (`0xf38`) | 3872 (`0xf20`) | 4772 (`0x12a4`) | 3680 (`0xe60`) | 3928 (`0xf58`) | 4020 (`0xfb4`) | Formatting strings, test names, diagnostics tables, shell help/command text, C expected values. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | 124 (`0x7c`) | 108 (`0x6c`) | 108 (`0x6c`) | 116 (`0x74`) | 108 (`0x6c`) | 116 (`0x74`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS` block with nonzero initial values; overflow, priority, and mutex images add nonzero-initialized atomics; `nano-rx` adds the 8-byte `DEMO_LOCK` mutex; `qemu-irq-priority` adds its 8-byte `MUTEX`. |
| `.bss` | 1432 (`0x598`) | 9648 (`0x25b0`) | 9640 (`0x25a8`) | 9660 (`0x25bc`) | 9620 (`0x2594`) | 17888 (`0x45e0`) | 13796 (`0x35e4`) | 9688 (`0x25d8`) | 9652 (`0x25b4`) | 22264 (`0x56f8`) | 10536 (`0x2928`) | 9660 (`0x25bc`) | 5568 (`0x15c0`) | Platform/firmware statics and runtime idle stack (with its 32-byte guard); preemptive images include static 4 KiB task stacks with 32-byte guards (two in yield/slice/sleep/overflow/queue/isr-sleep/irq-priority, one in `qemu-async-exec`, four in priority, three in mutex, five in `nano-rx`); `nano-rx` adds the 64-entry RX queue, 8-entry demo queue, shell state, and demo state; `qemu-irq-priority` adds its 1-message queue and scenario state; `qemu-async-exec` adds its wake set, static waker descriptors, async wake queue, and scenario state; `qemu-capi` adds two 4 KiB C task stacks, two 88-word stacks (minimum-stack task and validation), probe bytes, and C objects/flags. |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |

### Image totals

| Metric | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `nano-rx` | `qemu-capi` | `qemu-irq-priority` | `qemu-async-exec` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Flat binary (`.bin`, inspection only) | 22904 bytes (`0x5978`) | 20700 bytes (`0x50dc`) | 21060 bytes (`0x5244`) | 20672 bytes (`0x50c0`) | 19936 bytes (`0x4de0`) | 21224 bytes (`0x52e8`) | 22132 bytes (`0x5674`) | 21964 bytes (`0x55cc`) | 21024 bytes (`0x5220`) | 27712 bytes (`0x6c40`) | 24868 bytes (`0x6124`) | 23400 bytes (`0x5b68`) | 21760 bytes (`0x5500`) |
| ELF on disk (`.elf`) | 635852 bytes | 586456 bytes | 588468 bytes | 591240 bytes | 582680 bytes | 598240 bytes | 552264 bytes | 625132 bytes | 610312 bytes | 718644 bytes | 645968 bytes | 665012 bytes | 629700 bytes |
| `llvm-size -B` `text` | 22796 | 20592 | 20952 | 20564 | 19824 | 21112 | 22008 | 21856 | 20916 | 27596 | 24760 | 23284 | 21652 |
| `llvm-size -B` `data` | 108 | 108 | 108 | 108 | 112 | 112 | 124 | 108 | 108 | 116 | 108 | 116 | 108 |
| `llvm-size -B` `bss` | 1432 | 9648 | 9640 | 9660 | 9620 | 17888 | 13796 | 9688 | 9652 | 22264 | 10536 | 9660 | 5568 |
| `llvm-size -B` `dec` | 24336 | 30348 | 30700 | 30332 | 29556 | 39112 | 35928 | 31652 | 30676 | 49976 | 35404 | 33060 | 27328 |
| Code region used of 4194304 bytes | 0.546% | 0.494% | 0.502% | 0.493% | 0.475% | 0.506% | 0.528% | 0.524% | 0.501% | 0.661% | 0.593% | 0.558% | 0.519% |
| Code region free | 4171400 bytes | 4173604 bytes | 4173244 bytes | 4173632 bytes | 4174368 bytes | 4173080 bytes | 4172172 bytes | 4172340 bytes | 4173280 bytes | 4166592 bytes | 4169436 bytes | 4170904 bytes | 4172544 bytes |
| Static RAM (`.data` + `.bss` + `.uninit`) | 1540 bytes | 9756 bytes | 9748 bytes | 9768 bytes | 9732 bytes | 18000 bytes | 13920 bytes | 9796 bytes | 9760 bytes | 22380 bytes | 10644 bytes | 9776 bytes | 5676 bytes |
| RAM free before stack (of 4194304) | 4192764 bytes | 4184548 bytes | 4184556 bytes | 4184536 bytes | 4184572 bytes | 4176304 bytes | 4180384 bytes | 4184508 bytes | 4184544 bytes | 4171924 bytes | 4183660 bytes | 4184528 bytes | 4188628 bytes |

Section addresses (VMA; `.data` also shows its load address in the code
region):

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_47FC` | `0x2000_0000` / `0x0000_590C` | `0x2000_0070` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4120` | `0x2000_0000` / `0x0000_5070` | `0x2000_0070` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_41FC` | `0x2000_0000` / `0x0000_51D8` | `0x2000_0070` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_40D4` | `0x2000_0000` / `0x0000_5054` | `0x2000_0070` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3ED0` | `0x2000_0000` / `0x0000_4D70` | `0x2000_0070` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_430C` | `0x2000_0000` / `0x0000_5278` | `0x2000_0070` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00c0` | `0x0000_46B0` | `0x2000_0000` / `0x0000_55F8` | `0x2000_0080` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4628` | `0x2000_0000` / `0x0000_5560` | `0x2000_0070` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4294` | `0x2000_0000` / `0x0000_51B4` | `0x2000_0070` |
| `nano-rx` | `0x0000_0000` | `0x0000_00c0` | `0x0000_5928` | `0x2000_0000` / `0x0000_6BCC` | `0x2000_0078` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00c0` | `0x0000_5258` | `0x2000_0000` / `0x0000_60B8` | `0x2000_0070` |
| `qemu-irq-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4B9C` | `0x2000_0000` / `0x0000_5AF4` | `0x2000_0078` |
| `qemu-async-exec` | `0x0000_0000` | `0x0000_00c0` | `0x0000_44E0` | `0x2000_0000` / `0x0000_5494` | `0x2000_0070` |

Notes:

- QEMU loads the ELF directly via `-kernel`; the flat `.bin` files are produced
  only for size and structural verification and are not used to run QEMU.
- The 108-byte `.data` is the kernel `DIAGNOSTICS` block (112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority`, 124 bytes in
  `qemu-preempt-mutex`, because each adds nonzero-initialized atomics:
  `EXPECTED_TASK_ID`, `IDLE_BEFORE_HIGH_WAKE`, and the mutex image's
  scenario/error flags, respectively; 116 bytes in `nano-rx` and
  `qemu-irq-priority`, which add the 8-byte `DEMO_LOCK` and `MUTEX`
  respectively). It has nonzero initial values (`u32::MAX` "no task" sentinels
  and `u8::MAX` task-state slots), so it is initialized data rather than
  `.bss`; `cortex-m-rt` copies its load image from the code region to
  `0x2000_0000` before `main`. `qemu-capi` and the remaining images keep the
  108-byte default.
- In `qemu-m3`, `.bss` includes the scenario-active flag, Timer0 self-test
  counters/flag, SysTick tick counter, fault hook pointers, the `IrqSignal<8>`
  mailbox, and the preemptive runtime cell with its stack bounds, task snapshot
  table (including per-task CPU ticks), priority array, and 1 KiB built-in idle
  stack.
- In the preemptive images, `.bss` additionally holds the static task stacks
  (8192 bytes for two tasks; 4096 bytes for the single executor task in
  `qemu-async-exec`; 16384 bytes for the four tasks in `qemu-preempt-priority`;
  16384 bytes for the four tasks in `qemu-preempt-mutex`; 20480 bytes for the
  five tasks in `nano-rx`), the 1 KiB idle stack (plus its 32-byte guard), and
  small atomic scenario/progress state (wake/delta tables, error masks, canary
  address, completion flags, and the queue images' message queues). `nano-rx` also
  stores `uart_rx`'s `Queue<64>`, the 8-entry demo queue, RX loss counters, and
  shell/demo state in `.bss`. `qemu-irq-priority` stores its 1-message queue
  and urgent/kernel-aware scenario flags in `.bss`; its second 4 KiB static
  task stack is reserved for the urgent `spawn` rejection check.
  `qemu-async-exec` stores its 4-byte `WakeSet`, static `AsyncWakerData`
  descriptors, one-message async wake queue, and scenario flags in `.bss`; its
  `AsyncExecutor<2>` and two pinned futures live on the executor task stack.
  `qemu-capi` stores two static 4 KiB C task stacks (8192 bytes), two 88-word
  stacks (704 bytes total: the minimum-stack task and the validation stack), a
  64-byte probe buffer, C mutex/queue objects, and scenario flags in `.bss`;
  there is no heap or C runtime allocation.
- Static RAM does not include the `qemu-m3` scenario task values, executor
  table, or stack frames in `main`; they live on the main stack. It also does
  not include `qemu-async-exec`'s `AsyncExecutor<2>` and pinned futures, which
  live on that image's static executor task stack.
- `qemu-m3.bin` is 22904 bytes: 192-byte vector table + 18236-byte `.text` +
  4368-byte `.rodata` + 108-byte `.data` load image. The preemptive images,
  including `nano-rx` (27712 = 192 + 22632 + 4772 + 116), `qemu-capi`
  (24868 = 192 + 20888 + 3680 + 108), `qemu-irq-priority`
  (23400 = 192 + 19164 + 3928 + 116), and `qemu-async-exec`
  (21760 = 192 + 17440 + 4020 + 108), follow the same sum.
- The ELFs are dominated by DWARF debug information from `debug = true` and
  symbol tables; they should not be compared with the code region capacity.
- There is no heap and no allocator.

## Current SHA-256 (flat binary)

| File | SHA-256 |
| --- | --- |
| `qemu-m3.bin` | `7ef9e5a6b0198ddc875f9a8bb4bc5cf898c648b3ea4601380244656460b8a980` |
| `qemu-preempt-yield.bin` | `a3b7b81ac7b30977691676acb87b46ea625283b431f2fa89e3256437d7f56b77` |
| `qemu-preempt-slice.bin` | `43f3f713df90b69b5bb4c7e47820a6a001ad43c6749919cbbb3789d353dc4f61` |
| `qemu-preempt-sleep.bin` | `50f6b49ae24f01e9586b5ec16969ae2fc62b27c637aa582806b5b2fe6f8393a7` |
| `qemu-preempt-overflow.bin` | `ce3b12c826a535738cf98bb5dec729d345d2d962e9fa3c873fe062b7f582ef7e` |
| `qemu-preempt-priority.bin` | `0faf7fa801ec31e568ebbc6e5e679699477ff3fee6d68431b505d336df9de850` |
| `qemu-preempt-mutex.bin` | `2668c0eabb61459096ff0a1c480e187eeccd8ff10afe101bfb94e36214b8f5d0` |
| `qemu-preempt-queue.bin` | `4c4d6ded5c073889d9e5764bdbc49a8631350c63bc06efc62bd13382097ebb86` |
| `qemu-preempt-isr-sleep.bin` | `25c4498b34c131e3cd5e0cd598f66fb5d77b319f0c7ed28cdf63aef33e9350e7` |
| `nano-rx.bin` | `365dc568f4472f036c5735f08bc369f2c6cf2ec5e3d170453102a606e3baeed7` |
| `qemu-capi.bin` | `f614ab9d2c4e393b105fc236ab157a902b59f96308d41d5842bbabdf6f7c7f1b` |
| `qemu-irq-priority.bin` | `c522571e7e29dbe2823c334b07c82135f040eb09b329c083fb9210c80bcf698a` |
| `qemu-async-exec.bin` | `9e4ee069baaf816529c29f50a9a0107c1ea4e8b73b539869027df2eaf00feb3c` |

The hashes identify the binaries built for this report; they will change
whenever source, linker inputs, or toolchain versions change. QEMU runs the
`.elf` files, not these `.bin` files.

## v1.0 item 3 measurements (host static image check, QEMU NOT RUN)

The item 2/3 additions (events and bounded waits, software timers, and task
exit with slot reuse) were built with `tools/build.ps1`. The two new images
are:

| Image | Flash (`.bin`) | Static RAM (`.data` + `.bss`) | Notes |
| --- | ---: | ---: | --- |
| `qemu-events-timeouts` | 25480 (`0x6388`) | 9952 (`.data=120`, `.bss=9832`) | Event/timeout scenario |
| `qemu-timers-exit` | 23316 (`0x5B14`) | 18116 (`.data=124`, `.bss=17992`) | Four static 4 KiB task stacks |

The product `nano-rx` image is 28232 bytes of flash and 22556 bytes of static
RAM (`.data=116`, `.bss=22440`). Full per-image numbers and SHA-256 hashes are
in `target/build-item3.log`; the item 9 final measurement pass refreshes the
complete tables. QEMU execution status for all images remains **NOT RUN**
(`qemu-system-arm` is not installed); no runtime or real-time claim is made.

## v1.0 item 4 measurements (host static image check, QEMU NOT RUN)

Nested mutex ownership and transitive priority inheritance add per-slot
held-mutex and wait-edge fields inside the existing runtime cell (no heap, no
change to the 2-word C mutex object). After item 4, `tools/build.ps1` built and
verified all 16 images:

| Image | Flash (`.bin`) | Static RAM (`.data` + `.bss`) | Notes |
| --- | ---: | ---: | --- |
| `nano-rx` | 28616 (`0x6FC8`) | 22716 (`.data=116`, `.bss=22600`) | Product image |
| `qemu-preempt-mutex` | 24148 (`0x5E54`) | 18384 (`.data=140`, `.bss=18244`) | Four 4 KiB task stacks |
| `qemu-capi` | 25788 (`0x64BC`) | 10980 (`.data=108`, `.bss=10872`) | C ABI and C demo |

Full numbers and SHA-256 hashes are in `target/build-item4.log`; item 9
refreshes the complete tables. QEMU execution status remains **NOT RUN**
(`qemu-system-arm` is not installed); no runtime or real-time claim is made.

## Timing and runtime behavior

**No runtime benchmark has been executed.** In particular:

- No UART output, shell transcript, scheduler timing, context-switch timing,
  or interrupt timing has been observed in QEMU or on hardware for these
  images.
- No cycle count has been measured.
- No interrupt latency, urgent-interrupt response time, scheduler overhead,
  context-switch cost, idle wake-up latency, or runtime stack high-water mark
  has been measured. The `nano-rx` `tasks` command is designed to report
  fill-pattern peak stack use, but no QEMU run has produced such output here.
- The `qemu-irq-priority` image demonstrates priority/masking ordering; it is
  not a latency benchmark, and QEMU virtual time is not a wall-clock
  measurement. No real-time latency figure is claimed from QEMU.
- The `qemu-async-exec` image demonstrates interrupt-driven wake-ups and that
  the executor task blocks instead of busy-polling; no executor overhead,
  wake-up latency, or power figure has been measured.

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

`qemu-preempt-mutex` uses the same 1 ms tick for its phase-1 inheritance check:
HIGH sleeps 4 ticks, MID sleeps 2 ticks, and LOW holds the mutex until HIGH
blocks on it. Once HIGH blocks, priority inheritance makes LOW runnable at
HIGH's priority, so LOW unlocks and hands the mutex to HIGH before MID can run.
Phase 2 forms a nested ownership chain with NOISE spinning ready; the
transitive boost is checked through `task_info` snapshots rather than timing.
The image's 300-tick watchdog is nominal virtual time. These are expected
virtual-time behaviors, not measurements.

`qemu-preempt-queue` uses the same 1 ms tick. HIGH blocks on an empty 2-message
queue, LOW sends and wakes it, and HIGH sleeps 3 ticks while LOW fills the
queue. A Timer0 interrupt (pended from LOW and taken through the NVIC) performs
a non-blocking send to the full queue and must get `Full` without blocking;
LOW then blocks sending until HIGH wakes and dequeues. A second Timer0 send
wakes HIGH with the final message. The image's 300-tick watchdog is nominal
virtual time. These are expected virtual-time behaviors, not measurements.

`qemu-preempt-isr-sleep` uses the same 1 ms tick. HIGH blocks on an empty
1-message queue. LOW records `sleep(50)` and pends Timer0 in one kernel-aware
`BASEPRI` critical section; the Timer0 handler's `send_from_isr` wakes HIGH but
must only set `PendSV` pending, leaving the recorded sleep action intact. LOW
must resume at least 50 ticks after it went to sleep, while HIGH receives the
message and then blocks again and the idle task runs `WFI`. The 300-tick
watchdog is nominal virtual time. These are expected virtual-time behaviors,
not measurements.

`qemu-capi` uses the same 1 ms tick. The C demo (compiled with the Arm GNU
Toolchain for Cortex-M4 hard-float) first checks that `nano_rx_yield` and
`nano_rx_sleep` return `INVALID_TASK` before `nano_rx_start` (both with an
empty task table and after tasks exist). It then creates LOW (priority 1) and
HIGH (priority 3) tasks on static 4 KiB C stacks plus MIN (priority 0) on an
88-word minimum stack (8 MPU guard words + 80 usable words) through the public
C ABI. MIN stores a flag and spins in
a loop with no stack frame, so periodic SysTick/PendSV switches exercise the
minimum-stack save/restore. HIGH sleeps 2 ticks, blocks on a mutex held by LOW
while LOW sleeps 4 ticks, then yields and receives 11 queue messages; LOW
fills an 8-entry queue, triggers kernel-aware Timer0 for interrupt-context and
full-queue `send_from_isr` checks, pends urgent Timer1 to verify every ABI
kernel call returns `NANO_RX_ERR_URGENT_CONTEXT`, blocks sending `100`, and
triggers a final Timer0 `send_from_isr(0x5A)` that wakes HIGH. The Rust harness
runs the boot self-tests and Timer0/Timer1 setup, checks the ABI version
(3), requires MIN's flag to be set, requires the urgent-context check flag to
be set, and requires zero kernel errors before printing
`QEMU-CAPI RESULT: PASS`. A 300-tick SysTick watchdog fails a hang. These are
expected virtual-time behaviors, not measurements; the image has not been
executed here.

`qemu-irq-priority` uses the same 1 ms tick only for the watchdog and SysTick
context switches; its scenario is event-ordered rather than time-measured. A
task enters the preemptive kernel's `BASEPRI` critical section (`0x80`) and
pends urgent Timer1 (`0x40`) and kernel-aware Timer0 (`0x80`). Urgent Timer1
must run inside the section while `BASEPRI` still reads `0x80`, before Timer0
runs, and must receive `UrgentContext` errors or neutral values from every
kernel entry point. Timer0 must stay pending until the critical section ends,
then run with `BASEPRI == 0`, reject blocking calls with `InterruptContext`,
and deliver a message with `send_from_isr`. The image checks this ordering and
context, prints `QEMU-IRQ-PRIORITY RESULT: PASS`, and exits 0; a hang hits the
300-tick watchdog. This is a functional priority/masking check in QEMU virtual
time, not a latency measurement, and no real-time timing is claimed.

`qemu-mpu-guard` runs two tasks on 32-byte-aligned 4 KiB stacks and checks that
the MPU is enabled and region 0 matches the running task's 32-byte guard. Task
B verifies its guard and yields; task A verifies the switched guard and stores
to the guard base, which must raise `MemManage` with `DACCVIOL` and `MMARVALID`
set and `MMFAR` at the guard base before the write modifies memory. The custom
fault reporter validates the fault fields, active guard, diagnostics record,
and boot self-tests before printing `QEMU-MPU-GUARD RESULT: PASS` and exiting
0. This is a functional fault-path check, not a real-time measurement, and the
image has not been executed here.

`qemu-watchdog` uses the 1 ms SysTick tick to evaluate its critical-task
watchdog table. A higher-priority keeper task checks in every 3 ticks with a
50-tick timeout; a lower-priority critical task checks in once after 2 ticks
with a 12-tick timeout and then stops. On the next tick past its deadline the
kernel records `FaultCode::WatchdogTimeout` / `ErrorCode::WatchdogTimeout`,
the custom reporter validates the fields, diagnostics, keeper entry, and boot
self-tests, and returns so the default path requests `SYSRESETREQ`. A 4-byte
`.uninit` marker survives the reset so the second boot can print
`QEMU-WATCHDOG RESULT: PASS` and exit 0. This is a functional timeout/reset
path check in QEMU virtual time, not a real-time measurement; the image has
not been executed here.

`robot_motor` uses the 1 ms tick for its fixed-rate control loop and 300-tick
watchdog. One task runs a 5-tick closed-loop position controller against the
integer simulated motor/encoder plant. On iteration 6 it enters a kernel-aware
`BASEPRI` critical section and pends urgent Timer1, which runs inside the
section, stops/clears Timer1, records `BASEPRI`, and sets static atomic stop
flags without calling kernel code. The task latches the emergency stop and
commands zero output for the remaining iterations. The image checks that the
loop made progress before the stop, kept 5-tick intervals with no missed
deadlines, saw the urgent interrupt inside the critical section, latched one
stop, issued zero post-stop commands, and coasted to zero velocity. It prints
`ROBOT-MOTOR RESULT: PASS` and exits 0, or `FAIL` and exits 1. This is a
functional virtual-time demonstration, not a hardware motor driver or a
real-time measurement; the image has not been executed here.

`qemu-async-exec` uses the same 1 ms tick for the watchdog and for timer
bookkeeping. Its single executor task runs `AsyncExecutor<2>` with two pinned
futures waiting for Timer0 interrupt events. Timer0 is armed for a 10 ms
(250,000-cycle) one-shot interval before the task blocks in
`wait_async_wake()`; each interrupt stops the timer, sets one event flag, and
wakes the matching static `AsyncWakerData`, which marks a `WakeSet` bit and
signals the one-message async wake queue. The task must be polled exactly
twice per future (initial poll plus interrupt wake), perform exactly two waits,
receive two Timer0 interrupts, and enter the idle `WFI` task while blocked
(`idle_switches() > 0`). The 300-tick watchdog fails a hang. These are expected
virtual-time behaviors, not measurements; the image has not been executed
here.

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
- Urgent vs kernel-aware interrupt response under a kernel critical section,
  measured on a cycle-accurate target or hardware, not inferred from QEMU.
- `PendSV` context-switch cycle count and round-trip latency.
- Executor pass overhead, idle wake-up latency, and notification latency.
- Per-image feature-level code-size breakdown (total flash and static RAM are
  already recorded above).
- Main-stack, idle-stack, and per-task stack high-water marks for all eighteen
  images, including the `nano-rx` `tasks` output.

None of these runtime results exist yet.
