//! Simulated robot task for the product image.
//!
//! The task runs the shared deterministic controller and stops the simulated
//! motors on every safe-state decision. With the `blackbox` feature enabled it
//! also records every step in the persistent black box and supports the
//! sensor-failure/crash demo; without the black box the safe-stop behavior is
//! unchanged and no recorder storage is compiled in.

use cortex_m_arch::preempt;
#[cfg(feature = "blackbox")]
use kernel::blackbox::{BlackBoxFreezeReason, BlackBoxRecord};
use kernel::robot::{
    ControlSettings, RobotController, RobotInputs, SimulatedTwoWheelRobot,
    ROBOT_DEFAULT_TARGET_DISTANCE_MM,
};
#[cfg(feature = "blackbox")]
use kernel::safety::SafeStateReason;

#[cfg(feature = "blackbox")]
use crate::blackbox_app;

/// Shared safe-stop action used by every robot build.
///
/// Both motors are driven to zero through this out-of-line helper so ELF
/// verification can prove the safe-stop path is present in every build that
/// enables the robot task, with or without the black box or USB storage
/// features.
#[inline(never)]
fn robot_safe_stop(robot: &mut SimulatedTwoWheelRobot) {
    core::hint::black_box(robot).stop_motors();
}

/// Simulated robot control period in kernel ticks.
pub const ROBOT_CONTROL_PERIOD_TICKS: u32 = 5;
/// Initial simulated distance to the target in millimetres.
pub const ROBOT_INITIAL_DISTANCE_MM: i32 = 800;
/// Normal driving steps recorded before the demo injects its sensor failure.
#[cfg(feature = "blackbox")]
pub const DEMO_DRIVE_STEPS: u32 = 4;

/// Product robot control task: runs the shared simulated robot and stops the
/// simulated motors on every safe-state decision.
///
/// With the `blackbox` feature, every control step is also recorded in the
/// persistent black box and the sensor-failure demo is available. Without it,
/// the task still applies the same safe-stop behavior and includes no black-box
/// code or storage.
#[cfg(feature = "blackbox")]
pub extern "C" fn robot_task(_arg: u32) -> ! {
    let settings = ControlSettings::default_settings();
    let mut robot = SimulatedTwoWheelRobot::new(ROBOT_INITIAL_DISTANCE_MM);
    let mut controller = RobotController::new(settings);
    let mut arm_next = true;
    let mut demo_requested = false;
    let mut demo_steps_remaining = 0u32;

    loop {
        if blackbox_app::take_clear_request() {
            robot = SimulatedTwoWheelRobot::new(ROBOT_INITIAL_DISTANCE_MM);
            controller = RobotController::new(settings);
            arm_next = true;
            demo_requested = false;
            demo_steps_remaining = 0;
        }
        if blackbox_app::take_demo_request() {
            // Start the demo from a known approach so the recorded evidence
            // shows the robot driving with changing nonzero outputs before
            // the sensor failure is injected. Keep the controller and its
            // safety state continuous so replay from the oldest record stays
            // exact; only the simulated plant restarts at the initial distance.
            demo_requested = true;
            demo_steps_remaining = DEMO_DRIVE_STEPS;
            robot = SimulatedTwoWheelRobot::new(ROBOT_INITIAL_DISTANCE_MM);
        }
        if blackbox_app::is_frozen() {
            // Preserve the frozen evidence and keep the simulated motors off
            // until an operator clears the failure record.
            robot_safe_stop(&mut robot);
            let _ = preempt::sleep(50);
            continue;
        }
        if demo_requested && demo_steps_remaining == 0 {
            robot.inject_sensor_fault();
        }

        let tick = preempt::now();
        if arm_next {
            let _ = controller.arm(tick);
        }
        let sensors = robot.sensors();
        let inputs = RobotInputs::from_sensors(tick, sensors);
        let sensor_fault = !inputs.distance.valid;
        let pre_state = controller.safety_snapshot();
        let decision = controller.step(&inputs);
        let mut record = BlackBoxRecord::from_decision(&inputs, &decision);
        record.set_arm_requested(arm_next);
        record.set_pre_step_state(pre_state);

        let should_freeze = blackbox_app::with_blackbox(|blackbox| {
            if blackbox.is_frozen() {
                return true;
            }
            let _ = blackbox.push(record);
            let freeze_reason = match decision.safe_state {
                Some(SafeStateReason::Fault) if sensor_fault => {
                    Some(BlackBoxFreezeReason::SensorFailure)
                }
                Some(reason) => BlackBoxFreezeReason::from_safe_state(reason),
                None => None,
            };
            if let Some(freeze_reason) = freeze_reason {
                let _ = blackbox.freeze(freeze_reason);
                return true;
            }
            false
        })
        .unwrap_or(true);

        if demo_requested && demo_steps_remaining > 0 {
            demo_steps_remaining -= 1;
        }
        robot.apply_outputs(decision.output);
        robot.step();
        arm_next = false;

        if should_freeze {
            robot_safe_stop(&mut robot);
            if demo_requested {
                blackbox_app::mark_demo_crashed();
                panic!("blackbox demo crash after sensor failure");
            }
            let _ = preempt::sleep(1000);
            continue;
        }

        let _ = preempt::sleep(ROBOT_CONTROL_PERIOD_TICKS);
    }
}

/// Product robot control task without the optional black-box recorder.
///
/// The safe-stop path is identical: any safe-state decision or controller
/// fault stops the simulated motors and keeps them stopped.
#[cfg(not(feature = "blackbox"))]
pub extern "C" fn robot_task(_arg: u32) -> ! {
    let settings = ControlSettings::default_settings();
    let mut robot = SimulatedTwoWheelRobot::new(ROBOT_INITIAL_DISTANCE_MM);
    let mut controller = RobotController::new(settings);
    let mut arm_next = true;

    loop {
        let tick = preempt::now();
        if arm_next {
            let _ = controller.arm(tick);
        }
        let sensors = robot.sensors();
        let inputs = RobotInputs::from_sensors(tick, sensors);
        let decision = controller.step(&inputs);
        let should_freeze = decision.safe_state.is_some();

        robot.apply_outputs(decision.output);
        robot.step();
        arm_next = false;

        if should_freeze {
            robot_safe_stop(&mut robot);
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
