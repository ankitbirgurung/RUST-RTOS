//! Persistent robot black box storage for the product image.
//!
//! This module is compiled only when the `blackbox` feature is enabled. It
//! owns the fixed-capacity `BlackBox<64>` in `.uninit`, the task-context
//! mutex, the one-command demo stage marker, and the fatal safe-state hook
//! that freezes the recorder on failures. The simulated robot task uses it
//! when the `robot` feature is also enabled; the shell can dump and clear it
//! even in a build that leaves the robot task out.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m_arch::preempt;
use kernel::blackbox::{BlackBox, BlackBoxFreezeReason};
use kernel::robot::ControlSettings;
use kernel::safety::SafeStateReason;

/// Number of control steps retained in the persistent ring buffer.
pub const BLACKBOX_CAPACITY: usize = 64;

/// Wrapper that lets the single persistent black box live in a `static`.
struct PersistentBlackBox(UnsafeCell<BlackBox<BLACKBOX_CAPACITY>>);

// SAFETY: all task-context accesses go through `BLACKBOX_LOCK`; the fatal hook
// is the only other writer and runs after the interrupted context can no longer
// make progress (fault/panic/watchdog/reset).
unsafe impl Sync for PersistentBlackBox {}

#[link_section = ".uninit"]
static BLACKBOX: PersistentBlackBox = PersistentBlackBox(UnsafeCell::new(BlackBox::uninit()));

/// Persistent demo stage in `.uninit`: 0 = none, 1 = requested, 2 = crashed.
#[link_section = ".uninit"]
static mut DEMO_STAGE: u32 = 0;

const DEMO_STAGE_NONE: u32 = 0;
const DEMO_STAGE_REQUESTED: u32 = 1;
const DEMO_STAGE_CRASHED: u32 = 2;

static BLACKBOX_LOCK: preempt::Mutex = preempt::Mutex::new();
static DEMO_REQUEST: AtomicBool = AtomicBool::new(false);
static CLEAR_REQUEST: AtomicBool = AtomicBool::new(false);
/// Last reason delivered to the safe-state hook; `0xFF` means none yet.
static HOOK_REASON: AtomicU32 = AtomicU32::new(0xFF);

/// Returns the last safe-state reason delivered to the installed hook.
pub fn hook_reason() -> Option<SafeStateReason> {
    let value = HOOK_REASON.load(Ordering::Acquire);
    if value == 0xFF {
        None
    } else {
        Some(SafeStateReason::from_u8(value as u8))
    }
}

/// Returns the persistent black box without taking the task mutex.
///
/// # Safety
///
/// Callers must be either single-threaded boot code before the scheduler starts
/// or the fatal safe-state hook. Task-context callers must use
/// [`with_blackbox`] instead.
unsafe fn blackbox_unchecked() -> *mut BlackBox<BLACKBOX_CAPACITY> {
    BLACKBOX.0.get()
}

/// Initializes or restores the persistent black box.
///
/// Must be called once at boot before any task can access it. A valid box from
/// before a reset is preserved, including its frozen state and records.
pub fn init() {
    // SAFETY: called once from `main` before the scheduler starts.
    let was_valid = unsafe { (*blackbox_unchecked()).verify().is_ok() };
    // SAFETY: called once from `main` before the scheduler starts.
    unsafe {
        (*blackbox_unchecked()).init(ControlSettings::default_settings());
    }
    if !was_valid {
        // First boot or corrupt RAM: a stale demo stage is not meaningful.
        write_demo_stage(DEMO_STAGE_NONE);
    }
    DEMO_REQUEST.store(false, Ordering::Release);
    CLEAR_REQUEST.store(false, Ordering::Release);
    HOOK_REASON.store(0xFF, Ordering::Release);
}

fn read_demo_stage() -> u32 {
    // SAFETY: `DEMO_STAGE` is a 4-byte-aligned static in `.uninit`; volatile
    // access reads whatever the previous boot left in RAM.
    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(DEMO_STAGE)) }
}

fn write_demo_stage(stage: u32) {
    // SAFETY: as above; volatile write records the demo stage across reset.
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(DEMO_STAGE), stage) }
}

/// Marks the persistent demo stage as crashed before the demo panics.
pub fn mark_demo_crashed() {
    write_demo_stage(DEMO_STAGE_CRASHED);
}

/// Requests the one-command demo: the robot task injects a distance-sensor
/// fault, records and freezes the failure, then crashes into a reset.
///
/// Returns `false` if the recorder is already frozen (for example after an
/// earlier failure or demo), in which case no new request is armed.
pub fn request_demo() -> bool {
    if is_frozen() {
        return false;
    }
    write_demo_stage(DEMO_STAGE_REQUESTED);
    DEMO_REQUEST.store(true, Ordering::Release);
    true
}

/// Takes and clears a pending demo request for the robot task.
pub fn take_demo_request() -> bool {
    DEMO_REQUEST.swap(false, Ordering::AcqRel)
}

/// Takes and clears a pending clear request for the robot task.
pub fn take_clear_request() -> bool {
    CLEAR_REQUEST.swap(false, Ordering::AcqRel)
}

/// Returns whether the previous boot crashed in the demo and clears the
/// persistent request so the dump is printed only once after reboot.
pub fn take_demo_dump_request() -> bool {
    if read_demo_stage() == DEMO_STAGE_CRASHED {
        write_demo_stage(DEMO_STAGE_NONE);
        true
    } else {
        false
    }
}

/// Runs `f` with the black box mutex held.
///
/// Returns `None` if the mutex is unavailable (for example from an interrupt
/// context or while another task owns it for too long).
pub fn with_blackbox<R>(f: impl FnOnce(&mut BlackBox<BLACKBOX_CAPACITY>) -> R) -> Option<R> {
    if BLACKBOX_LOCK.lock().is_err() {
        return None;
    }
    // SAFETY: the mutex serializes every task-context access. The fatal hook
    // only runs when this task can no longer continue.
    let result = f(unsafe { &mut *blackbox_unchecked() });
    let _ = BLACKBOX_LOCK.unlock();
    Some(result)
}

/// Freezes the persistent black box from task context.
pub fn freeze(reason: BlackBoxFreezeReason) -> bool {
    with_blackbox(|blackbox| blackbox.freeze(reason)).unwrap_or(false)
}

/// Clears the persistent black box, including a latched failure, and asks the
/// robot task to restart from a fresh boot-safe controller.
///
/// Returns `false` if the black-box mutex is unavailable.
pub fn clear() -> bool {
    let cleared = with_blackbox(|blackbox| {
        let settings = blackbox.settings();
        blackbox.clear(settings);
    })
    .is_some();
    if cleared {
        write_demo_stage(DEMO_STAGE_NONE);
        DEMO_REQUEST.store(false, Ordering::Release);
        CLEAR_REQUEST.store(true, Ordering::Release);
    }
    cleared
}

/// Installs the safe-state hook body: latch the reason and freeze the box on
/// failures.
///
/// Runs in fault, panic, watchdog, and reset paths. Boot and reset are normal
/// safe states, so they do not freeze the recorder (motors stay gated by the
/// safe-state latch). It only touches static memory and performs no blocking
/// or allocation.
pub fn on_safe_state(reason: SafeStateReason) {
    HOOK_REASON.store(u32::from(reason.as_u8()), Ordering::Release);
    let Some(freeze_reason) = BlackBoxFreezeReason::from_safe_state(reason) else {
        return;
    };
    // SAFETY: fatal paths have exclusive control of the system; no task can
    // resume after the hook returns to its fatal reporter/reset path.
    let blackbox = unsafe { &mut *blackbox_unchecked() };
    let _ = blackbox.freeze(freeze_reason);
}

/// Returns whether the persistent black box is currently frozen.
pub fn is_frozen() -> bool {
    with_blackbox(|blackbox| blackbox.is_frozen()).unwrap_or(true)
}
