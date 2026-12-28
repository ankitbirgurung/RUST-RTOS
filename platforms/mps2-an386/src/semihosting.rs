//! ARM semihosting exit for QEMU regression images.
//!
//! The Cortex-M `bkpt 0xAB` instruction is the ARM semihosting entry point.
//! QEMU implements `SYS_EXIT` (0x18, success only) and `SYS_EXIT_EXTENDED`
//! (0x20, carries an exit status) in `semihosting/arm-compat-semi.c`. The
//! runner script must enable semihosting with
//! `-semihosting-config enable=on,target=native`; without it the breakpoint
//! escalates to a fault.
//!
//! This helper is used only by QEMU images. STM32 firmware never calls it.

use core::arch::asm;

const SYS_EXIT: u32 = 0x18;
const SYS_EXIT_EXTENDED: u32 = 0x20;
const ADP_STOPPED_APPLICATION_EXIT: u32 = 0x20026;

/// Performs one 32-bit ARM semihosting operation.
///
/// `operation` is the semihosting call number and `argument` is either an
/// immediate value or a pointer to the operation's parameter block.
#[cfg(feature = "usb-storage")]
pub(crate) fn call(operation: u32, argument: u32) -> u32 {
    let mut result = operation;
    // SAFETY: `bkpt 0xAB` with r0 = operation and r1 = argument is the
    // documented 32-bit Cortex-M semihosting ABI. The caller owns the
    // parameter block and keeps it alive for the duration of the call; the
    // operation may read or write the pointed-to memory.
    unsafe {
        asm!(
            "bkpt 0xAB",
            inout("r0") result,
            in("r1") argument,
            options(nostack)
        );
    }
    result
}

/// Terminates the emulated run with the given exit status.
///
/// Status 0 uses the classic `SYS_EXIT` call with
/// `ADP_Stopped_ApplicationExit`; any other status uses `SYS_EXIT_EXTENDED`
/// with a two-word parameter block `[reason, status]`, which QEMU passes to
/// `exit(status)`.
pub fn exit(status: u32) -> ! {
    // SAFETY: `bkpt 0xAB` with r0 = semihosting operation and r1 = argument is
    // the documented ARM semihosting ABI for 32-bit Cortex-M. The parameter
    // block for SYS_EXIT_EXTENDED is valid for the duration of the call.
    unsafe {
        if status == 0 {
            asm!(
                "bkpt 0xAB",
                in("r0") SYS_EXIT,
                in("r1") ADP_STOPPED_APPLICATION_EXIT,
                options(nostack)
            );
        } else {
            let block = [ADP_STOPPED_APPLICATION_EXIT, status];
            asm!(
                "bkpt 0xAB",
                in("r0") SYS_EXIT_EXTENDED,
                in("r1") block.as_ptr(),
                options(nostack)
            );
        }
    }

    // QEMU exits the process; if semihosting returned unexpectedly, park.
    loop {
        cortex_m::asm::wfi();
    }
}
