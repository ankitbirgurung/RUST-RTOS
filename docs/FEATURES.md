# NANO-RX v1.2.0 feature split

The v1.2 firmware is a small core plus optional Cargo features. The kernel and
platform crates forward feature flags to the firmware, so disabled features
compile no code, spawn no tasks, and reserve no static RAM.

## Feature matrix

| Feature | Default | Kernel / platform | Adds |
| --- | --- | --- | --- |
| `firmware` | required for images | — | Bare-metal firmware entry points |
| `shell` | **off** | `kernel/shell` | UART RX task, shell task, line editor/parser, demo producer/consumer tasks, shell command handlers |
| `usb-storage` | **off** | `kernel/usb-storage`, `mps2-an386/usb-storage` | Simulated USB block device, no-heap FAT files, dedicated storage task, and `usb-image` host tool |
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
  `robot_task`), shell parser and USB file-command helper symbols, black-box
  storage, self-test symbols, and C ABI exports appear only in builds that
  enable them;
- feature-owned static RAM (`STACK_SHELL`, `STACK_DEMO_PRODUCER`,
  `STACK_DEMO_CONSUMER`, `STACK_ROBOT`, `STACK_USB_STORAGE`, `BLACKBOX`) is
  absent from the core build;
- the shared `robot_safe_stop` path appears in every build with the robot
  feature and is absent from builds without it;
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
image matched the core exactly. After item 5 (storage on the storage task's
stack, lowest-priority storage task, and the shared robot safe-stop path), the
`usb-storage` build is 59,380 bytes of flash and 16,380 bytes of static RAM;
`shell+usb-storage` is 79,884 / 29,912 and `all` is 93,412 / 37,412. The final
per-build sizes after the stack and tickless items are recorded in the v1.2
results section of [BENCHMARKS.md](../BENCHMARKS.md) and
[MEMORY.md](../MEMORY.md).

## USB storage (item 3)

`usb-storage` adds three pieces without a heap or `std`:

- `kernel::storage` defines the `BlockDevice` sector trait, `Storage<D>` media
  state (`Ejected`/`Mounted`), and allocation-free `list`, `read`, `write`,
  `copy`, `remove`, `mkdir`, and `stats` operations over the `fatfs 0.3.6`
  crate. Paths are bounded, `.`/`..` components are rejected, and directory
  listings hide the FAT `.`/`..` links. Missing, ejected, full, read-only, and
  damaged media return `StorageError` values instead of panicking. A local
  patch in `third_party/fatfs` replaces two corrupted-volume `panic!` paths
  with `Invalid...` I/O errors that map to `StorageError::Damaged`.
- `platforms/mps2-an386/src/usb_disk.rs` implements `BlockDevice` over ARM
  semihosting using one hard-coded host file, `nano-rx-usb.img` (15 bytes,
  NUL-terminated in a static). No API accepts a host path, and the image is
  opened `r+b` so a missing file fails instead of being created. Real USB
  hardware is not implemented; QEMU's MPS2 machine has no USB controller.
- `firmware/src/usb_app.rs` owns a dedicated low-priority storage task and a
  fixed-size request/response protocol. All FAT work runs in that task; clients
  wait on kernel events. The task is spawned only when `usb-storage` is
  enabled.

QEMU measurement: the USB storage task peak stack use is 7.6 KB. The task
reserves a 16 KiB stack including the 512-byte MPU guard. Real USB hardware is
not implemented; the QEMU backend is the fixed semihosting image file above.

Create the simulated stick image on the host with the workspace tool (default
1 MiB, range 64 KiB..1 GiB):

```powershell
cargo run --locked -p usb-image -- .\nano-rx-usb.img 1024
```

The firmware is run with QEMU semihosting enabled
(`-semihosting-config enable=on,target=native`) and the image in the current
directory. The image tool and kernel storage layer are host-tested; QEMU
execution of the simulated stick is **NOT RUN** here because `qemu-system-arm`
is not installed. Real USB hardware is not implemented.

## Shell USB and file commands (item 4)

The shell commands below are parsed only when both `shell` and `usb-storage`
are enabled, and the firmware handlers are compiled under the same condition.
Neither feature enables the other, and the default build has neither.

| Command | Behavior |
| --- | --- |
| `usb insert` | Open `nano-rx-usb.img` and mount its FAT filesystem. |
| `usb eject` | Close and unmount the simulated stick. |
| `usb status` | Show ejected/mounted state and, when mounted, cluster size, total bytes, and free bytes. |
| `ls [path]` | List a directory (root when omitted); directories print with `/`, files with their byte size. Lists are capped at 16 entries with a truncation notice. |
| `cat <path>` | Stream a file to the console in 256-byte chunks, then report the byte count. |
| `write <path> <text>` | Create or replace a file with up to 64 bytes of inline text (the command line itself is capped at 64 bytes). |
| `cp <source> <destination>` | Copy one file; the destination is replaced. |
| `rm <path>` | Remove a file or empty directory. |
| `mkdir <path>` | Create a directory; an existing directory is an error. |

Paths are limited to 48 bytes in one request, `/` separates components, and
FAT short (8.3) names are used because the no-heap `fatfs` build has no long
file names. Failures print the `StorageError` name (for example `NoMedia`,
`Ejected`, `Full`, `Damaged`, `NotFound`) rather than panicking.

The shell task only copies arguments into the fixed request buffer, waits on
kernel events, and prints the response; the dedicated storage task performs
all FAT operations. The parser tests are compiled with and without
`usb-storage` so the commands are rejected when the feature is absent. QEMU
execution of these commands is **NOT RUN** here; host tests exercise the
underlying file operations against a real FAT image.

## File-work isolation and safe motor stops (item 5)

File work is isolated from control and interrupt contexts:

- The `Storage<SemihostingDisk>` value is a local on the `usb_storage_task`
  stack, not a shared static. No other task or interrupt handler can reach the
  filesystem object; clients exchange fixed-size requests and responses
  through the client mutex and kernel events.
- `usb_storage_task` runs at `LOWEST_PRIORITY` (0), below the robot control
  task and worker (1), heartbeat and demo tasks (2), and shell (3). The shell
  blocks on the response event, so file work never extends a shell or control
  task's execution and the robot task can preempt it.
- Client calls reject interrupt context before touching the request/response
  buffers (`preempt::in_interrupt()`), in addition to the mutex's own
  interrupt-context rejection.
- The robot task and black-box code contain no storage calls. In builds without
  `usb-storage`, the ELF verification confirms that no storage, semihosting
  disk, or storage-task symbols are present.

Safe motor stops remain in every robot build:

- Both `robot_task` variants (with and without `blackbox`) call the shared,
  out-of-line `robot_safe_stop` helper whenever a safe-state decision, frozen
  black box, or demo failure stops the simulated motors. `tools/verify_features.ps1`
  requires `robot_safe_stop` in the `robot`, `blackbox`, and `all` ELFs and
  forbids it everywhere else.
- The kernel robot test `every_safe_state_reason_forces_zero_motor_outputs`
  checks every `SafeStateReason` (`Boot`, `EmergencyStop`, `Fault`, `Panic`,
  `WatchdogExpiry`, `Reset`, `CommandTimeout`) forces zero command and output
  while preserving the latched reason.

QEMU execution of these paths remains **NOT RUN** here; the isolation and
safe-stop checks are static, host-tested, and ELF-verified.

## Notes

- `shell` and `usb-storage` remain off in `firmware`'s default feature set;
  the release build script enables them explicitly for the full product.
- `firmware/build.rs` compiles and links the C ABI demo only when the `capi`
  feature is enabled. Builds without `capi` do not invoke the Arm C toolchain
  and contain no C ABI object.
- `usb-storage` uses a fixed semihosting image file for QEMU (there is no USB
  hardware in QEMU); real USB hardware is not implemented. QEMU execution is
  reported as **NOT RUN** in this environment.
