# NANO-RX v1.2 feature split

The v1.2 firmware is a small core plus optional Cargo features. The kernel and
platform crates forward feature flags to the firmware, so disabled features
compile no code, spawn no tasks, and reserve no static RAM.

## Feature matrix

| Feature | Default | Kernel / platform | Adds |
| --- | --- | --- | --- |
| `firmware` | required for images | — | Bare-metal firmware entry points |
| `shell` | **off** | `kernel/shell` | UART RX task, shell task, line editor/parser, demo producer/consumer tasks, shell command handlers |
| `usb-storage` | **off** | `kernel/usb-storage`, `mps2-an386/usb-storage` | Simulated USB block device, FAT files, and storage task (storage layer added by v1.2 item 3) |
| `robot` | on | `kernel/robot` | Simulated robot task, controller, motors, and safe-stop path |
| `blackbox` | on | `kernel/blackbox` | Persistent robot black box and replay support (implies the kernel robot feature) |
| `capi` | on | optional `capi` dependency | C ABI crate and C demo archive (built only when enabled) |
| `selftests` | on | `kernel/selftests`, `mps2-an386/selftests` | Boot self-test framework and platform cases |

`shell` and `usb-storage` are independent features: enabling either never
enables the other. Commands that need both are compiled only when both are
enabled (v1.2 item 4). A build without `shell` has no shell task, UART RX
task, demo tasks, shell statics, or shell command strings. A build without
`robot` has no robot task or robot stack; a build without `blackbox` has no
`.uninit` black-box storage.

## Build commands

```powershell
# Small core product image (no optional features).
cargo build --release --locked --target thumbv7em-none-eabihf `
  -p qemu-m3 --no-default-features --features firmware --bin nano-rx

# Default product features (robot, blackbox, capi, selftests; no shell/usb).
cargo build --release --locked --target thumbv7em-none-eabihf `
  -p qemu-m3 --features firmware --bin nano-rx

# Full product image used by tools\build.ps1.
cargo build --release --locked --target thumbv7em-none-eabihf `
  -p qemu-m3 --no-default-features `
  --features firmware,shell,usb-storage,robot,blackbox,capi,selftests `
  --bin nano-rx
```

`tools/build.ps1` builds the regression images with the default features and
then rebuilds `nano-rx` with all features enabled.

## ELF verification

`tools/verify_features.ps1` builds each feature combination, copies each ELF
and flat binary to `target/feature-check/`, inspects symbols with `llvm-nm`,
and records section sizes:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\verify_features.ps1
```

The script checks that:

- feature tasks (`task_shell`, `task_demo_producer`, `task_demo_consumer`,
  `robot_task`), shell parser symbols, black-box storage, self-test symbols,
  and C ABI exports appear only in builds that enable them;
- feature-owned static RAM (`STACK_SHELL`, `STACK_DEMO_PRODUCER`,
  `STACK_DEMO_CONSUMER`, `STACK_ROBOT`, `BLACKBOX`) is absent from the core
  build;
- the core image is the smallest product image, and `shell`/`usb-storage` do
  not pull in each other or the robot/black-box/self-test features;
- the C API symbols appear in `qemu-capi` and not in a build without `capi`.

Results from the feature-split commit (all values in bytes; the complete
generated table is written to `target/feature-check/report.md`):

| Variant | Features | Flash (.bin) | `.text` | `.rodata` | `.data` | `.bss` | `.uninit` | Static RAM |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| core | `firmware` | 11,880 | 9,044 | 2,536 | 108 | 11,296 | 0 | 11,404 |
| shell | `firmware,shell` | 29,504 | 23,784 | 5,408 | 120 | 24,180 | 0 | 24,300 |
| usb-storage | `firmware,usb-storage` | 11,880 | 9,044 | 2,536 | 108 | 11,296 | 0 | 11,404 |
| robot | `firmware,robot` | 12,052 | 9,216 | 2,536 | 108 | 15,392 | 0 | 15,500 |
| blackbox | `firmware,robot,blackbox` | 17,608 | 14,672 | 2,628 | 116 | 15,396 | 3,384 | 18,896 |
| selftests | `firmware,selftests` | 20,484 | 16,716 | 3,468 | 108 | 11,300 | 0 | 11,408 |
| shell+usb-storage | `firmware,shell,usb-storage` | 29,504 | 23,784 | 5,408 | 120 | 24,180 | 0 | 24,300 |
| all | all features | 43,436 | 35,512 | 7,604 | 128 | 28,748 | 3,384 | 32,260 |

The `usb-storage` row above is the feature-split baseline: at that commit the
feature flag existed but its storage layer had not yet been added, so the
image matched the core exactly. The final per-build sizes after the storage,
shell-file, and stack/tickless items are recorded in the v1.2 results section
of [BENCHMARKS.md](../BENCHMARKS.md) and [MEMORY.md](../MEMORY.md).

## Notes

- `shell` and `usb-storage` remain off in `firmware`'s default feature set;
  the release build script enables them explicitly for the full product.
- `firmware/build.rs` compiles and links the C ABI demo only when the `capi`
  feature is enabled. Builds without `capi` do not invoke the Arm C toolchain
  and contain no C ABI object.
- `usb-storage` uses a fixed semihosting image file for QEMU (there is no USB
  hardware in QEMU); real USB hardware is not implemented. QEMU execution is
  reported as **NOT RUN** in this environment.
