//! Cortex-M4 Memory Protection Unit setup for per-task stack guards.
//!
//! NANO-RX uses one 512-byte MPU region (region 0) as a no-access guard at the
//! bottom of the running task's stack. The privileged default memory map is
//! enabled (`PRIVDEFENA`), so all other memory keeps its normal attributes;
//! the guard region overrides it for the active task. On each `PendSV` switch
//! the region is reprogrammed for the incoming task (or the built-in idle
//! stack), and the MPU is enabled before the first task starts.
//!
//! A task that writes into its guard faults immediately with a `MemManage`
//! exception (`DACCVIOL` and `MMARVALID` set, `MMFAR` inside the guard)
//! before the write can corrupt memory below the stack. The 512-byte size also
//! covers a worst-case hardware exception frame (up to 108 bytes including
//! alignment padding) and local arrays up to 256 bytes plus normal compiler
//! frame overhead, so an interrupt or a local-frame overflow near the bottom
//! of the usable stack faults in the guard instead of writing below it. A very
//! large local frame can still skip over the guard in one stack-pointer
//! adjustment; the switch-time canary/bounds check remains as the
//! after-the-fact fallback for that case.

use cortex_m::asm;
use cortex_m::peripheral::mpu::RegisterBlock;
use cortex_m::peripheral::MPU;
use kernel::stack::{StackGuard, MPU_GUARD_BYTES};

/// MPU region number reserved for the active task's stack guard.
const GUARD_REGION: u32 = 0;

/// MPU control register bits.
const CTRL_ENABLE: u32 = 1 << 0;
const CTRL_PRIVDEFENA: u32 = 1 << 2;

/// Region base address register valid bit.
const RBAR_VALID: u32 = 1 << 4;

/// Region attribute bits for a 512-byte, privileged/unprivileged no-access,
/// execute-never guard region.
const RASR_ENABLE: u32 = 1 << 0;
const RASR_SIZE_512_BYTES: u32 = 8 << 1; // SIZE = log2(512) - 1 = 8
const RASR_XN: u32 = 1 << 28;
const GUARD_RASR: u32 = RASR_ENABLE | RASR_SIZE_512_BYTES | RASR_XN;

fn registers() -> &'static RegisterBlock {
    // SAFETY: the Cortex-M MPU register block is a fixed memory-mapped core
    // peripheral at `MPU::PTR`; the target is single-core and all accesses
    // below are volatile register writes/reads.
    unsafe { &*MPU::PTR }
}

fn write_region(mpu: &RegisterBlock, guard: StackGuard) {
    let base = guard.low() & !(MPU_GUARD_BYTES - 1);
    // SAFETY: RNR/RBAR/RASR are writable MPU registers for the fixed region
    // number; the guard base is 512-byte aligned and the region attributes are
    // the fixed 512-byte no-access guard encoding.
    unsafe {
        mpu.rnr.write(GUARD_REGION);
        mpu.rbar.write(base | RBAR_VALID);
        mpu.rasr.write(GUARD_RASR);
    }
}

/// Enables the MPU with `guard` as the active stack guard.
///
/// Called once by `preempt::try_start` while interrupts and `PendSV` are
/// masked and before the first task runs. Region 0 is configured while the MPU
/// is disabled, then the MPU is enabled with the privileged default map as the
/// background (`PRIVDEFENA`).
pub fn enable_stack_guard(guard: StackGuard) {
    let mpu = registers();
    // SAFETY: CTRL is the writable MPU control register; this runs once at
    // task-start with interrupts masked and only sets ENABLE and PRIVDEFENA
    // after region 0 has been configured.
    unsafe {
        mpu.ctrl.write(0);
    }
    write_region(mpu, guard);
    // SAFETY: as above; the MPU is enabled with the privileged default map as
    // background so all memory except the guard region remains accessible.
    unsafe {
        mpu.ctrl.write(CTRL_ENABLE | CTRL_PRIVDEFENA);
    }
    asm::dsb();
    asm::isb();
}

/// Programs `guard` as the active stack guard region.
///
/// Called from `PendSV` before returning to the incoming context, with no task
/// running on PSP. The MPU is enabled if it was not already enabled so the
/// guard is always active for the incoming task.
pub fn set_stack_guard(guard: StackGuard) {
    let mpu = registers();
    write_region(mpu, guard);
    let ctrl = mpu.ctrl.read();
    let desired = ctrl | CTRL_ENABLE | CTRL_PRIVDEFENA;
    if desired != ctrl {
        // SAFETY: CTRL is the writable MPU control register; only the enable
        // and privileged-background bits are set.
        unsafe {
            mpu.ctrl.write(desired);
        }
    }
    asm::dsb();
    asm::isb();
}

/// Returns whether the MPU enable bit is set.
pub fn is_enabled() -> bool {
    registers().ctrl.read() & CTRL_ENABLE != 0
}

/// Returns the configured active guard region, or `None` when region 0 is
/// disabled, has different attributes/size, or is not a valid 512-byte region.
///
/// This is a read-only register inspection used by the MPU guard regression
/// image. It does not change the configured guard.
pub fn guard_region() -> Option<StackGuard> {
    let mpu = registers();
    // SAFETY: RNR selects the fixed guard region number for the subsequent
    // read-only inspection of RBAR/RASR; no region attributes are changed.
    unsafe {
        mpu.rnr.write(GUARD_REGION);
    }
    let rbar = mpu.rbar.read();
    let rasr = mpu.rasr.read();
    if rasr != GUARD_RASR {
        return None;
    }
    let base = rbar & !(MPU_GUARD_BYTES - 1);
    StackGuard::new(base, base.checked_add(MPU_GUARD_BYTES)?)
}
