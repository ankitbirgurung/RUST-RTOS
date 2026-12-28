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
the BASEPRI priority model, ABI v2/v3/v4, events/timeouts, software
timers/task exit, MPU guards, watchdog reset, robot motor demo, async executor,
the product shell commands, and the new images. The current v0.2.0 images are
**NOT RUN** here or externally. In particular, the per-task CPU ticks/percentages
and fill-pattern stack peaks that `nano-rx` `tasks` prints have not been
observed here, and no interrupt-latency or real-time figure is claimed from
QEMU or hardware.

## Method

`tools/build.ps1` builds the nineteen QEMU firmware images and writes an ELF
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
   `qemu-mpu-guard.elf`, `qemu-mpu-recursion.elf`, `qemu-watchdog.elf`, and
   `robot_motor.elf`.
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

## Final v1.0 static measurements (all 19 images, QEMU NOT RUN)

These are the final static measurements after all v1.0 items, built from the
committed tree on 2026-12-27. They are host-side static image measurements only;
no runtime or real-time claim is made.

### Section breakdown

| Image | `.vector_table` | `.text` | `.rodata` | `.data` | `.bss` | `.uninit` | Flat `.bin` | ELF on disk |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `qemu-m3` | 192 | 18924 | 4412 | 108 | 1960 | 0 | 23636 (`0x5C54`) | 581852 |
| `qemu-preempt-yield` | 192 | 17976 | 4092 | 108 | 10180 | 0 | 22368 (`0x5760`) | 552564 |
| `qemu-preempt-slice` | 192 | 18200 | 4232 | 108 | 10172 | 0 | 22732 (`0x58CC`) | 554088 |
| `qemu-preempt-sleep` | 192 | 17904 | 4140 | 108 | 10192 | 0 | 22344 (`0x5748`) | 556872 |
| `qemu-preempt-overflow` | 192 | 17384 | 3912 | 112 | 10152 | 0 | 21600 (`0x5460`) | 548968 |
| `qemu-preempt-priority` | 192 | 18476 | 4120 | 112 | 18420 | 0 | 22900 (`0x5974`) | 563840 |
| `qemu-preempt-mutex` | 192 | 20900 | 4108 | 140 | 18440 | 0 | 25340 (`0x62FC`) | 608100 |
| `qemu-preempt-queue` | 192 | 19284 | 4068 | 108 | 10220 | 0 | 23652 (`0x5C64`) | 592192 |
| `qemu-preempt-isr-sleep` | 192 | 18400 | 4044 | 108 | 10184 | 0 | 22744 (`0x58D8`) | 575772 |
| `nano-rx` | 192 | 29884 | 6280 | 120 | 22840 | 0 | 36476 (`0x8E7C`) | 813876 |
| `qemu-capi` | 192 | 29728 | 3928 | 108 | 13248 | 0 | 33956 (`0x84A4`) | 699864 |
| `qemu-irq-priority` | 192 | 23152 | 4100 | 120 | 10236 | 0 | 27564 (`0x6BAC`) | 686760 |
| `qemu-async-exec` | 192 | 18748 | 4188 | 108 | 6100 | 0 | 23240 (`0x5AC8`) | 594072 |
| `qemu-events-timeouts` | 192 | 22788 | 4024 | 120 | 10188 | 0 | 27124 (`0x69F4`) | 665568 |
| `qemu-timers-exit` | 192 | 20584 | 4048 | 124 | 18348 | 0 | 24948 (`0x6174`) | 624176 |
| `qemu-mpu-guard` | 192 | 17868 | 3896 | 108 | 10156 | 0 | 22064 (`0x5630`) | 557232 |
| `qemu-watchdog` | 192 | 18072 | 3952 | 112 | 10180 | 4 | 22328 (`0x5738`) | 566560 |
| `robot_motor` | 192 | 18432 | 4232 | 108 | 6064 | 0 | 22964 (`0x59B4`) | 562620 |

The flat `.bin` is the code-region image:
`.vector_table + .text + .rodata + .data` (the `.data` load image lives in the
code region and is copied to RAM at boot). ELF sizes include DWARF debug
information and symbol tables from `debug = true` and should not be compared
with the 4 MiB code region.

### Size summary

| Image | Flash (`.bin`) | Static RAM (`.data` + `.bss` + `.uninit`) | RAM free before stack (of 4194304) | Code region used | Code region free | `llvm-size -B` text / data / bss / dec |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 23636 (`0x5C54`) | 2068 | 4192236 | 0.564% | 4170668 | 23528 / 108 / 1960 / 25596 |
| `qemu-preempt-yield` | 22368 (`0x5760`) | 10288 | 4184016 | 0.533% | 4171936 | 22260 / 108 / 10180 / 32548 |
| `qemu-preempt-slice` | 22732 (`0x58CC`) | 10280 | 4184024 | 0.542% | 4171572 | 22624 / 108 / 10172 / 32904 |
| `qemu-preempt-sleep` | 22344 (`0x5748`) | 10300 | 4184004 | 0.533% | 4171960 | 22236 / 108 / 10192 / 32536 |
| `qemu-preempt-overflow` | 21600 (`0x5460`) | 10264 | 4184040 | 0.515% | 4172704 | 21488 / 112 / 10152 / 31752 |
| `qemu-preempt-priority` | 22900 (`0x5974`) | 18532 | 4175772 | 0.546% | 4171404 | 22788 / 112 / 18420 / 41320 |
| `qemu-preempt-mutex` | 25340 (`0x62FC`) | 18580 | 4175724 | 0.604% | 4168964 | 25200 / 140 / 18440 / 43780 |
| `qemu-preempt-queue` | 23652 (`0x5C64`) | 10328 | 4183976 | 0.564% | 4170652 | 23544 / 108 / 10220 / 33872 |
| `qemu-preempt-isr-sleep` | 22744 (`0x58D8`) | 10292 | 4184012 | 0.542% | 4171560 | 22636 / 108 / 10184 / 32928 |
| `nano-rx` | 36476 (`0x8E7C`) | 22960 | 4171344 | 0.870% | 4157828 | 36356 / 120 / 22840 / 59316 |
| `qemu-capi` | 33956 (`0x84A4`) | 13356 | 4180948 | 0.810% | 4160348 | 33848 / 108 / 13248 / 47204 |
| `qemu-irq-priority` | 27564 (`0x6BAC`) | 10356 | 4183948 | 0.657% | 4166740 | 27444 / 120 / 10236 / 37800 |
| `qemu-async-exec` | 23240 (`0x5AC8`) | 6208 | 4188096 | 0.554% | 4171064 | 23128 / 108 / 6100 / 29336 |
| `qemu-events-timeouts` | 27124 (`0x69F4`) | 10308 | 4183996 | 0.647% | 4167180 | 27004 / 120 / 10188 / 37312 |
| `qemu-timers-exit` | 24948 (`0x6174`) | 18472 | 4175832 | 0.595% | 4169356 | 24824 / 124 / 18348 / 43296 |
| `qemu-mpu-guard` | 22064 (`0x5630`) | 10264 | 4184040 | 0.526% | 4172240 | 21956 / 108 / 10156 / 32220 |
| `qemu-watchdog` | 22328 (`0x5738`) | 10296 | 4184008 | 0.532% | 4171976 | 22216 / 112 / 10184 / 32512 |
| `robot_motor` | 22964 (`0x59B4`) | 6172 | 4188132 | 0.548% | 4171340 | 22856 / 108 / 6064 / 29028 |

Notes:

- `llvm-size -B` includes `.vector_table` and `.rodata` in `text`; its `bss`
  column combines `.bss` and `.uninit` (so `qemu-watchdog` shows 10184).
- `.data` is the kernel `DIAGNOSTICS` block (108 bytes) plus nonzero-initialized
  image state: `qemu-preempt-overflow` and `qemu-preempt-priority` add a 4-byte
  atomic (112 bytes); `qemu-preempt-mutex` adds four 8-byte static mutexes
  (140 bytes); `qemu-timers-exit` adds an 8-byte mutex and two 4-byte
  `SoftwareTimer` handles (124 bytes); `qemu-events-timeouts` adds an 8-byte
  mutex and a 4-byte timer handle (120 bytes); `qemu-irq-priority` adds an
  8-byte mutex and a 4-byte timer handle (120 bytes); `nano-rx` adds the
  8-byte `DEMO_LOCK` mutex and 4-byte `SHELL_TIMER` handle (120 bytes); and
  `qemu-watchdog` adds a 4-byte task-ID atomic (112 bytes). The 4-byte
  `.uninit` reset marker in `qemu-watchdog` is separate.
- `qemu-watchdog` is the only image with `.uninit` (4 bytes); every other image
  has `.uninit = 0`.
- Static RAM is measured exactly from the ELF sections. "RAM free before stack"
  is `4194304 - static RAM`; it is the space above static data and is not a
  claim that all of it is safe for stack use.
- The ELFs are dominated by DWARF debug information and symbol tables; they
  should not be compared with the code-region capacity.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.

### Section addresses (VMA; `.data` also shows its LMA in the code region)

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4AAC` | `0x2000_0000` / `0x0000_5BE8` | `0x2000_0080` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00C0` | `0x0000_46F8` | `0x2000_0000` / `0x0000_56F4` | `0x2000_0080` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00C0` | `0x0000_47D8` | `0x2000_0000` / `0x0000_5860` | `0x2000_0080` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_46B0` | `0x2000_0000` / `0x0000_56DC` | `0x2000_0080` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00C0` | `0x0000_44A8` | `0x2000_0000` / `0x0000_53F0` | `0x2000_0080` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_48EC` | `0x2000_0000` / `0x0000_5904` | `0x2000_0080` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5264` | `0x2000_0000` / `0x0000_6270` | `0x2000_00A0` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4C14` | `0x2000_0000` / `0x0000_5BF8` | `0x2000_0080` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_48A0` | `0x2000_0000` / `0x0000_586C` | `0x2000_0080` |
| `nano-rx` | `0x0000_0000` | `0x0000_00C0` | `0x0000_757C` | `0x2000_0000` / `0x0000_8E04` | `0x2000_0080` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00C0` | `0x0000_74E0` | `0x2000_0000` / `0x0000_8438` | `0x2000_0080` |
| `qemu-irq-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5B30` | `0x2000_0000` / `0x0000_6B34` | `0x2000_0080` |
| `qemu-async-exec` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4A00` | `0x2000_0000` / `0x0000_5A5C` | `0x2000_0080` |
| `qemu-events-timeouts` | `0x0000_0000` | `0x0000_00C0` | `0x0000_59C4` | `0x2000_0000` / `0x0000_697C` | `0x2000_0080` |
| `qemu-timers-exit` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5128` | `0x2000_0000` / `0x0000_60F8` | `0x2000_0080` |
| `qemu-mpu-guard` | `0x0000_0000` | `0x0000_00C0` | `0x0000_468C` | `0x2000_0000` / `0x0000_55C4` | `0x2000_0080` |
| `qemu-watchdog` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4758` | `0x2000_0000` / `0x0000_56C8` | `0x2000_0080` |
| `robot_motor` | `0x0000_0000` | `0x0000_00C0` | `0x0000_48C0` | `0x2000_0000` / `0x0000_5948` | `0x2000_0080` |

### Static stack reservations

Every image links the preemptive runtime cell, which contains the built-in idle
stack: 288 words total (1,152 bytes = 32-word/128-byte MPU guard + 256-word idle
slice including its canary). Preemptive task stacks are statically sized in
`.bss`; each includes its own 32-word (128-byte) no-access MPU guard at the low
end and a canary word at word 32. Main stack (MSP) space is not a fixed
reservation: it grows down from `0x2040_0000` toward `__ebss`.

| Image | Static task stacks | Idle stack total | Total static stack reservation | Main-stack headroom (RAM free before stack) | Notes |
| --- | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 0 | 1152 | 1152 | 4192236 | Cooperative tasks share MSP; runtime cell still contains the idle stack |
| `qemu-preempt-yield` | 2 x 4096 = 8192 | 1152 | 9344 | 4184016 | Two 4 KiB task stacks |
| `qemu-preempt-slice` | 2 x 4096 = 8192 | 1152 | 9344 | 4184024 | Two 4 KiB task stacks |
| `qemu-preempt-sleep` | 2 x 4096 = 8192 | 1152 | 9344 | 4184004 | Two 4 KiB task stacks |
| `qemu-preempt-overflow` | 2 x 4096 = 8192 | 1152 | 9344 | 4184040 | Two 4 KiB task stacks |
| `qemu-preempt-priority` | 4 x 4096 = 16384 | 1152 | 17536 | 4175772 | Four 4 KiB task stacks |
| `qemu-preempt-mutex` | 4 x 4096 = 16384 | 1152 | 17536 | 4175724 | Four 4 KiB task stacks |
| `qemu-preempt-queue` | 2 x 4096 = 8192 | 1152 | 9344 | 4183976 | Two 4 KiB task stacks |
| `qemu-preempt-isr-sleep` | 2 x 4096 = 8192 | 1152 | 9344 | 4184012 | Two 4 KiB task stacks |
| `nano-rx` | 5 x 4096 = 20480 | 1152 | 21632 | 4171344 | Shell, heartbeat, worker, demo producer, demo consumer |
| `qemu-capi` | 2 x 4096 + 2 x 1024 + 2 x 448 = 11136 | 1152 | 12288 | 4180948 | LOW/HIGH 4 KiB; ephemeral/holder 256 words; minimum-stack task and validation stack 112 words (32 guard + 80 usable) |
| `qemu-irq-priority` | 2 x 4096 = 8192 | 1152 | 9344 | 4183948 | One task stack plus one reserved for the urgent-spawn rejection check |
| `qemu-async-exec` | 1 x 4096 = 4096 | 1152 | 5248 | 4188096 | One executor task stack |
| `qemu-events-timeouts` | 2 x 4096 = 8192 | 1152 | 9344 | 4183996 | HIGH/LOW |
| `qemu-timers-exit` | 4 x 4096 = 16384 | 1152 | 17536 | 4175832 | Initial LOW/controller pair plus two replacement stacks |
| `qemu-mpu-guard` | 2 x 4096 = 8192 | 1152 | 9344 | 4184040 | Two 4 KiB task stacks |
| `qemu-mpu-recursion` | 1 x 4096 = 4096 | 1152 | 5248 | 4184040 | One task stack with a 64-word sentinel region below the guard |
| `qemu-watchdog` | 2 x 4096 = 8192 | 1152 | 9344 | 4184008 | Keeper and critical tasks; 4-byte `.uninit` marker separate |
| `robot_motor` | 1 x 4096 = 4096 | 1152 | 5248 | 4188132 | One 4 KiB control task stack |

**Runtime stack high-water marks are not measured.** The kernel fills each
usable stack with `0xA5A5_A5A5` at spawn and can report the peak touched words
through `preempt::task_info` and the `nano-rx` `tasks` command, but no QEMU or
hardware run has been performed here, so no observed stack high-water figure
exists. The table reports configured/static reservations only. No real-time
latency, context-switch cost, CPU percentage, or stack-safety margin is claimed
from these static numbers.

## Current SHA-256 (flat binary)

| File | SHA-256 |
| --- | --- |
| `qemu-m3.bin` | `db48dccbe8b71171ace793fa7bf53dd98fa8d0179796122636765332c1cfd56c` |
| `qemu-preempt-yield.bin` | `3cdc4b53b7a9537ffcfd7e5d65fe57e7b46a061fedd20433b889623cc8684fdd` |
| `qemu-preempt-slice.bin` | `32284a63df79008dae4d759c4bc28fed89970abe465aee46afb9d25acb3531ba` |
| `qemu-preempt-sleep.bin` | `f0adee5bf96a006132d6c41588a3d6b6913fb7a7cafeac42b6b416fb4c2d0392` |
| `qemu-preempt-overflow.bin` | `d50f77958b9f78e7c87f168d856532777d8b92662c291adef80f034e85203eea` |
| `qemu-preempt-priority.bin` | `45878063cb79c85bb4f61c508433b237bd5717a4dc7001e92410a6af57d2d4a6` |
| `qemu-preempt-mutex.bin` | `4032bb8b937f47b2895d0999f16d5c2ed207a1ceee4ab608d8a1b0f99c0fbe4c` |
| `qemu-preempt-queue.bin` | `67c6af2cc2d3387be701c1bc2891d08ddebb48b46f8ff1b9e804af9db6dcffc0` |
| `qemu-preempt-isr-sleep.bin` | `184f34a30d23f2200aa2e4bf2604917a8b3b2be08f1f8cfa78eb242fda57bfc1` |
| `nano-rx.bin` | `13f293f51e2693d1273da377b6a583de1c9623096558d763b395310436e25f3b` |
| `qemu-capi.bin` | `3ee2a29ca6454ab7cf998d3c687d1b4b85143303751f73d0f5088ee474e3ae51` |
| `qemu-irq-priority.bin` | `4032006512ea1a578372fb7e9b8bf54069f5f936ece9cc5eb614c5df5336f8f0` |
| `qemu-async-exec.bin` | `9f04aac79829d36a475ddbf620b3b5b50b6fbe5abab8e1678b147089dfc68a86` |
| `qemu-events-timeouts.bin` | `83898b1f2e03417118e4b9a740b90747c06756d14c204587eb9b1e7cd7ed0857` |
| `qemu-timers-exit.bin` | `819f3c7fd7bf880591dbb40db3ed86f01fb388a259bf219f4f22f3b299353966` |
| `qemu-mpu-guard.bin` | `ff1fb98e8ae2f99472dc4cf252fec64a84aca022ae000789837e9a6997168d43` |
| `qemu-watchdog.bin` | `4f0b93259e1473480b2233695cf5cf28466695919f491315645b61e455b64156` |
| `robot_motor.bin` | `615eef6751ee3cc562f5331ebd8fb979f3672f354e010118be9ab4b11ade6b8e` |

The hashes identify the binaries built for this report; they will change
whenever source, linker inputs, or toolchain versions change. QEMU runs the
`.elf` files, not these `.bin` files. The incremental item logs
(`target/build-item3.log` through `target/build-item8.log`) are historical;
the tables above are the final item 9 refresh.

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
empty task table and after tasks exist). It then creates five C tasks through
the public ABI (ABI version 4): LOW (priority 1) and HIGH (priority 3) on 4 KiB
stacks, MIN (priority 0) on a 112-word minimum stack (32 MPU guard words + 80
usable words), an ephemeral task (priority 2, 256 words) that sets a flag and
exits through `nano_rx_task_exit`, and a holder task (priority 1, 256 words)
that holds `g_mutex_timeout` across a 500-tick sleep so HIGH's bounded mutex
lock times out. HIGH sleeps 2 ticks, blocks on a mutex held by LOW while LOW
sleeps 4 ticks, then yields and receives 11 queue messages; LOW fills an
8-entry queue, triggers kernel-aware Timer0 for interrupt-context, full-queue
`send_from_isr`, and non-blocking event set/clear checks, pends urgent Timer1
to verify every ABI kernel call returns `NANO_RX_ERR_URGENT_CONTEXT`, blocks
sending `100`, and triggers a final Timer0 `send_from_isr(0x5A)` that wakes
HIGH. HIGH then exercises event Any/All waits and timeouts, bounded queue and
mutex waits, one-shot/periodic software timers, watchdog
register/kick/info/unregister, and task-exit rejection while holding a mutex.
MIN stores a flag and spins in a loop with no stack frame, so periodic
SysTick/PendSV switches exercise the minimum-stack save/restore. The Rust
harness runs the boot self-tests and Timer0/Timer1 setup, checks the ABI
version (4), requires MIN's flag, the urgent-context check flag, the Timer0
event-set and timer-callback flags, the ephemeral-task flag, and zero kernel
errors before printing `QEMU-CAPI RESULT: PASS`. A 300-tick SysTick watchdog
fails a hang. These are expected virtual-time behaviors, not measurements; the
image has not been executed here.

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

`qemu-events-timeouts` uses the 1 ms tick to expire event, queue, and mutex
waits. HIGH (1) verifies latched event bits, `Any`/`All` waits, invalid-mask
errors, bounded-wait timeout cleanup, and Timer0 event set/clear from
kernel-aware context; LOW (0) holds a mutex while HIGH's `lock_timeout`
expires, so the image also checks that the owner's inherited priority returns
to its base. It prints `QEMU-EVENTS-TIMEOUTS RESULT: PASS` and exits 0. This is
a functional wait/timeout check, not a real-time measurement; the image has not
been executed here.

`qemu-timers-exit` uses the 1 ms tick for one-shot and periodic software
timers. HIGH (1) starts timers and sleeps while LOW (0) verifies `try_exit`
rejects a mutex owner, exits, and replacement tasks reuse the freed task slot
with clean state; the image checks callback counts and stop/restart handle
reuse. It prints `QEMU-TIMERS-EXIT RESULT: PASS` and exits 0. This is a
functional timer/lifecycle check, not a real-time measurement; the image has
not been executed here.

`qemu-mpu-guard` runs two tasks on 128-byte-aligned 4 KiB stacks and checks that
the MPU is enabled and region 0 matches the running task's 128-byte guard. Task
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
running. The shell also owns a static event group and software timer handle:
`event set/clear/wait/status` drives latched bits with optional bounded waits,
`timer start <ticks> [periodic]`/`timer stop` arms or stops the shell timer and
`timers` lists bound slots, and `watchdog register/kick/unregister` manages the
shell task's watchdog entry. CPU ticks are attributed at each `PendSV` switch
to the outgoing task or idle; `tasks` reports each task's ticks and share plus
idle, so the heartbeat/worker/demo tasks and idle should all show nonzero counts
after a short run. Echo stops once the 64-byte line buffer is full; excess
printable bytes are counted but not echoed, and backspace discards excess bytes
before erasing visible text. The automated serial test runs QEMU with
`-icount shift=0,sleep=off`, paces input bytes 2 ms apart, waits for each
reply, checks the event/timer/watchdog replies, demo progress, `reboot` back to
a working prompt, and `shutdown` exiting QEMU with status 0 (within the overall
30 s timeout). The interactive `tools/run_shell.ps1` helper does not pass
`-icount`. These are expected behaviors, not measurements; the serial transcript
has not been observed here.

## Planned benchmark work (not started)

After QEMU verification, the intended measurements are:

- SysTick interrupt entry/exit latency and worst-case handler duration.
- Context-switch cost (PendSV entry/exit and scheduler selection).
- Urgent Timer1 response time inside a kernel `BASEPRI` critical section.
- `nano-rx` runtime per-task stack high-water marks from the fill pattern and
  idle CPU share under representative serial traffic.
- Timer expiry jitter and wake-up latency under `-icount` virtual time and on
  physical Cortex-M4 hardware.
