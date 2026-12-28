//! Structured fault and panic reporting for Cortex-M.
//!
//! Configurable faults are enabled so `MemManage`, `BusFault`, and
//! `UsageFault` are reported with their own exception name instead of all
//! escalating to `HardFault`. Each handler captures the fault status registers
//! and, when exception stacking succeeded, the stacked exception frame, records
//! a structured error in [`DIAGNOSTICS`], and hands a [`FaultInfo`] to the
//! reporter installed by the firmware. A MemManage `MSTKERR` stacking error is
//! reported as `MemManage` without reading the stacked frame, because the
//! hardware failed to write that frame and reading it could escalate to
//! `HardFault`. Stack-overflow detection from `PendSV` uses the same fatal
//! convention with a [`StackOverflowInfo`] report. Fatal paths never return:
//! the installed exit hook runs (for example QEMU semihosting exit) or the core
//! parks in `WFI`.

use core::fmt::{self, Write};
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicPtr, Ordering};

use cortex_m::peripheral::SCB;
use cortex_m_rt::ExceptionFrame;

use kernel::diag::{ErrorCode, FaultCode, KernelError, DIAGNOSTICS};
use kernel::safety::SafeStateReason;
use kernel::stack::{StackCheckError, STACK_CANARY};

/// Captured fault state passed to the firmware's fault reporter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultInfo {
    /// High-level fault category recorded in diagnostics.
    pub fault_code: FaultCode,
    /// Structured detailed error code for this exception.
    pub code: ErrorCode,
    /// Exception name (`HardFault`, `MemManage`, `BusFault`, `UsageFault`).
    pub exception: &'static str,
    /// Configurable Fault Status Register.
    pub cfsr: u32,
    /// HardFault Status Register.
    pub hfsr: u32,
    /// MemManage Fault Address Register.
    pub mmfar: u32,
    /// BusFault Address Register.
    pub bfar: u32,
    /// System Handler Control and State Register.
    pub shcsr: u32,
    /// Stacked R0. Zero when `MSTKERR` prevents reading the frame.
    pub r0: u32,
    /// Stacked R1. Zero when `MSTKERR` prevents reading the frame.
    pub r1: u32,
    /// Stacked R2. Zero when `MSTKERR` prevents reading the frame.
    pub r2: u32,
    /// Stacked R3. Zero when `MSTKERR` prevents reading the frame.
    pub r3: u32,
    /// Stacked R12. Zero when `MSTKERR` prevents reading the frame.
    pub r12: u32,
    /// Stacked LR. Zero when `MSTKERR` prevents reading the frame.
    pub lr: u32,
    /// Stacked PC (faulting instruction). Zero when `MSTKERR` prevents
    /// reading the frame.
    pub pc: u32,
    /// Stacked xPSR. Zero when `MSTKERR` prevents reading the frame.
    pub xpsr: u32,
}

impl FaultInfo {
    /// Writes the structured `[FAULT]` report to `console`.
    pub fn write_to<W: Write + ?Sized>(&self, console: &mut W) -> fmt::Result {
        writeln!(console, "[FAULT]")?;
        writeln!(console, "Exception      : {}", self.exception)?;
        writeln!(
            console,
            "Fault code     : {:?} (0x{:04X})",
            self.fault_code,
            self.fault_code.as_u16()
        )?;
        writeln!(
            console,
            "Code           : {:?} (0x{:04X})",
            self.code,
            self.code.as_u16()
        )?;
        writeln!(console, "Stacked PC     : 0x{:08X}", self.pc)?;
        writeln!(console, "Stacked LR     : 0x{:08X}", self.lr)?;
        writeln!(console, "Stacked xPSR   : 0x{:08X}", self.xpsr)?;
        writeln!(
            console,
            "R0             : 0x{:08X}  R1 : 0x{:08X}",
            self.r0, self.r1
        )?;
        writeln!(
            console,
            "R2             : 0x{:08X}  R3 : 0x{:08X}",
            self.r2, self.r3
        )?;
        writeln!(console, "R12            : 0x{:08X}", self.r12)?;
        writeln!(console, "CFSR           : 0x{:08X}", self.cfsr)?;
        writeln!(console, "HFSR           : 0x{:08X}", self.hfsr)?;
        writeln!(console, "MMFAR          : 0x{:08X}", self.mmfar)?;
        writeln!(console, "BFAR           : 0x{:08X}", self.bfar)?;
        writeln!(console, "SHCSR          : 0x{:08X}", self.shcsr)
    }
}

/// Captured stack-overflow state passed to the firmware's overflow reporter.
///
/// The overflow check runs in `PendSV` after the outgoing context has been
/// saved. It detects overflow **after the fact**: the canary and stack bounds
/// do not stop a task from writing below its stack, they only let the scheduler
/// report and halt before the corrupted context runs again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackOverflowInfo {
    /// High-level fault category; always [`FaultCode::StackOverflow`].
    pub fault_code: FaultCode,
    /// Structured detailed error code; always [`ErrorCode::FaultStackOverflow`].
    pub code: ErrorCode,
    /// Task ID whose stack failed the check, or
    /// [`kernel::stack::IDLE_TASK_ID`] for the built-in idle stack.
    pub task_id: u32,
    /// Saved PSP of the outgoing context that was checked.
    pub saved_sp: u32,
    /// Lowest address of the checked stack (the canary word).
    pub bounds_low: u32,
    /// One past the highest address of the checked stack.
    pub bounds_high: u32,
    /// Canary word read from the low end of the checked stack.
    pub canary: u32,
    /// Which check failed.
    pub reason: StackCheckError,
}

impl StackOverflowInfo {
    /// Writes the structured `[STACK OVERFLOW]` report to `console`.
    pub fn write_to<W: Write + ?Sized>(&self, console: &mut W) -> fmt::Result {
        writeln!(console, "[STACK OVERFLOW]")?;
        writeln!(
            console,
            "Fault code     : {:?} (0x{:04X})",
            self.fault_code,
            self.fault_code.as_u16()
        )?;
        writeln!(
            console,
            "Code           : {:?} (0x{:04X})",
            self.code,
            self.code.as_u16()
        )?;
        writeln!(console, "Task ID        : {}", self.task_id)?;
        writeln!(console, "Saved PSP      : 0x{:08X}", self.saved_sp)?;
        writeln!(
            console,
            "Stack bounds   : [0x{:08X}, 0x{:08X})",
            self.bounds_low, self.bounds_high
        )?;
        writeln!(
            console,
            "Canary         : 0x{:08X} (expected 0x{:08X})",
            self.canary, STACK_CANARY
        )?;
        writeln!(console, "Reason         : {:?}", self.reason)
    }
}

/// Captured watchdog-timeout state passed to the firmware's timeout reporter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchdogTimeoutInfo {
    /// High-level fault category; always [`FaultCode::WatchdogTimeout`].
    pub fault_code: FaultCode,
    /// Structured detailed error code; always [`ErrorCode::WatchdogTimeout`].
    pub code: ErrorCode,
    /// Task that failed to check in before its deadline.
    pub task_id: u32,
    /// Configured check-in timeout in kernel ticks.
    pub timeout_ticks: u32,
    /// Tick of the task's last check-in or registration.
    pub last_check_in: u32,
    /// Deadline that was missed.
    pub deadline: u32,
    /// Tick at which the timeout was detected.
    pub now: u32,
}

impl WatchdogTimeoutInfo {
    /// Writes the structured `[WATCHDOG]` report to `console`.
    pub fn write_to<W: Write + ?Sized>(&self, console: &mut W) -> fmt::Result {
        writeln!(console, "[WATCHDOG]")?;
        writeln!(
            console,
            "Fault code     : {:?} (0x{:04X})",
            self.fault_code,
            self.fault_code.as_u16()
        )?;
        writeln!(
            console,
            "Code           : {:?} (0x{:04X})",
            self.code,
            self.code.as_u16()
        )?;
        writeln!(console, "Task ID        : {}", self.task_id)?;
        writeln!(console, "Timeout        : {} ticks", self.timeout_ticks)?;
        writeln!(console, "Last check-in  : {} ticks", self.last_check_in)?;
        writeln!(console, "Deadline       : {} ticks", self.deadline)?;
        writeln!(console, "Detected at    : {} ticks", self.now)
    }
}

/// Writes the structured `[PANIC]` report to `console`.
pub fn write_panic_report<W: Write + ?Sized>(info: &PanicInfo<'_>, console: &mut W) -> fmt::Result {
    writeln!(console, "[PANIC]")?;
    if let Some(location) = info.location() {
        writeln!(
            console,
            "Location       : {}:{}:{}",
            location.file(),
            location.line(),
            location.column()
        )?;
    } else {
        writeln!(console, "Location       : unknown")?;
    }
    writeln!(console, "Message        : {}", info.message())
}

static FAULT_REPORTER: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static STACK_OVERFLOW_REPORTER: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static WATCHDOG_REPORTER: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static PANIC_REPORTER: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static FATAL_EXIT: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static SAFE_STATE_HOOK: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// Installs the firmware's `[FAULT]` reporter.
///
/// The reporter runs in exception context with interrupts masked. It should
/// only perform bounded, polled output and must not block on interrupts.
pub fn set_fault_reporter(hook: fn(&FaultInfo)) {
    FAULT_REPORTER.store(hook as *mut (), Ordering::Release);
}

/// Installs the firmware's `[STACK OVERFLOW]` reporter.
///
/// The reporter runs from `PendSV` context and should only perform bounded,
/// polled output and must not block on interrupts. It is called after the
/// overflow has been recorded in [`DIAGNOSTICS`]; the fatal-exit hook runs
/// afterwards unless the reporter itself exits.
pub fn set_stack_overflow_reporter(hook: fn(&StackOverflowInfo)) {
    STACK_OVERFLOW_REPORTER.store(hook as *mut (), Ordering::Release);
}

/// Installs the firmware's `[WATCHDOG]` reporter.
///
/// The reporter runs from the SysTick tick hook after the timeout has been
/// recorded in [`DIAGNOSTICS`]. It should only perform bounded, polled output
/// and validation. If it returns, [`report_watchdog_timeout`] requests a full
/// system reset; the reporter may instead exit the emulator directly (for
/// example after validating the timeout in a regression image).
pub fn set_watchdog_timeout_reporter(hook: fn(&WatchdogTimeoutInfo)) {
    WATCHDOG_REPORTER.store(hook as *mut (), Ordering::Release);
}

/// Installs the firmware's `[PANIC]` reporter.
pub fn set_panic_reporter(hook: fn(&PanicInfo<'_>)) {
    PANIC_REPORTER.store(hook as *mut (), Ordering::Release);
}

/// Installs the fatal-exit hook called after a fatal report.
///
/// On QEMU this exits through semihosting with a nonzero status; on a physical
/// target it can park the core. Without a hook the core parks in `WFI`.
pub fn set_fatal_exit(hook: fn(u32) -> !) {
    FATAL_EXIT.store(hook as *mut (), Ordering::Release);
}

/// Installs the firmware's motor safe-state hook.
///
/// The hook runs on every fatal path (fault, stack overflow, panic, watchdog
/// timeout) before any reporter or exit hook, and from
/// [`crate::boot::system_reset`] with [`SafeStateReason::Reset`]. Firmware uses
/// it to latch its [`kernel::safety::SafeState`] and drive motor outputs off.
/// It must be short and must not block on interrupts or allocate.
pub fn set_safe_state_hook(hook: fn(SafeStateReason)) {
    SAFE_STATE_HOOK.store(hook as *mut (), Ordering::Release);
}

/// Notifies the installed safe-state hook, if any.
pub(crate) fn notify_safe_state(reason: SafeStateReason) {
    let pointer = SAFE_STATE_HOOK.load(Ordering::Acquire);
    if !pointer.is_null() {
        // SAFETY: `set_safe_state_hook` is the only writer and stores a valid
        // `fn(SafeStateReason)` pointer; see `set_fatal_exit` for the pointer
        // representation argument.
        let hook: fn(SafeStateReason) =
            unsafe { core::mem::transmute::<*mut (), fn(SafeStateReason)>(pointer) };
        hook(reason);
    }
}

/// Enables `MemManage`, `BusFault`, and `UsageFault` so they are reported
/// individually instead of escalating to `HardFault`.
pub fn enable_configurable_faults(scb: &mut SCB) {
    const MEMFAULTENA: u32 = 1 << 16;
    const BUSFAULTENA: u32 = 1 << 17;
    const USGFAULTENA: u32 = 1 << 18;

    // Boot-time read-modify-write with interrupts not yet enabled: only the
    // three enable bits are set; all other SHCSR bits keep their reset or
    // previously configured values.
    let current = scb.shcsr.read();
    // SAFETY: `shcsr` is the writable System Handler Control and State
    // Register; the written value preserves every existing bit and sets only
    // the three documented enable bits.
    unsafe {
        scb.shcsr
            .write(current | MEMFAULTENA | BUSFAULTENA | USGFAULTENA);
    }
}

fn fatal_exit(code: u32) -> ! {
    let pointer = FATAL_EXIT.load(Ordering::Acquire);
    if !pointer.is_null() {
        // SAFETY: `set_fatal_exit` is the only writer and stores a valid
        // `fn(u32) -> !` pointer. Function and data pointers have the same
        // size on the supported Cortex-M targets.
        let hook: fn(u32) -> ! = unsafe { core::mem::transmute::<*mut (), fn(u32) -> !>(pointer) };
        hook(code);
    }

    loop {
        cortex_m::asm::wfi();
    }
}

/// Fatal panic path called by the kernel's `#[panic_handler]`.
///
/// Records the panic in diagnostics, prints through the installed reporter if
/// any, and exits or parks the core. It never returns.
pub fn panic(info: &PanicInfo<'_>) -> ! {
    notify_safe_state(SafeStateReason::Panic);
    DIAGNOSTICS.record_fault(KernelError::new(ErrorCode::Panic, 0));

    let pointer = PANIC_REPORTER.load(Ordering::Acquire);
    if !pointer.is_null() {
        // SAFETY: `set_panic_reporter` stores a valid
        // `fn(&PanicInfo<'_>)` pointer; see `set_fatal_exit` for the pointer
        // representation argument.
        let hook: fn(&PanicInfo<'_>) =
            unsafe { core::mem::transmute::<*mut (), fn(&PanicInfo<'_>)>(pointer) };
        hook(info);
    }

    fatal_exit(1)
}

/// Reports a detected stack overflow and halts the system.
///
/// Records [`ErrorCode::FaultStackOverflow`] with `info.task_id` as the
/// diagnostic detail, so [`DIAGNOSTICS`] reports [`FaultCode::StackOverflow`]
/// with the offending task ID. Then invokes the installed overflow reporter (if
/// any) and the fatal-exit hook with status 1. Never returns.
pub fn report_stack_overflow(info: &StackOverflowInfo) -> ! {
    notify_safe_state(SafeStateReason::Fault);
    DIAGNOSTICS.record_fault(KernelError::new(info.code, info.task_id));

    let pointer = STACK_OVERFLOW_REPORTER.load(Ordering::Acquire);
    if !pointer.is_null() {
        // SAFETY: `set_stack_overflow_reporter` is the only writer and stores a
        // valid `fn(&StackOverflowInfo)` pointer; see `set_fatal_exit` for the
        // pointer representation argument.
        let hook: fn(&StackOverflowInfo) =
            unsafe { core::mem::transmute::<*mut (), fn(&StackOverflowInfo)>(pointer) };
        hook(info);
    }

    fatal_exit(1)
}

/// Reports a missed critical-task watchdog check-in and resets the system.
///
/// Records [`ErrorCode::WatchdogTimeout`] with `info.task_id` as the
/// diagnostic detail, so [`DIAGNOSTICS`] reports
/// [`FaultCode::WatchdogTimeout`] with the offending task ID. Then invokes the
/// installed watchdog reporter (if any). If the reporter returns, the core
/// requests a full system reset through `SYSRESETREQ`, so the firmware boots
/// again from its reset vector. A reporter that exits the emulator directly
/// does not return to this reset path.
pub fn report_watchdog_timeout(info: &WatchdogTimeoutInfo) -> ! {
    notify_safe_state(SafeStateReason::WatchdogExpiry);
    DIAGNOSTICS.record_fault(KernelError::new(info.code, info.task_id));

    let pointer = WATCHDOG_REPORTER.load(Ordering::Acquire);
    if !pointer.is_null() {
        // SAFETY: `set_watchdog_timeout_reporter` is the only writer and stores
        // a valid `fn(&WatchdogTimeoutInfo)` pointer; see `set_fatal_exit` for
        // the pointer representation argument.
        let hook: fn(&WatchdogTimeoutInfo) =
            unsafe { core::mem::transmute::<*mut (), fn(&WatchdogTimeoutInfo)>(pointer) };
        hook(info);
    }

    crate::boot::system_reset()
}

/// `CFSR.MSTKERR`: a MemManage fault occurred during exception stacking.
const CFSR_MSTKERR: u32 = 1 << 4;

fn capture_and_report(code: ErrorCode, exception: &'static str, frame: *const ExceptionFrame) -> ! {
    notify_safe_state(SafeStateReason::Fault);
    // SAFETY: the SCB register block is a fixed memory-mapped peripheral; all
    // accesses below are reads of status registers.
    let scb = unsafe { &*SCB::PTR };
    let cfsr = scb.cfsr.read();
    let hfsr = scb.hfsr.read();
    let mmfar = scb.mmfar.read();
    let bfar = scb.bfar.read();
    let shcsr = scb.shcsr.read();

    // On MSTKERR the hardware could not write the exception frame to the
    // task stack. Reading the stacked frame from the (possibly guard-adjacent)
    // PSP can fault inside the MemManage handler and escalate to HardFault, so
    // report MemManage without touching the frame and leave the register
    // snapshot zeroed.
    let mstkerr = cfsr & CFSR_MSTKERR != 0;
    let (code, exception) = if mstkerr {
        (ErrorCode::FaultMemManage, "MemManage")
    } else {
        (code, exception)
    };
    let (r0, r1, r2, r3, r12, lr, pc, xpsr) = if mstkerr || frame.is_null() {
        (0, 0, 0, 0, 0, 0, 0, 0)
    } else {
        // SAFETY: the fault trampoline passed the stacked exception frame
        // pointer for a fault whose exception entry completed successfully.
        let frame = unsafe { &*frame };
        (
            frame.r0(),
            frame.r1(),
            frame.r2(),
            frame.r3(),
            frame.r12(),
            frame.lr(),
            frame.pc(),
            frame.xpsr(),
        )
    };
    let fault_code = code.fault_code().unwrap_or(FaultCode::HardFault);
    let info = FaultInfo {
        fault_code,
        code,
        exception,
        cfsr,
        hfsr,
        mmfar,
        bfar,
        shcsr,
        r0,
        r1,
        r2,
        r3,
        r12,
        lr,
        pc,
        xpsr,
    };

    DIAGNOSTICS.record_fault(KernelError::new(code, info.pc));

    let pointer = FAULT_REPORTER.load(Ordering::Acquire);
    if !pointer.is_null() {
        // SAFETY: `set_fault_reporter` stores a valid `fn(&FaultInfo)`
        // pointer; see `set_fatal_exit` for the pointer representation
        // argument.
        let hook: fn(&FaultInfo) =
            unsafe { core::mem::transmute::<*mut (), fn(&FaultInfo)>(pointer) };
        hook(&info);
    }

    fatal_exit(1)
}

// Fault trampolines. They pass the stacked exception frame address (MSP or
// PSP, selected from EXC_RETURN) as a raw pointer to the Rust handler, so the
// handler can check `CFSR.MSTKERR` before forming any frame reference. This is
// required because cortex-m-rt's `#[exception]` trampoline forms an
// `&ExceptionFrame` before the handler runs, which would be invalid for a
// failed exception stacking.
core::arch::global_asm!(
    r#"
    .section .text.nano_rx_fault_trampolines, "ax"
    .thumb_func
    .global HardFault
    .type HardFault,%function
HardFault:
    mov r0, lr
    movs r1, #4
    tst r0, r1
    bne 1f
    mrs r0, MSP
    b nano_rx_hard_fault
1:  mrs r0, PSP
    b nano_rx_hard_fault
    .size HardFault, . - HardFault

    .thumb_func
    .global MemoryManagement
    .type MemoryManagement,%function
MemoryManagement:
    mov r0, lr
    movs r1, #4
    tst r0, r1
    bne 1f
    mrs r0, MSP
    b nano_rx_memory_management_fault
1:  mrs r0, PSP
    b nano_rx_memory_management_fault
    .size MemoryManagement, . - MemoryManagement

    .thumb_func
    .global BusFault
    .type BusFault,%function
BusFault:
    mov r0, lr
    movs r1, #4
    tst r0, r1
    bne 1f
    mrs r0, MSP
    b nano_rx_bus_fault
1:  mrs r0, PSP
    b nano_rx_bus_fault
    .size BusFault, . - BusFault

    .thumb_func
    .global UsageFault
    .type UsageFault,%function
UsageFault:
    mov r0, lr
    movs r1, #4
    tst r0, r1
    bne 1f
    mrs r0, MSP
    b nano_rx_usage_fault
1:  mrs r0, PSP
    b nano_rx_usage_fault
    .size UsageFault, . - UsageFault
"#
);

#[no_mangle]
extern "C" fn nano_rx_memory_management_fault(frame: *const ExceptionFrame) -> ! {
    capture_and_report(ErrorCode::FaultMemManage, "MemManage", frame)
}

#[no_mangle]
extern "C" fn nano_rx_bus_fault(frame: *const ExceptionFrame) -> ! {
    capture_and_report(ErrorCode::FaultBus, "BusFault", frame)
}

#[no_mangle]
extern "C" fn nano_rx_usage_fault(frame: *const ExceptionFrame) -> ! {
    capture_and_report(ErrorCode::FaultUsage, "UsageFault", frame)
}

/// HardFault handler called by the custom trampoline with the stacked frame
/// address for both MSP and PSP fault entries. If `CFSR.MSTKERR` is set, the
/// shared capture path reports a MemManage stacking error without reading the
/// frame.
#[no_mangle]
extern "C" fn nano_rx_hard_fault(frame: *const ExceptionFrame) -> ! {
    capture_and_report(ErrorCode::FaultHard, "HardFault", frame)
}
