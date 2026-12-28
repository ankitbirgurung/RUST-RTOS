# NANO-RX v1.2 Baseline (before modularization)

Recorded from the v1.1.0 tree at commit `2f94d72` before any v1.2 changes.
The v1.2 work is measured against this baseline so the size and idle-wake
effects of each item can be compared.

## Build environment

| Item | Value |
| --- | --- |
| Commit | `2f94d72` (`main` / `v1.1.0`) |
| Rust | `rustc 1.101.0 (4fe83d837 2026-12-22)` |
| Target | `thumbv7em-none-eabihf` |
| Profile | release (`opt-level = "z"`, LTO, `panic = "abort"`, `debug = true`) |
| QEMU | **NOT RUN** (QEMU executable not installed in this environment) |

## Product image static baseline (`nano-rx`)

| Metric | Baseline |
| --- | ---: |
| Flash image (`.bin`) | 43,348 bytes (`0xA954`) |
| `.vector_table` | 192 bytes |
| `.text` | 35,452 bytes |
| `.rodata` | 7,576 bytes |
| `.data` | 128 bytes |
| `.bss` | 28,748 bytes |
| `.uninit` | 3,384 bytes |
| Static RAM (`.data + .bss + .uninit`) | 32,260 bytes |
| ELF on disk (with DWARF) | 882,848 bytes |
| SHA-256 of `nano-rx.bin` | `1942d56322ddaad9248cf2a916fc488c480d17bc5e4ac6bde0e5c17c0c71818e` |

## Product tasks and stack reservations

Every task stack is a 512-byte-aligned static array with a 512-byte MPU guard
followed by a 4-byte canary and the usable stack. The built-in idle stack is
512-byte aligned and has a 512-byte guard plus 1,024 usable bytes.

| Task / context | Priority | Configured stack (usable + guard) | Configured total |
| --- | ---: | --- | ---: |
| `shell` | 3 | 3,584 + 512 bytes | 4,096 bytes |
| `heartbeat` | 2 | 3,584 + 512 bytes | 4,096 bytes |
| `worker` | 1 | 3,584 + 512 bytes | 4,096 bytes |
| `demo_producer` | 2 | 3,584 + 512 bytes | 4,096 bytes |
| `demo_consumer` | 2 | 3,584 + 512 bytes | 4,096 bytes |
| `robot` | 1 | 3,584 + 512 bytes | 4,096 bytes |
| built-in idle | below all | 1,024 + 512 bytes | 1,536 bytes |
| **Total task/idle stacks** | | | **26,112 bytes** |

The product image has six tasks plus the idle context. The `tasks` shell
command reports fill-pattern stack peaks (`stack=used/total`) and the idle
context now also reports `switches=` (the number of task-to-idle transitions),
so both stack peaks and idle wake-ups can be captured from a QEMU run.

## Runtime baseline (stack peaks and idle wake-ups)

**NOT RUN.** QEMU (`qemu-system-arm`) is not installed in this environment, so
no firmware execution transcript exists and no runtime stack peak or idle
wake-up count is claimed as measured.

The baseline instrumentation is:

- Stack peaks: each usable stack is filled with `0xA5A5_A5A5` at spawn and
  scanned by `preempt::task_info`; `nano-rx` prints the per-task peak from
  `tasks` as `stack=<used>/<total> words`.
- Idle wake-ups: the idle context runs `WFI` and the periodic 1 ms SysTick
  wakes it every tick while all tasks are sleeping (nominal 1,000 wake-ups per
  second of idle time in the v1.1.0 design). `nano-rx` `tasks` prints the
  cumulative `switches=` count; the runtime's `preempt::idle_switches()` API
  exposes the same counter to tests.

When QEMU becomes available, record `tasks` output after boot, after a long
idle period, and after each feature variant, and replace the `NOT RUN` markers
in the v1.2 documentation with the observed values.

## All-image static baseline

The complete v1.1.0 baseline for all 23 images is preserved in
[BENCHMARKS.md](../BENCHMARKS.md) and [MEMORY.md](../MEMORY.md). The product
image values above are the comparison point for the v1.2 feature split.
