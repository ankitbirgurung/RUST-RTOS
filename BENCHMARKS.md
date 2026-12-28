# NANO-RX Size and Performance Measurements (v1.1.0)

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
| Measurement date | 2026-12-28 |

**No QEMU run was performed for v1.1.0 in this environment.** All numbers
below are static image measurements made on the host. Runtime timing figures
are nominal calculations, not observations. The user reported that an external
QEMU 8.2.2 run on commit `d4fe6db` (the prior stage) passed all ten exit-based
images then present (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and
`qemu-capi`) three runs each. That run predates v0.1.0, v0.2.0, v1.0.0, and
v1.1.0, including the BASEPRI priority model, ABI v2/v3/v4/v5,
events/timeouts, software timers/task exit, MPU guards, watchdog reset, robot
motor demo, safe state, simulated robot, persistent black box, async executor,
the product shell commands, and the new images. The current v1.1.0 images are
**NOT RUN** here or externally. In particular, the per-task CPU
ticks/percentages and fill-pattern stack peaks that `nano-rx` `tasks` prints
have not been observed here, and no interrupt-latency or real-time figure is
claimed from QEMU or hardware.

## Method

`tools/build.ps1` builds the twenty-three QEMU firmware images and writes an ELF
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
   `qemu-mpu-guard.elf`, `qemu-mpu-recursion.elf`,
   `qemu-mpu-local-arrays.elf`, `qemu-watchdog.elf`, `robot_motor.elf`,
   `qemu-safe-state.elf`, `qemu-robot.elf`, and `qemu-blackbox.elf`.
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

## Final v1.1.0 static measurements (all 23 images, QEMU NOT RUN)

These are the final static measurements after all v1.1.0 items and the version
bump, built from the release tree on 2026-12-28. They are host-side static
image measurements only; no runtime or real-time claim is made.

### Section breakdown

| Image | `.vector_table` | `.text` | `.rodata` | `.data` | `.bss` | `.uninit` | Flat `.bin` | ELF on disk |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `qemu-m3` | 192 | 19024 | 4412 | 108 | 2600 | 0 | 23736 (`0x5CB8`) | 585864 |
| `qemu-preempt-yield` | 192 | 18096 | 4092 | 108 | 10820 | 0 | 22488 (`0x57D8`) | 556612 |
| `qemu-preempt-slice` | 192 | 18328 | 4232 | 108 | 10812 | 0 | 22860 (`0x594C`) | 558164 |
| `qemu-preempt-sleep` | 192 | 18036 | 4140 | 108 | 10832 | 0 | 22476 (`0x57CC`) | 560992 |
| `qemu-preempt-overflow` | 192 | 17512 | 3912 | 112 | 10792 | 0 | 21728 (`0x54E0`) | 552892 |
| `qemu-preempt-priority` | 192 | 18612 | 4120 | 112 | 19060 | 0 | 23036 (`0x59FC`) | 567952 |
| `qemu-preempt-mutex` | 192 | 21040 | 4108 | 140 | 19528 | 0 | 25480 (`0x6388`) | 612112 |
| `qemu-preempt-queue` | 192 | 19436 | 4068 | 108 | 10860 | 0 | 23804 (`0x5CFC`) | 596404 |
| `qemu-preempt-isr-sleep` | 192 | 18548 | 4044 | 108 | 10824 | 0 | 22892 (`0x596C`) | 579840 |
| `nano-rx` | 192 | 35452 | 7576 | 128 | 28748 | 3384 | 43348 (`0xA954`) | 882848 |
| `qemu-capi` | 192 | 29944 | 3928 | 108 | 15360 | 0 | 34172 (`0x857C`) | 704548 |
| `qemu-irq-priority` | 192 | 23360 | 4100 | 120 | 11356 | 0 | 27772 (`0x6C7C`) | 691312 |
| `qemu-async-exec` | 192 | 18904 | 4188 | 108 | 6740 | 0 | 23392 (`0x5B60`) | 598192 |
| `qemu-events-timeouts` | 192 | 22988 | 4024 | 120 | 10828 | 0 | 27324 (`0x6ABC`) | 669932 |
| `qemu-timers-exit` | 192 | 20904 | 4048 | 124 | 18992 | 0 | 25268 (`0x62B4`) | 630880 |
| `qemu-mpu-guard` | 192 | 18016 | 3896 | 108 | 10796 | 0 | 22212 (`0x56C4`) | 561464 |
| `qemu-mpu-recursion` | 192 | 17676 | 3936 | 108 | 7212 | 0 | 21912 (`0x5598`) | 561768 |
| `qemu-mpu-local-arrays` | 192 | 18316 | 4120 | 108 | 7216 | 4 | 22736 (`0x58D0`) | 567468 |
| `qemu-watchdog` | 192 | 18256 | 3952 | 112 | 11300 | 4 | 22512 (`0x57F0`) | 571088 |
| `robot_motor` | 192 | 18588 | 4232 | 108 | 6704 | 0 | 23120 (`0x5A50`) | 566648 |
| `qemu-safe-state` | 192 | 18820 | 4188 | 108 | 6704 | 8 | 23308 (`0x5B0C`) | 574040 |
| `qemu-robot` | 192 | 17772 | 3488 | 108 | 2592 | 0 | 21560 (`0x5438`) | 534164 |
| `qemu-blackbox` | 192 | 23728 | 4672 | 108 | 2592 | 888 | 28700 (`0x701C`) | 592832 |

The flat `.bin` is the code-region image:
`.vector_table + .text + .rodata + .data` (the `.data` load image lives in the
code region and is copied to RAM at boot). ELF sizes include DWARF debug
information and symbol tables from `debug = true` and should not be compared
with the 4 MiB code region. The final stripped product ELF and package size
are recorded by `tools/package.ps1` and summarized below.

### Size summary

| Image | Flash (`.bin`) | Static RAM (`.data` + `.bss` + `.uninit`) | RAM free before stack (of 4194304) | Code region used | Code region free | `llvm-size -B` text | data | bss | dec |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `qemu-m3` | 23736 | 2708 | 4191596 | 23736 | 4170568 | 23628 | 108 | 2600 | 26336 |
| `qemu-preempt-yield` | 22488 | 10928 | 4183376 | 22488 | 4171816 | 22380 | 108 | 10820 | 33308 |
| `qemu-preempt-slice` | 22860 | 10920 | 4183384 | 22860 | 4171444 | 22752 | 108 | 10812 | 33672 |
| `qemu-preempt-sleep` | 22476 | 10940 | 4183364 | 22476 | 4171828 | 22368 | 108 | 10832 | 33308 |
| `qemu-preempt-overflow` | 21728 | 10904 | 4183400 | 21728 | 4172576 | 21616 | 112 | 10792 | 32520 |
| `qemu-preempt-priority` | 23036 | 19172 | 4175132 | 23036 | 4171268 | 22924 | 112 | 19060 | 42096 |
| `qemu-preempt-mutex` | 25480 | 19668 | 4174636 | 25480 | 4168824 | 25340 | 140 | 19528 | 45008 |
| `qemu-preempt-queue` | 23804 | 10968 | 4183336 | 23804 | 4170500 | 23696 | 108 | 10860 | 34664 |
| `qemu-preempt-isr-sleep` | 22892 | 10932 | 4183372 | 22892 | 4171412 | 22784 | 108 | 10824 | 33716 |
| `nano-rx` | 43348 | 32260 | 4162044 | 43348 | 4150956 | 43220 | 128 | 32132 | 75480 |
| `qemu-capi` | 34172 | 15468 | 4178836 | 34172 | 4160132 | 34064 | 108 | 15360 | 49532 |
| `qemu-irq-priority` | 27772 | 11476 | 4182828 | 27772 | 4166532 | 27652 | 120 | 11356 | 39128 |
| `qemu-async-exec` | 23392 | 6848 | 4187456 | 23392 | 4170912 | 23284 | 108 | 6740 | 30132 |
| `qemu-events-timeouts` | 27324 | 10948 | 4183356 | 27324 | 4166980 | 27204 | 120 | 10828 | 38152 |
| `qemu-timers-exit` | 25268 | 19116 | 4175188 | 25268 | 4169036 | 25144 | 124 | 18992 | 44260 |
| `qemu-mpu-guard` | 22212 | 10904 | 4183400 | 22212 | 4172092 | 22104 | 108 | 10796 | 33008 |
| `qemu-mpu-recursion` | 21912 | 7320 | 4186984 | 21912 | 4172392 | 21804 | 108 | 7212 | 29124 |
| `qemu-mpu-local-arrays` | 22736 | 7328 | 4186976 | 22736 | 4171568 | 22628 | 108 | 7220 | 29956 |
| `qemu-watchdog` | 22512 | 11416 | 4182888 | 22512 | 4171792 | 22400 | 112 | 11304 | 33816 |
| `robot_motor` | 23120 | 6812 | 4187492 | 23120 | 4171184 | 23012 | 108 | 6704 | 29824 |
| `qemu-safe-state` | 23308 | 6820 | 4187484 | 23308 | 4170996 | 23200 | 108 | 6712 | 30020 |
| `qemu-robot` | 21560 | 2700 | 4191604 | 21560 | 4172744 | 21452 | 108 | 2592 | 24152 |
| `qemu-blackbox` | 28700 | 3588 | 4190716 | 28700 | 4165604 | 28592 | 108 | 3480 | 32180 |

Notes:

- `llvm-size -B` includes `.vector_table` and `.rodata` in `text`; its `bss`
  column combines `.bss` and `.uninit` (so `nano-rx` shows 32132,
  `qemu-blackbox` shows 3480, `qemu-safe-state` shows 6712,
  `qemu-mpu-local-arrays` shows 7220, and `qemu-watchdog` shows 11304).
- `.data` is the kernel `DIAGNOSTICS` block (108 bytes) plus nonzero-initialized
  image state: `qemu-preempt-overflow` and `qemu-preempt-priority` add a 4-byte
  atomic (112 bytes); `qemu-preempt-mutex` adds four 8-byte static mutexes
  (140 bytes); `qemu-timers-exit` adds an 8-byte mutex and two 4-byte
  `SoftwareTimer` handles (124 bytes); `qemu-events-timeouts` adds an 8-byte
  mutex and a 4-byte timer handle (120 bytes); `qemu-irq-priority` adds an
  8-byte mutex and a 4-byte timer handle (120 bytes); `nano-rx` adds the
  8-byte `BLACKBOX_LOCK` mutex, the 4-byte `SHELL_TIMER` handle, and the
  8-byte `DEMO_LOCK` mutex (128 bytes); and `qemu-watchdog` adds a 4-byte
  task-ID atomic (112 bytes).
- Five images have `.uninit`: `nano-rx` 3,384 bytes (`BlackBox<64>` 3,380
  bytes + 4-byte demo stage), `qemu-blackbox` 888 bytes (capacity-16 black box
  884 bytes + 4-byte stage), `qemu-safe-state` 8 bytes (stage/reason),
  `qemu-mpu-local-arrays` 4 bytes (stage), and `qemu-watchdog` 4 bytes (reset
  marker). Every other image has `.uninit = 0`.
- `qemu-mpu-recursion` and `qemu-mpu-local-arrays` each have a 4,096-byte
  guarded task stack plus a 512-byte (128-word) sentinel region immediately
  below the guard in `.bss`; `qemu-mpu-local-arrays` also has a 4-byte
  `.uninit` stage word.
- Static RAM is measured exactly from the ELF sections. "RAM free before stack"
  is `4194304 - static RAM`; it is the space above static data and is not a
  claim that all of it is safe for stack use.
- The ELFs are dominated by DWARF debug information and symbol tables; they
  should not be compared with the code-region capacity.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.

### Packaged product image

`tools/package.ps1` rebuilds `nano-rx` with `--remap-path-prefix`, strips debug
sections, verifies no local user/repository path remains, and writes the
release archive:

| Artifact | Size | SHA-256 |
| --- | ---: | --- |
| Stripped `nano-rx.elf` | 159,112 bytes | `358af01499b89b82f36cebddfe984ee997602ca70fa3e8ced115fb08fd3591e4` |
| `nano-rx-v1.1.0.zip` (ELF + licenses + `RUNNING.md`) | 44,997 bytes | `3e11c261cfcc47f8d1fcb0328ea3a01a0a59d4f11c3668362b8eca8afa4133de` |

The stripped ELF still carries its ELF headers and symbol/relocation metadata,
so its file size is not the flash image size; the `.bin` sizes in the tables
above are the code-region images. The packaged ELF is built from the same
sources and profile as the `.bin` above and contains no DWARF debug sections.

### Section addresses (VMA; .data also shows its LMA in the code region)

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4B10` | `0x2000_0000` / `0x0000_5C4C` | `0x2000_0200` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4770` | `0x2000_0000` / `0x0000_576C` | `0x2000_0200` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4858` | `0x2000_0000` / `0x0000_58E0` | `0x2000_0200` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4734` | `0x2000_0000` / `0x0000_5760` | `0x2000_0200` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4528` | `0x2000_0000` / `0x0000_5470` | `0x2000_0200` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4974` | `0x2000_0000` / `0x0000_598C` | `0x2000_0200` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00C0` | `0x0000_52F0` | `0x2000_0000` / `0x0000_62FC` | `0x2000_0200` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4CAC` | `0x2000_0000` / `0x0000_5C90` | `0x2000_0200` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4934` | `0x2000_0000` / `0x0000_5900` | `0x2000_0200` |
| `nano-rx` | `0x0000_0000` | `0x0000_00C0` | `0x0000_8B3C` | `0x2000_0000` / `0x0000_A8D4` | `0x2000_0200` |
| `qemu-capi` | `0x0000_0000` | `0x0000_00C0` | `0x0000_75B8` | `0x2000_0000` / `0x0000_8510` | `0x2000_0200` |
| `qemu-irq-priority` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5C00` | `0x2000_0000` / `0x0000_6C04` | `0x2000_0200` |
| `qemu-async-exec` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4A98` | `0x2000_0000` / `0x0000_5AF4` | `0x2000_0200` |
| `qemu-events-timeouts` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5A8C` | `0x2000_0000` / `0x0000_6A44` | `0x2000_0200` |
| `qemu-timers-exit` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5268` | `0x2000_0000` / `0x0000_6238` | `0x2000_0200` |
| `qemu-mpu-guard` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4720` | `0x2000_0000` / `0x0000_5658` | `0x2000_0200` |
| `qemu-mpu-recursion` | `0x0000_0000` | `0x0000_00C0` | `0x0000_45CC` | `0x2000_0000` / `0x0000_552C` | `0x2000_0200` |
| `qemu-mpu-local-arrays` | `0x0000_0000` | `0x0000_00C0` | `0x0000_484C` | `0x2000_0000` / `0x0000_5864` | `0x2000_0200` |
| `qemu-watchdog` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4810` | `0x2000_0000` / `0x0000_5780` | `0x2000_0200` |
| `robot_motor` | `0x0000_0000` | `0x0000_00C0` | `0x0000_495C` | `0x2000_0000` / `0x0000_59E4` | `0x2000_0200` |
| `qemu-safe-state` | `0x0000_0000` | `0x0000_00C0` | `0x0000_4A44` | `0x2000_0000` / `0x0000_5AA0` | `0x2000_0200` |
| `qemu-robot` | `0x0000_0000` | `0x0000_00C0` | `0x0000_462C` | `0x2000_0000` / `0x0000_53CC` | `0x2000_0200` |
| `qemu-blackbox` | `0x0000_0000` | `0x0000_00C0` | `0x0000_5D70` | `0x2000_0000` / `0x0000_6FB0` | `0x2000_0200` |

### Static stack reservations

Every image links the preemptive runtime cell, which contains the built-in idle
stack: 384 words total (1,536 bytes = 128-word/512-byte MPU guard + 256-word
idle slice including its canary). Preemptive task stacks are 512-byte aligned
and statically sized in `.bss`; each includes its own 128-word (512-byte)
no-access MPU guard at the low end and a canary word at word 128. Main stack
(MSP) space is not a fixed reservation: it grows down from `0x2040_0000`
toward `__ebss`.
| Image | Static task stacks | Idle stack | Total static stack | Main-stack headroom | Notes |
| --- | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 0 | 1536 | 1536 | 4191596 | Cooperative tasks share MSP; runtime cell still contains the idle stack |
| `qemu-preempt-yield` | 2 x 4096 = 8192 | 1536 | 9728 | 4183376 | Two 4 KiB task stacks |
| `qemu-preempt-slice` | 2 x 4096 = 8192 | 1536 | 9728 | 4183384 | Two 4 KiB task stacks |
| `qemu-preempt-sleep` | 2 x 4096 = 8192 | 1536 | 9728 | 4183364 | Two 4 KiB task stacks |
| `qemu-preempt-overflow` | 2 x 4096 = 8192 | 1536 | 9728 | 4183400 | Two 4 KiB task stacks |
| `qemu-preempt-priority` | 4 x 4096 = 16384 | 1536 | 17920 | 4175132 | Four 4 KiB task stacks |
| `qemu-preempt-mutex` | 4 x 4096 = 16384 | 1536 | 17920 | 4174636 | Four 4 KiB task stacks |
| `qemu-preempt-queue` | 2 x 4096 = 8192 | 1536 | 9728 | 4183336 | Two 4 KiB task stacks |
| `qemu-preempt-isr-sleep` | 2 x 4096 = 8192 | 1536 | 9728 | 4183372 | Two 4 KiB task stacks |
| `nano-rx` | 6 x 4096 = 24576 | 1536 | 26112 | 4162044 | Shell, heartbeat, worker, demo producer, demo consumer, robot |
| `qemu-capi` | 2 x 4096 + 2 x 1024 + 2 x 832 = 11904 | 1536 | 13440 | 4178836 | LOW/HIGH 4 KiB; ephemeral/holder 256 words; minimum-stack task and validation stack 208 words (128 guard + 80 usable) |
| `qemu-irq-priority` | 2 x 4096 = 8192 | 1536 | 9728 | 4182828 | One task stack plus one reserved for the urgent-spawn rejection check |
| `qemu-async-exec` | 1 x 4096 = 4096 | 1536 | 5632 | 4187456 | One executor task stack |
| `qemu-events-timeouts` | 2 x 4096 = 8192 | 1536 | 9728 | 4183356 | HIGH/LOW |
| `qemu-timers-exit` | 4 x 4096 = 16384 | 1536 | 17920 | 4175188 | Initial LOW/controller pair plus two replacement stacks |
| `qemu-mpu-guard` | 2 x 4096 = 8192 | 1536 | 9728 | 4183400 | Two 4 KiB task stacks |
| `qemu-mpu-recursion` | 1 x 4096 = 4096 | 1536 | 5632 | 4186984 | One task stack with a 128-word (512-byte) sentinel region below the guard |
| `qemu-mpu-local-arrays` | 1 x 4096 = 4096 | 1536 | 5632 | 4186976 | One task stack with a 128-word (512-byte) sentinel region below the guard; 4-byte `.uninit` stage word separate |
| `qemu-watchdog` | 2 x 4096 = 8192 | 1536 | 9728 | 4182888 | Keeper and critical tasks; 4-byte `.uninit` marker separate |
| `robot_motor` | 1 x 4096 = 4096 | 1536 | 5632 | 4187492 | One 4 KiB control task stack |
| `qemu-safe-state` | 1 x 4096 = 4096 | 1536 | 5632 | 4187484 | One 4 KiB watchdog task stack; 8-byte `.uninit` stage/reason words separate |
| `qemu-robot` | 0 | 1536 | 1536 | 4191604 | Single-threaded scenario on MSP; runtime cell still contains the idle stack |
| `qemu-blackbox` | 0 | 1536 | 1536 | 4190716 | Single-threaded scenario on MSP; runtime cell still contains the idle stack; `.uninit` black box separate |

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
| `qemu-m3.bin` | `690388fdc46b41793d1fbb2906b0ea28786335941956c1df29c6b307999538c4` |
| `qemu-preempt-yield.bin` | `82e3dfa8862c444cc08675c465ef6142d0b3a0d10400b5c22bd0aa090922024c` |
| `qemu-preempt-slice.bin` | `9912d67ac87b9415153803f995315b098ed5d7f11b5261e9a28d9c47d9eada21` |
| `qemu-preempt-sleep.bin` | `038bdd92550485b6ff6d17426ab069153c4223d2df5a92884553af6bf1aa338b` |
| `qemu-preempt-overflow.bin` | `8003068490632199181f1c8f26eef94aeb4a62e9049e94e12c48598975088551` |
| `qemu-preempt-priority.bin` | `078b8c5b283b297e5c6d8b39b5928b8008a8c3a4f59d01a66746e10432dd6dee` |
| `qemu-preempt-mutex.bin` | `03cc8036b29b0873ef040aa4724c50738067de405d6b90761c64e864f6f67b01` |
| `qemu-preempt-queue.bin` | `91dff87b95353248f3d9d8489ea4b8b71d540d8ce8a9483c4cdc2d00c975ba58` |
| `qemu-preempt-isr-sleep.bin` | `266f358efeacb3a0437ec3b3e39eaa8da08fe6d15975cbc54c1b905222043edf` |
| `nano-rx.bin` | `1942d56322ddaad9248cf2a916fc488c480d17bc5e4ac6bde0e5c17c0c71818e` |
| `qemu-capi.bin` | `dfd2ffdfc80f5b37d1ab87f279205b8e039c3434a0146ca7788191d3136362ce` |
| `qemu-irq-priority.bin` | `3f5c805d1fb3e9bed35c2782179079209a95477e373c91897ba5e7c99917082e` |
| `qemu-async-exec.bin` | `294b359fed97131b290b712bf4c820108ff2ec18f4590c004ae5178407de271f` |
| `qemu-events-timeouts.bin` | `b74e1b8615a5a6af8d48ac9f17431946b966c642f414570e32f903b8624ae311` |
| `qemu-timers-exit.bin` | `f711fd7511581b23b42bab53534b2833ad7c69592085f94d8402e0ca5c05bfed` |
| `qemu-mpu-guard.bin` | `04548c0b99e0254ae77ca338273d8de10f4102766881b0ba5791e8dd391d2948` |
| `qemu-mpu-recursion.bin` | `a2ad35d2199a1da67c3297cdfa5daf593111882c052e46e521f005e20a7802bd` |
| `qemu-mpu-local-arrays.bin` | `1a6bab6121364f072084a6576ec20560591b294d6252b4adefc556f5e3296b6a` |
| `qemu-watchdog.bin` | `5c279adb4f5efe67f942518a2d24fd50d9ee3b61b87db1f235a497752fe944e8` |
| `robot_motor.bin` | `920952f4e55368d0914bec44ebaa351d152343d2c1c5af0ffdfe70ceb83aa138` |
| `qemu-safe-state.bin` | `adb0c4bbe3ccc25a8c01c068972aeb54896b2bfe2096686136219b61ce8dbeff` |
| `qemu-robot.bin` | `ddefef69957d6de040837f5290c082f1fa14c60b4246b2bad419a6794e1a3f84` |
| `qemu-blackbox.bin` | `55e7abf5c234db340acccfb0bba74fe77c664e8c23fd994a1a61117ac7330f17` |

The hashes identify the binaries built for this report; they will change
whenever source, linker inputs, or toolchain versions change. QEMU runs the
`.elf` files, not these `.bin` files. The incremental item logs
(`target/build-item3.log` through `target/build-item8.log`) are historical;
the tables above are the final v1.1.0 refresh.

### Black-box memory and CPU cost

The product black box is a fixed-capacity ring in persistent `.uninit` RAM:

| Quantity | Value |
| --- | ---: |
| `BlackBox<64>` total | 3,380 bytes |
| Header | 52 bytes |
| Record | 52 bytes |
| Capacity | 64 records |
| `.uninit` with demo stage word | 3,384 bytes |
| Header CRC bytes (`HEADER_CRC_BYTES`) | 46 |
| Record CRC bytes (`RECORD_CRC_BYTES`) | 52 |
| Append push CRC bytes (header + record) | 98 |
| Worst-case full-ring push CRC bytes (header + 64 records) | 3,374 |

The CPU cost is reported only as bounded CRC work: an append pushes one record
and re-protects the header (98 bytes), and a full-ring push may rewrite all 64
records plus the header (46 + 64 * 52 = 3,374 bytes). No runtime CPU time,
jitter, or interrupt-impact figure is claimed because QEMU is `NOT RUN` here.

`qemu-blackbox` uses a capacity-16 box: header 52 + 16 * 52 = 884 bytes, plus
a 4-byte stage marker, for 888 bytes of `.uninit`.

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
the public ABI (ABI version 5): LOW (priority 1) and HIGH (priority 3) on 4 KiB
stacks, MIN (priority 0) on a 208-word minimum stack (128 MPU guard words + 80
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
version (5), requires MIN's flag, the urgent-context check flag, the Timer0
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

`qemu-mpu-guard` runs two tasks on 512-byte-aligned 4 KiB stacks and checks that
the MPU is enabled and region 0 matches the running task's 512-byte guard. Task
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

`qemu-mpu-local-arrays` runs one task on a 512-byte-aligned 4 KiB stack with a
128-word (512-byte) sentinel below the guard. Across resets driven by a 4-byte
`.uninit` stage word, it recurses with local byte arrays of 8, 16, 32, 64, 128,
192, and 256 bytes, writing every array, and requires each stage to fault in
`MemManage` with `DACCVIOL`/`MMARVALID` and `MMFAR` inside the 512-byte guard
while the sentinel stays unchanged. It prints `QEMU-MPU-LOCAL-ARRAYS RESULT:
PASS` and exits 0 after the 256-byte stage. This is a functional guard-coverage
check, not a real-time measurement; the image has not been executed here.

`qemu-safe-state` uses four boots connected by `.uninit` stage/reason words to
check the safe-state hook and zero motor output at boot, after emergency stop,
command timeout, a real UsageFault, a panic, a watchdog expiry, and reset. It
prints `QEMU-SAFE-STATE RESULT: PASS` and exits 0. This is a functional
safe-state check; the image has not been executed here.

`qemu-robot` runs the shared deterministic two-wheeled robot/controller for 30
steps from 800 mm and checks the fixed checksum `0x3A67_8A06`, final distance
505 mm, left position 295, non-zero outputs, and that a distance-sensor fault
latches `Fault` with zero outputs. It prints `QEMU-ROBOT RESULT: PASS` and
exits 0. This is a deterministic functional check, not a real-time or motion
prediction claim; the image has not been executed here.

`qemu-blackbox` uses the 1 ms tick only for recording steps. First boot records
8 normal steps plus one sensor-fault step (storing the pre-step safety state in
each record) into a capacity-16 `.uninit` black box and freezes it; second boot
restores it across reset, verifies records/freeze reason and the recorded
pre-step safety state, exact replay, a changed gain first difference at index
0, and dump formatting. It prints `QEMU-BLACKBOX RESULT: PASS` and exits 0.
This is a functional persistence and replay check; the image has not been
executed here.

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
worker task (priority 1) sleeps 40 ticks, the demo producer/consumer tasks
(priority 2) sleep 20 ticks while stopped and pace consumption at 2 ticks while
running, and the robot task (priority 1) runs every 5 ticks, recording each
step into the persistent `BlackBox<64>` in `.uninit`. The shell also owns a
static event group and software timer handle:
`event set/clear/wait/status` drives latched bits with optional bounded waits,
`timer start <ticks> [periodic]`/`timer stop` arms or stops the shell timer and
`timers` lists bound slots, `watchdog register/kick/unregister` manages the
shell task's watchdog entry, and `blackbox`/`blackbox dump`/`blackbox clear`/
`blackbox demo` print the persistent dump, clear a failure record so the robot
runs again, or run the driving sensor-failure, crash, reboot, and dump
sequence. CPU ticks are attributed at each `PendSV` switch
to the outgoing task or idle; `tasks` reports each task's ticks and share plus
idle, so the heartbeat/worker/demo tasks and idle should all show nonzero counts
after a short run. Echo stops once the 64-byte line buffer is full; excess
printable bytes are counted but not echoed, and backspace discards excess bytes
before erasing visible text. The automated serial test runs QEMU with
`-icount shift=0,sleep=off`, paces input bytes 2 ms apart, waits for each
reply, checks the event/timer/watchdog replies, `blackbox clear`, a long run
that wraps the 64-record ring and replays the captured dump, demo progress,
`reboot` back to a working prompt with an unfrozen black box, and `shutdown`
exiting QEMU with status 0 (within the overall 30 s timeout). It also runs
`tools/blackbox_demo.ps1` and replays the captured demo dump, requiring every
record to match. The interactive `tools/run_shell.ps1` helper does not pass
`-icount`. These are expected behaviors, not measurements; the serial transcript
has not been observed here.

## Planned benchmark work (not started)

After QEMU verification, the intended measurements are:

- SysTick interrupt entry/exit latency and worst-case handler duration.
- Context-switch cost (PendSV entry/exit and scheduler selection).
- Urgent Timer1 response time inside a kernel `BASEPRI` critical section.
- `nano-rx` runtime per-task stack high-water marks from the fill pattern and
  idle CPU share under representative serial traffic.
- Black-box append/full-ring push wall/virtual CPU cost, interrupt impact, and
  replay runtime once QEMU execution is available.
- Timer expiry jitter and wake-up latency under `-icount` virtual time and on
  physical Cortex-M4 hardware.

## v1.2 firmware feature split (QEMU NOT RUN)

Static release measurements of `nano-rx` built for `thumbv7em-none-eabihf`
with `--no-default-features` and only the listed features, so `selftests`,
`usb-storage` and `capi` are absent. `shell`, `robot` and `capi` are off by
default. Sizes are in bytes; static RAM is `.data + .bss + .uninit`.

| Variant | Features | Flash (.bin) | `.text` | `.rodata` | `.data` | `.bss` | `.uninit` | Static RAM |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| no features | `firmware` | 11,880 | 9,044 | 2,536 | 108 | 11,296 | 0 | 11,404 |
| shell only | `firmware,shell` | 29,504 | 23,784 | 5,408 | 120 | 24,180 | 0 | 24,300 |
| robot only | `firmware,robot` | 17,424 | 14,488 | 2,628 | 116 | 15,396 | 3,384 | 18,896 |
| shell + robot | `firmware,shell,robot` | 35,240 | 28,248 | 6,672 | 128 | 28,280 | 3,384 | 31,792 |

`arm-none-eabi-nm` symbol checks on those ELFs:

- No-features: no `task_shell`, demo tasks, `STACK_SHELL`, shell parser
  (`kernel5shell`), UART RX queue/handler (`uart_rx::RX_QUEUE`,
  `uart_rx::handle_interrupt`), `robot_task`, `robot_safe_stop`,
  `STACK_ROBOT`, `blackbox_app`, or `BLACKBOX` symbols.
- Shell only: all shell markers present; no robot, safe-stop, black-box or
  robot stack symbols.
- Robot only: `robot_task`, `robot_safe_stop`, `STACK_ROBOT`, `blackbox_app`,
  `kernel8blackbox` and `BLACKBOX` present; no shell markers or UART RX queue.
- Shell + robot: all shell and robot markers present, including
  `robot_safe_stop` and the black-box storage.

The weak `UART0RX` vector alias from the platform vector table remains in every
image; the shell build replaces it with the real handler and owns the RX queue.
QEMU execution of these variants is **NOT RUN** here.
