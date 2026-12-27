# NANO-RX Memory Map (Milestone 5)

## QEMU MPS2 AN386 memory

The single firmware target is the QEMU **MPS2 AN386** machine, built as ten
images (`qemu-m3`, `qemu-preempt-yield`, `qemu-preempt-slice`,
`qemu-preempt-sleep`, `qemu-preempt-overflow`, `qemu-preempt-priority`,
`qemu-preempt-mutex`, `qemu-preempt-queue`, `qemu-preempt-isr-sleep`, and
`qemu-shell`). It is an Arm Cortex-M4 board model, not an STM32 and not an x86
386.

| Region | Address range | Size | Use |
| --- | --- | --- | --- |
| ZBT SSRAM1 (code) | `0x0000_0000` - `0x003F_FFFF` | 4 MiB | Vector table, `.text`, `.rodata`, and `.data` load image. QEMU loads the ELF here. |
| ZBT SSRAM2&3 (RAM) | `0x2000_0000` - `0x203F_FFFF` | 4 MiB | `.data`, `.bss`, `.uninit`, main stack, and static preemptive task/idle stacks. |

The `qemu-shell` image adds no new memory region: its three 4 KiB task stacks,
the 1 KiB idle stack, the 64-entry UART RX queue, and the fixed 64-byte shell
line buffer all live in `.bss`.

- Initial MSP: `0x2040_0000` (`ORIGIN(RAM) + LENGTH(RAM)`).
- Vector table: 16 core exceptions + 32 external interrupts = 48 entries
  (`0x00c0` bytes).
- The map is defined by `platforms/mps2-an386/memory.x` and documented in
  QEMU's `docs/system/arm/mps2.rst` and `hw/arm/mps2.c` (AN386 image).

## Linker configuration

```ld
/* platforms/mps2-an386/memory.x */
MEMORY
{
  FLASH : ORIGIN = 0x00000000, LENGTH = 4M
  RAM   : ORIGIN = 0x20000000, LENGTH = 4M
}
```

- `firmware/build.rs` copies `platforms/mps2-an386/memory.x` and `device.x` into
  Cargo's `OUT_DIR` and adds that directory to the linker search path. The
  `cortex-m-rt` dependency enables the `device` feature so `link.x` includes
  that `device.x`, which supplies weak aliases for the 32 MPS2 external
  interrupts.
- `.cargo/config.toml` passes `-C link-arg=-Tlink.x` for
  `thumbv7em-none-eabihf`.

`link.x` derives:

- `_stack_start = ORIGIN(RAM) + LENGTH(RAM) = 0x2040_0000` (initial MSP).
- `_stack_end = __ebss` (lowest address the main stack may grow to).
- `_sheap = __ebss`; there is no allocator, so no heap is used.

The main stack is the Cortex-M main stack (MSP) and grows downward from the
stack top. Cooperative `qemu-m3` tasks run on MSP. Preemptive tasks run on PSP
using static per-task stacks; the built-in idle task has its own 1 KiB static
PSP stack. Interrupts and `PendSV` continue to use MSP. There is no guard page
or MPU. Each preemptive task stack and the idle stack has a low-end canary word
and recorded bounds; every `PendSV` switch checks the outgoing canary and saved
PSP, which detects overflow **after the fact** and halts the system rather than
preventing the overflow.

## Kernel memory model

Milestone 4 adds no heap:

- `Executor<'a, const N: usize>` contains a fixed-size `Scheduler<'a, N>` with
  a pure `Schedule<N>` (states, deadlines, notification flags, cursor) and a
  `[Option<&'a mut dyn Task>; N]` storage array. `N` is chosen at compile time.
  There is no `Box`, `Vec`, `String`, or allocator.
- The preemptive runtime is a fixed static cell containing a
  `PreemptScheduler<8>` (fixed-size scheduler state with saved SPs, per-task
  stack bounds and retained stack slices for read-only peak scanning, fixed
  base and effective priorities, mutex ownership state, and queue waiter
  bitmasks), the pending task action, idle bookkeeping (including the idle
  stack's canary and bounds), and the built-in idle task's 8-byte-aligned 1 KiB
  (`256` x `u32`) stack. Each preemptive task's stack is a separate
  8-byte-aligned static 4 KiB array supplied by the firmware, not a heap
  allocation. `spawn` requires at least 79 words (canary + 52-word initial
  frame + 26-word full PendSV save), fills the stack with
  `STACK_FILL_PATTERN = 0xA5A5_A5A5`, writes the canary at the low word, and
  records the task's fixed priority. `preempt::task_info` scans that fill
  pattern from the canary upward without writing memory. The latest tick
  (`TICK`) and the `STARTED` flag are separate atomics in
  `cortex_m_arch::preempt`.
- A `MutexState` (wrapped by `cortex_m_arch::preempt::Mutex`) is a small static
  value with an atomic owner word and a 32-bit waiter mask. No heap is used.
- A `kernel::queue::MessageQueue<CAP>` (wrapped by
  `cortex_m_arch::preempt::Queue<CAP>`) is a fixed-capacity ring buffer of
  `u32` messages: `CAP` message slots, head/tail/length atomics, and separate
  32-bit send and receive waiter masks. The `qemu-preempt-queue` image uses
  `Queue<2>`, `qemu-preempt-isr-sleep` uses `Queue<1>`, and `qemu-shell` uses
  `Queue<64>` (256 bytes of message slots plus bookkeeping) as static values;
  no heap is used.
- The shell line editor (`kernel::shell::LineEditor`) is a fixed 64-byte buffer
  and length/state fields held on the shell task's stack; `parse_command`
  returns a borrowed command slice. No `String`, `Vec`, or allocator is used.
- `kernel::diag::DIAGNOSTICS` is a 108-byte (`0x6c`) static block with nonzero
  initial values (`u32::MAX` current/last task sentinels and `u8::MAX`
  task-state slots). It is therefore placed in `.data`, with a load image in
  the code region that `cortex-m-rt` copies to `0x2000_0000` before `main`.
- In `qemu-m3`, the six scenario task values, the `Executor::<8>` value, and
  the platform/clock handles are local variables in `main`, so they live on the
  **main stack** (MSP), not in `.bss`. They are statically sized and never
  heap-allocated, but they are not included in the ELF `.bss` measurement.
- Static globals in `qemu-m3` account for 1392 bytes of `.bss`: the
  scenario-active flag, Timer0 self-test state, SysTick tick counter, fault
  hook pointers, the `IrqSignal<8>` mailbox, and the preemptive runtime cell
  (including its stack bounds, task snapshot table, priority array, and 1 KiB
  idle stack).
- In the preemptive images, `.bss` includes the static 4 KiB task stacks
  (8192 bytes total for two tasks; 16384 bytes for four tasks in
  `qemu-preempt-priority`; 12288 bytes for three tasks in
  `qemu-preempt-mutex` and `qemu-shell`; 8192 bytes for two tasks in
  `qemu-preempt-queue` and `qemu-preempt-isr-sleep`), the runtime's 1 KiB idle
  stack, platform statics, and small atomic scenario state (progress counters,
  wake/delta tables, error masks, canary address, queue state, and completion
  flags). `qemu-shell` additionally stores `uart_rx`'s `Queue<64>`, RX loss
  counters, and the shell's command/serialization state in `.bss`. In
  `qemu-preempt-overflow`, `EXPECTED_TASK_ID` has a nonzero initial value
  (`u32::MAX`); in `qemu-preempt-priority`, `IDLE_BEFORE_HIGH_WAKE` is
  initialized to `u32::MAX`; `qemu-preempt-mutex` adds nonzero-initialized
  scenario/error flags. Each adds to `.data`: 112 bytes for overflow/priority
  and 124 bytes for mutex; `qemu-shell`, queue, and ISR-sleep images keep the
  108-byte default.
- Task objects are borrowed for the executor's lifetime. Completed task slots
  remain occupied, so the table never grows or reuses slots.
- Actual main-stack, idle-stack, and per-task stack high-water use has **not**
  been measured in this environment because QEMU is not installed. The
  fill-pattern peak is available at runtime through `preempt::task_info` and
  the `qemu-shell` `tasks` command, but no runtime transcript has been
  collected here. The "free RAM before stack" figure is the space available
  above static data, not a claim that all of it is safe to use.

## Section layout and measured usage

Measured from the release images built on `rustc 1.101.0` (see
[BENCHMARKS.md](BENCHMARKS.md) for exact commands, file sizes, and hashes).

| Section | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `qemu-shell` | Notes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `.vector_table` | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 192 (`0xc0`) | 48 entries x 4 bytes at `0x0000_0000`. |
| `.text` | 17848 (`0x45b8`) | 15868 (`0x3dfc`) | 16080 (`0x3ed0`) | 15728 (`0x3d70`) | 15260 (`0x3b9c`) | 16312 (`0x3fb8`) | 17268 (`0x4374`) | 17128 (`0x42e8`) | 16204 (`0x3f4c`) | 17684 (`0x4514`) | Reset/boot, kernel, architecture, MPS2 platform, firmware code. |
| `.rodata` | 4368 (`0x1110`) | 3724 (`0xe8c`) | 3864 (`0xf18`) | 3772 (`0xebc`) | 3548 (`0xddc`) | 3752 (`0xea8`) | 3716 (`0xe84`) | 3700 (`0xe74`) | 3676 (`0xe5c`) | 4176 (`0x1050`) | Strings and tables. |
| `.gnu.sgstubs` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No secure gateway veneers. |
| `.data` | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | 112 (`0x70`) | 112 (`0x70`) | 124 (`0x7c`) | 108 (`0x6c`) | 108 (`0x6c`) | 108 (`0x6c`) | Kernel `DIAGNOSTICS`; overflow, priority, and mutex images add nonzero-initialized atomics. |
| `.bss` | 1392 (`0x570`) | 9608 (`0x2588`) | 9600 (`0x2580`) | 9620 (`0x2594`) | 9580 (`0x256c`) | 17848 (`0x45b8`) | 13756 (`0x35bc`) | 9648 (`0x25b0`) | 9612 (`0x258c`) | 13968 (`0x3690`) | Platform/firmware statics and runtime idle stack; preemptive images also include static 4 KiB task stacks (two in yield/slice/sleep/overflow/queue/isr-sleep, four in priority, three in mutex and shell). |
| `.uninit` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | No uninitialized static data. |
| **Flat binary (inspection only)** | **22516 (`0x57f4`)** | **19892 (`0x4db4`)** | **20244 (`0x4f14`)** | **19800 (`0x4d58`)** | **19112 (`0x4aa8`)** | **20368 (`0x4f90`)** | **21300 (`0x5334`)** | **21128 (`0x5288`)** | **20180 (`0x4ed4`)** | **22160 (`0x5690`)** | QEMU loads the ELF, not these `.bin` files. |
| **ELF file** | 622844 bytes on disk | 572680 bytes on disk | 575072 bytes on disk | 577192 bytes on disk | 569320 bytes on disk | 584464 bytes on disk | 539716 bytes on disk | 615580 bytes on disk | 600572 bytes on disk | 645056 bytes on disk | Includes debug sections. |

Section addresses:

| Image | `.vector_table` | `.text` | `.rodata` | `.data` VMA / LMA | `.bss` | `.uninit` |
| --- | --- | --- | --- | --- | --- | --- |
| `qemu-m3` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4678` | `0x2000_0000` / `0x0000_5788` | `0x2000_0070` | `0x2000_05e0` |
| `qemu-preempt-yield` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3ebc` | `0x2000_0000` / `0x0000_4d48` | `0x2000_0070` | `0x2000_25f8` |
| `qemu-preempt-slice` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3f90` | `0x2000_0000` / `0x0000_4ea8` | `0x2000_0070` | `0x2000_25f0` |
| `qemu-preempt-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3e30` | `0x2000_0000` / `0x0000_4cec` | `0x2000_0070` | `0x2000_2604` |
| `qemu-preempt-overflow` | `0x0000_0000` | `0x0000_00c0` | `0x0000_3c5c` | `0x2000_0000` / `0x0000_4a38` | `0x2000_0070` | `0x2000_25dc` |
| `qemu-preempt-priority` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4078` | `0x2000_0000` / `0x0000_4f20` | `0x2000_0070` | `0x2000_4628` |
| `qemu-preempt-mutex` | `0x0000_0000` | `0x0000_00c0` | `0x0000_4434` | `0x2000_0000` / `0x0000_52b8` | `0x2000_0080` | `0x2000_363c` |
| `qemu-preempt-queue` | `0x0000_0000` | `0x0000_00c0` | `0x0000_43a8` | `0x2000_0000` / `0x0000_521c` | `0x2000_0070` | `0x2000_2620` |
| `qemu-preempt-isr-sleep` | `0x0000_0000` | `0x0000_00c0` | `0x0000_400c` | `0x2000_0000` / `0x0000_4e68` | `0x2000_0070` | `0x2000_25fc` |
| `qemu-shell` | `0x0000_0000` | `0x0000_00c0` | `0x0000_45d4` | `0x2000_0000` / `0x0000_5624` | `0x2000_0070` | `0x2000_3700` |

Notes on the table:

- `llvm-size -B` reports:
  - `qemu-m3`: `text = 22408`, `data = 108`, `bss = 1392`, `dec = 23908`.
  - `qemu-preempt-yield`: `text = 19784`, `data = 108`, `bss = 9608`,
    `dec = 29500`.
  - `qemu-preempt-slice`: `text = 20136`, `data = 108`, `bss = 9600`,
    `dec = 29844`.
  - `qemu-preempt-sleep`: `text = 19692`, `data = 108`, `bss = 9620`,
    `dec = 29420`.
  - `qemu-preempt-overflow`: `text = 19000`, `data = 112`, `bss = 9580`,
    `dec = 28692`.
  - `qemu-preempt-priority`: `text = 20256`, `data = 112`, `bss = 17848`,
    `dec = 38216`.
  - `qemu-preempt-mutex`: `text = 21176`, `data = 124`, `bss = 13756`,
    `dec = 35056`.
  - `qemu-preempt-queue`: `text = 21020`, `data = 108`, `bss = 9648`,
    `dec = 30776`.
  - `qemu-preempt-isr-sleep`: `text = 20072`, `data = 108`, `bss = 9612`,
    `dec = 29792`.
  - `qemu-shell`: `text = 22052`, `data = 108`, `bss = 13968`,
    `dec = 36128`.
  `llvm-size`'s `text` column includes `.vector_table`, `.text`, and `.rodata`,
  but not the `.data` load image in the code region.
- The ELF `Total` from `llvm-size -A -x` includes `.debug_*`, `.comment`, and
  symbol tables. Those bytes are not part of the code-region image.
- `.data` is non-empty (108 bytes of `DIAGNOSTICS`; 112 bytes in
  `qemu-preempt-overflow` and `qemu-preempt-priority`; 124 bytes in
  `qemu-preempt-mutex`). Its load address (LMA) is in the code region and
  `cortex-m-rt`'s `Reset` handler copies it to RAM at `0x2000_0000` before
  `main`. `tests/verify_image.ps1` includes `.data`'s LMA when checking the
  flat-binary length.
- The `.bin` files are inspection-only; QEMU is given the `.elf` files.

### Flash / code region

| Image | Image size | Region size | Free | Used |
| --- | ---: | ---: | ---: | ---: |
| `qemu-m3` | 22516 bytes (`0x57f4`) | 4194304 bytes | 4171788 bytes | 0.537% |
| `qemu-preempt-yield` | 19892 bytes (`0x4db4`) | 4194304 bytes | 4174412 bytes | 0.474% |
| `qemu-preempt-slice` | 20244 bytes (`0x4f14`) | 4194304 bytes | 4174060 bytes | 0.483% |
| `qemu-preempt-sleep` | 19800 bytes (`0x4d58`) | 4194304 bytes | 4174504 bytes | 0.472% |
| `qemu-preempt-overflow` | 19112 bytes (`0x4aa8`) | 4194304 bytes | 4175192 bytes | 0.456% |
| `qemu-preempt-priority` | 20368 bytes (`0x4f90`) | 4194304 bytes | 4173936 bytes | 0.486% |
| `qemu-preempt-mutex` | 21300 bytes (`0x5334`) | 4194304 bytes | 4173004 bytes | 0.508% |
| `qemu-preempt-queue` | 21128 bytes (`0x5288`) | 4194304 bytes | 4173176 bytes | 0.504% |
| `qemu-preempt-isr-sleep` | 20180 bytes (`0x4ed4`) | 4194304 bytes | 4174124 bytes | 0.481% |
| `qemu-shell` | 22160 bytes (`0x5690`) | 4194304 bytes | 4172144 bytes | 0.528% |

### RAM

| Image | `.data` | `.bss` | `.uninit` | Static RAM | Free before stack | Stack top |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `qemu-m3` | 108 | 1392 | 0 | 1500 bytes | 4192804 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-yield` | 108 | 9608 | 0 | 9716 bytes | 4184588 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-slice` | 108 | 9600 | 0 | 9708 bytes | 4184596 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-sleep` | 108 | 9620 | 0 | 9728 bytes | 4184576 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-overflow` | 112 | 9580 | 0 | 9692 bytes | 4184612 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-priority` | 112 | 17848 | 0 | 17960 bytes | 4176344 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-mutex` | 124 | 13756 | 0 | 13880 bytes | 4180424 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-queue` | 108 | 9648 | 0 | 9756 bytes | 4184548 bytes (of 4194304) | `0x2040_0000` |
| `qemu-preempt-isr-sleep` | 108 | 9612 | 0 | 9720 bytes | 4184584 bytes (of 4194304) | `0x2040_0000` |
| `qemu-shell` | 108 | 13968 | 0 | 14076 bytes | 4180228 bytes (of 4194304) | `0x2040_0000` |

- Static RAM usage is measured exactly from the ELF sections. Actual stack
  high-water use has **not** been measured in this environment because QEMU is
  not installed. `qemu-shell` can report the fill-pattern peak per task at
  runtime through `tasks`; no such run has been collected here.
- There is no heap and no allocator. `_sheap` equals `__ebss` but nothing
  allocates from it.
- `qemu-m3` has no per-task stacks; all cooperative tasks share MSP. All images
  include the preemptive runtime's 1 KiB idle stack in `.bss`. The yield,
  slice, sleep, overflow, queue, and isr-sleep images also place two static
  4 KiB task stacks (8192 bytes) in `.bss`; `qemu-preempt-priority` places four
  (16384 bytes); `qemu-preempt-mutex` and `qemu-shell` place three (12288
  bytes).
- The "free before stack" figure is not a claim that all remaining RAM is safe
  for stack use; it is simply the space above static data.

## Vector table

The MPS2 AN386 vector table has 16 system exception entries followed by 32
external interrupt entries, for 48 entries total (192 bytes). `device.x`
provides weak aliases for all 32 IRQs; `src/vectors.rs` defines
`__INTERRUPTS`; `src/interrupt.rs` declares the handler names. All ten images
override `SVCall`, `PendSV`, `SysTick` (core exceptions 11, 14, 15) and
`TIMER0` (external IRQ 8). `qemu-shell` also provides a strong `UART0RX`
handler (external IRQ 0, vector index 16); the other images keep the weak
default handler at that slot and never enable the RX interrupt.

| Field | `qemu-m3` | `qemu-preempt-yield` | `qemu-preempt-slice` | `qemu-preempt-sleep` | `qemu-preempt-overflow` | `qemu-preempt-priority` | `qemu-preempt-mutex` | `qemu-preempt-queue` | `qemu-preempt-isr-sleep` | `qemu-shell` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Initial MSP | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` | `0x2040_0000` |
| Reset vector | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` | `0x0000_00c1` |
| HardFault vector | `0x0000_4659` | `0x0000_3e9b` | `0x0000_3f6f` | `0x0000_3e0f` | `0x0000_3c3b` | `0x0000_4059` | `0x0000_4413` | `0x0000_4387` | `0x0000_3feb` | `0x0000_45b5` |
| SVCall vector | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` | `0x0000_0161` |
| PendSV vector | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` | `0x0000_0187` |
| SysTick vector | `0x0000_01e1` | `0x0000_0409` | `0x0000_0409` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` | `0x0000_01e1` |
| UART0RX vector (IRQ 0) | `0x0000_21d5` (weak default) | `0x0000_1b6d` (weak default) | `0x0000_1c41` (weak default) | `0x0000_1ae1` (weak default) | `0x0000_18f5` (weak default) | `0x0000_1c95` (weak default) | `0x0000_202d` (weak default) | `0x0000_1f85` (weak default) | `0x0000_1cb9` (weak default) | `0x0000_0255` (strong handler) |
| Reserved system entries (7-10, 13) | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` | `0x0000_0000` |

All non-reserved entries point into the code region with the Thumb bit (bit 0)
set. `tests/verify_image.ps1` checks the initial SP, Reset and HardFault
vectors, every non-zero vector's Thumb bit and code-region range, and the
section bounds. This is a host-side structural check; it does not execute the
image.

## Memory limitations

- No MPU regions or stack guard. Overflow is detected after the fact by a
  low-end canary and saved-PSP bounds check on every `PendSV` switch (including
  the idle stack); it is reported and halted, not prevented.
- Preemptive tasks have fixed 4 KiB stacks and the built-in idle task has a
  fixed 1 KiB stack. `qemu-shell` reports fill-pattern peak stack use for its
  three tasks at runtime, but actual stack depth for all images is unmeasured
  in this environment, and the static `.bss`/`.data` sizes do not bound stack
  usage.
- The `qemu-shell` RX path is a fixed 64-entry queue and 64-byte line buffer;
  bytes arriving faster than the shell drains them are counted as dropped, and
  there is no flow control or dynamic buffering.
- Completed executor slots are retained; task capacity cannot be reclaimed at
  runtime.
- MPS2 memory sizes are model properties, not physical hardware limits.
