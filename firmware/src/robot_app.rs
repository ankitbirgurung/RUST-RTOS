//! Persistent robot black box and simulated robot task for the product image.
//!
//! The black box lives in the `.uninit` RAM section so a Cortex-M reset does
//! not clear it. It is protected by a kernel mutex for task-context access and
//! by a short fatal-hook path that freezes the recorder when the safe-state
//! hook fires. The simulated robot task runs the shared deterministic
//! controller and records every step; it stops recording as soon as the
//! recorder is frozen.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m_arch::preempt;
use kernel::blackbox::{BlackBox, BlackBoxFreezeReason, BlackBoxRecord};
use kernel::robot::{
    ControlSettings, RobotController, RobotInputs, SimulatedTwoWheelRobot,
    ROBOT_DEFAULT_TARGET_DISTANCE_MM,
};
use kernel::safety::SafeStateReason;

/// Number of control steps retained in the persistent ring buffer.
pub const BLACKBOX_CAPACITY: usize = 64;
/// Simulated robot control period in kernel ticks.
pub const ROBOT_CONTROL_PERIOD_TICKS: u32 = 5;
/// Initial simulated distance to the target in millimetres.
pub const ROBOT_INITIAL_DISTANCE_MM: i32 = 800;

/// Wrapper that lets the single persistent black box live in a `static`.
struct PersistentBlackBox(UnsafeCell<BlackBox<BLACKBOX_CAPACITY>>);

// SAFETY: all task-context accesses go through `BLACKBOX_LOCK`; the fatal hook
// is the only other writer and runs after the interrupted context can no longer
// make progress (fault/panic/watchdog/reset).
unsafe impl Sync for PersistentBlackBox {}

#[link_section = ".uninit"]
static BLACKBOX: PersistentBlackBox = PersistentBlackBox(UnsafeCell::new(BlackBox::uninit()));

static BLACKBOX_LOCK: preempt::Mutex = preempt::Mutex::new();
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
    unsafe {
        (*blackbox_unchecked()).init(ControlSettings::default_settings());
    }
    HOOK_REASON.store(0xFF, Ordering::Release);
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

/// Installs the safe-state hook body: latch the reason and freeze the box.
///
/// Runs in fault, panic, watchdog, and reset paths. It only touches static
/// memory and performs no blocking or allocation.
pub fn on_safe_state(reason: SafeStateReason) {
    HOOK_REASON.store(u32::from(reason.as_u8()), Ordering::Release);
    // SAFETY: fatal paths have exclusive control of the system; no task can
    // resume after the hook returns to its fatal reporter/reset path.
    let blackbox = unsafe { &mut *blackbox_unchecked() };
    let freeze_reason =
        BlackBoxFreezeReason::from_safe_state(reason).unwrap_or(BlackBoxFreezeReason::Fault);
    let _ = blackbox.freeze(freeze_reason);
}

/// Returns whether the persistent black box is currently frozen.
pub fn is_frozen() -> bool {
    with_blackbox(|blackbox| blackbox.is_frozen()).unwrap_or(true)
}

/// Product robot control task: runs the shared simulated robot and records
/// every control step in the persistent black box.
pub extern "C" fn robot_task(_arg: u32) -> ! {
    let settings = ControlSettings::default_settings();
    let mut robot = SimulatedTwoWheelRobot::new(ROBOT_INITIAL_DISTANCE_MM);
    let mut controller = RobotController::new(settings);
    let mut arm_next = true;

    loop {
        if is_frozen() {
            // Preserve the frozen evidence and keep the simulated motors off.
            robot.stop_motors();
            let _ = preempt::sleep(1000);
            continue;
        }

        let tick = preempt::now();
        if arm_next {
            let _ = controller.arm(tick);
        }
        let sensors = robot.sensors();
        let inputs = RobotInputs::from_sensors(tick, sensors);
        let decision = controller.step(&inputs);
        let mut record = BlackBoxRecord::from_decision(&inputs, &decision);
        record.set_arm_requested(arm_next);

        let should_freeze = with_blackbox(|blackbox| {
            if blackbox.is_frozen() {
                return true;
            }
            let _ = blackbox.push(record);
            if let Some(reason) = decision.safe_state {
                if let Some(freeze_reason) = BlackBoxFreezeReason::from_safe_state(reason) {
                    let _ = blackbox.freeze(freeze_reason);
                    return true;
                }
            }
            false
        })
        .unwrap_or(true);

        robot.apply_outputs(decision.output);
        robot.step();
        arm_next = false;

        if should_freeze {
            robot.stop_motors();
            let _ = preempt::sleep(1000);
            continue;
        }

        let _ = preempt::sleep(ROBOT_CONTROL_PERIOD_TICKS);
    }
}

/// Convenience for diagnostics: the default target distance used by the
/// product robot task.
pub const fn target_distance_mm() -> i32 {
    ROBOT_DEFAULT_TARGET_DISTANCE_MM
}
