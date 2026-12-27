//! Cortex-M context switch assembly for preemptive tasks.
//!
//! Tasks run in Thread mode on PSP; exceptions run in Handler mode on MSP.
//! `PendSV` has the lowest configurable priority, so it performs every context
//! switch after higher-priority interrupt work has completed.
//!
//! The saved task frame, from the saved PSP upward, is:
//!
//! 1. `EXC_RETURN` and an alignment padding word,
//! 2. `s16`..`s31` when `EXC_RETURN` bit 4 is clear (FP frame present),
//! 3. `r4`..`r11`,
//! 4. the hardware exception frame, in ARMv7-M order: the basic eight words
//!    (`r0`..`r3`, `r12`, `lr`, `pc`, `xPSR`) at the lowest addresses, then
//!    `s0`..`s15`, `FPSCR`, and the reserved word when FP is active. Without
//!    FP, only the basic eight-word frame is present.
//!
//! The kernel builds the initial version of this frame in safe code; see
//! `kernel::context`.
//!
//! `nano_rx_start_first_task` stores the initial frame pointer in PSP but
//! executes `svc 0` while Thread mode still uses MSP, so the SVC entry frame is
//! pushed onto MSP and does not disturb the task frame. `SVCall` then loads
//! the task frame from PSP and returns with the task's saved `EXC_RETURN`,
//! which switches Thread mode to PSP and restores the extended frame.
//!
//! Before re-enabling interrupts, `nano_rx_start_first_task` raises `BASEPRI`
//! to `0x80`. `PendSV` (priority `0xFF`) is then masked during the window
//! between `cpsie i` and `svc 0`, while `SVCall` (priority 0) still executes
//! with `PRIMASK` clear. This prevents a pending `PendSV` from running against
//! the not-yet-started first task and avoids executing `svc` with `PRIMASK`
//! set, which would escalate to `HardFault`. `SVCall` clears `BASEPRI` before
//! returning to the first task.

core::arch::global_asm!(
    r#"
    .section .text.nano_rx_context, "ax"

    .thumb_func
    .global SVCall
    .type SVCall,%function
SVCall:
    mrs r0, psp
    ldr lr, [r0], #8
    tst lr, #0x10
    bne .Lsvc_no_fp
    vldmia r0!, {{s16-s31}}
.Lsvc_no_fp:
    ldmia r0!, {{r4-r11}}
    msr psp, r0
    movs r1, #0
    msr basepri, r1
    isb
    bx lr
    .size SVCall, . - SVCall

    .thumb_func
    .global PendSV
    .type PendSV,%function
PendSV:
    mrs r0, psp
    isb
    stmdb r0!, {{r4-r11}}
    tst lr, #0x10
    bne .Lpendsv_no_fp_save
    vstmdb r0!, {{s16-s31}}
.Lpendsv_no_fp_save:
    sub r0, r0, #8
    str lr, [r0]
    str r1, [r0, #4]
    bl nano_rx_pendsv_switch
    ldr lr, [r0], #8
    tst lr, #0x10
    bne .Lpendsv_no_fp_restore
    vldmia r0!, {{s16-s31}}
.Lpendsv_no_fp_restore:
    ldmia r0!, {{r4-r11}}
    msr psp, r0
    isb
    bx lr
    .size PendSV, . - PendSV

    .thumb_func
    .global nano_rx_start_first_task
    .type nano_rx_start_first_task,%function
nano_rx_start_first_task:
    cpsid i
    msr psp, r0
    isb
    movs r1, #0x80
    msr basepri, r1
    isb
    cpsie i
    svc 0
.Lstart_halt:
    b .Lstart_halt
    .size nano_rx_start_first_task, . - nano_rx_start_first_task
"#
);

extern "C" {
    /// Sets PSP to `initial_sp`, enters Handler mode through `SVCall`, and
    /// exception-returns into the first task.
    pub fn nano_rx_start_first_task(initial_sp: u32) -> !;
}
