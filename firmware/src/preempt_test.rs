//! Register-preservation probes shared by the preemptive QEMU images.
//!
//! The probes load known values into the callee-saved integer registers
//! `r4`..`r11` and floating-point registers `s16`..`s31`, then either call
//! `nano_rx_yield_now` or spin while SysTick preempts the task. Afterwards they
//! compare every register with its expected value, restore the caller's
//! callee-saved registers, and return a bit mask of mismatches (0 means every
//! register survived).

const FP_PATTERN: [u32; 16] = [
    0x3F80_0001,
    0x3F80_0002,
    0x3F80_0003,
    0x3F80_0004,
    0x3F80_0005,
    0x3F80_0006,
    0x3F80_0007,
    0x3F80_0008,
    0x3F80_0009,
    0x3F80_000A,
    0x3F80_000B,
    0x3F80_000C,
    0x3F80_000D,
    0x3F80_000E,
    0x3F80_000F,
    0x3F80_0010,
];

extern "C" {
    fn qemu_preempt_probe_yield(pattern: *const u32) -> u32;
    fn qemu_preempt_probe_spin(iterations: u32, pattern: *const u32) -> u32;
}

/// Loads known values into `r4`..`r11` and `s16`..`s31`, yields once, and
/// returns a mask of registers that did not survive the context switch.
pub fn probe_yield() -> u32 {
    // SAFETY: the assembly reads exactly 16 words from the static FP_PATTERN
    // array, uses the current task's 8-byte-aligned stack, saves and restores
    // every callee-saved register it touches, and calls nano_rx_yield_now.
    unsafe { qemu_preempt_probe_yield(FP_PATTERN.as_ptr()) }
}

/// Loads known values into `r4`..`r11` and `s16`..`s31`, spins for
/// `iterations` loop counts while remaining preemptible, and returns a mask of
/// registers that did not survive any context switches during the spin.
pub fn probe_spin(iterations: u32) -> u32 {
    // SAFETY: the assembly reads exactly 16 words from the static FP_PATTERN
    // array, uses the current task's 8-byte-aligned stack, saves and restores
    // every callee-saved register it touches, and performs no calls while the
    // test registers are live.
    unsafe { qemu_preempt_probe_spin(iterations, FP_PATTERN.as_ptr()) }
}

core::arch::global_asm!(
    r#"
    .section .text.qemu_preempt_probes, "ax"

    .macro CHECK_REG reg, lo, hi, bit
    movw r12, #\lo
    movt r12, #\hi
    cmp \reg, r12
    beq 1f
    orr r0, r0, #\bit
1:
    .endm

    .macro CHECK_INTEGER_REGS
    movs r0, #0
    CHECK_REG r4, 0x4444, 0x4444, 1
    CHECK_REG r5, 0x5555, 0x5555, 2
    CHECK_REG r6, 0x6666, 0x6666, 4
    CHECK_REG r7, 0x7777, 0x7777, 8
    CHECK_REG r8, 0x8888, 0x8888, 16
    CHECK_REG r9, 0x9999, 0x9999, 32
    CHECK_REG r10, 0xAAAA, 0xAAAA, 64
    CHECK_REG r11, 0xBBBB, 0xBBBB, 128
    .endm

    .macro CHECK_FP_REGS
    vstmia sp, {{s16-s31}}
    ldr r1, [sp, #64]
    mov r2, sp
    movs r3, #0
.Lfp_loop\@:
    ldr r4, [r1, r3, lsl #2]
    ldr r5, [r2, r3, lsl #2]
    cmp r4, r5
    beq 2f
    movs r6, #1
    adds r7, r3, #8
    lsl r6, r6, r7
    orr r0, r0, r6
2:
    adds r3, r3, #1
    cmp r3, #16
    bne .Lfp_loop\@
    .endm

    .macro LOAD_PATTERN_REGS
    movw r4, #0x4444
    movt r4, #0x4444
    movw r5, #0x5555
    movt r5, #0x5555
    movw r6, #0x6666
    movt r6, #0x6666
    movw r7, #0x7777
    movt r7, #0x7777
    movw r8, #0x8888
    movt r8, #0x8888
    movw r9, #0x9999
    movt r9, #0x9999
    movw r10, #0xAAAA
    movt r10, #0xAAAA
    movw r11, #0xBBBB
    movt r11, #0xBBBB
    .endm

    .thumb_func
    .global qemu_preempt_probe_yield
    .type qemu_preempt_probe_yield,%function
qemu_preempt_probe_yield:
    push {{r4-r11, lr}}
    vpush {{s16-s31}}
    sub sp, sp, #76
    str r0, [sp, #64]
    ldr r1, [sp, #64]
    vldmia r1, {{s16-s31}}
    LOAD_PATTERN_REGS
    bl nano_rx_yield_now
    CHECK_INTEGER_REGS
    CHECK_FP_REGS
    add sp, sp, #76
    vpop {{s16-s31}}
    pop {{r4-r11, pc}}
    .size qemu_preempt_probe_yield, . - qemu_preempt_probe_yield

    .thumb_func
    .global qemu_preempt_probe_spin
    .type qemu_preempt_probe_spin,%function
qemu_preempt_probe_spin:
    push {{r4-r11, lr}}
    vpush {{s16-s31}}
    sub sp, sp, #76
    str r1, [sp, #64]
    str r0, [sp, #68]
    ldr r2, [sp, #64]
    vldmia r2, {{s16-s31}}
    LOAD_PATTERN_REGS
    ldr r12, [sp, #68]
    cmp r12, #0
    beq .Lspin_done
.Lspin_loop:
    subs r12, r12, #1
    bne .Lspin_loop
.Lspin_done:
    CHECK_INTEGER_REGS
    CHECK_FP_REGS
    add sp, sp, #76
    vpop {{s16-s31}}
    pop {{r4-r11, pc}}
    .size qemu_preempt_probe_spin, . - qemu_preempt_probe_spin
"#
);
