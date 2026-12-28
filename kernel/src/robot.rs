//! Deterministic two-wheeled robot simulation, drivers, control, and safety.
//!
//! The module is hardware-independent and runs unchanged on the Cortex-M
//! target and on the host. It contains no `unsafe` code and no heap allocation.
//! Motor, encoder, and distance-sensor drivers are represented by small traits
//! with simulated implementations; [`RobotController`] computes the same
//! integer control decision for the same [`RobotInputs`] and
//! [`ControlSettings`], and gates motor outputs through a [`SafeState`].

use crate::motor::{EncoderSample, SimulatedEncoder, MOTOR_MAX_COMMAND};
use crate::safety::{SafeState, SafeStateReason, SafeStateSnapshot};
use crate::time::Tick;

/// Default distance target in millimetres.
pub const ROBOT_DEFAULT_TARGET_DISTANCE_MM: i32 = 500;
/// Default proportional distance gain.
pub const ROBOT_DEFAULT_GAIN: i32 = 2;
/// Default velocity damping gain.
pub const ROBOT_DEFAULT_DAMPING_GAIN: i32 = 1;
/// Default wheel-balance gain.
pub const ROBOT_DEFAULT_BALANCE_GAIN: i32 = 1;
/// Default command timeout in kernel ticks.
pub const ROBOT_DEFAULT_COMMAND_TIMEOUT_TICKS: u32 = 25;
/// Default maximum absolute wheel command.
pub const ROBOT_MAX_COMMAND: i16 = MOTOR_MAX_COMMAND;

/// Two-wheel motor command in milli-duty units (`-1000..=1000` per wheel).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotorOutput {
    /// Left wheel command.
    pub left: i16,
    /// Right wheel command.
    pub right: i16,
}

impl MotorOutput {
    /// Both wheels off.
    pub const ZERO: Self = Self { left: 0, right: 0 };

    /// Creates a two-wheel command.
    pub const fn new(left: i16, right: i16) -> Self {
        Self { left, right }
    }

    /// Returns whether both wheels are commanded off.
    pub const fn is_zero(self) -> bool {
        self.left == 0 && self.right == 0
    }

    /// Clamps both wheel commands to `+/- limit`.
    pub fn clamped(self, limit: i16) -> Self {
        let limit = limit.abs();
        Self {
            left: self.left.clamp(-limit, limit),
            right: self.right.clamp(-limit, limit),
        }
    }
}

/// One distance-sensor reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DistanceReading {
    /// Measured distance in millimetres.
    pub distance_mm: i32,
    /// Whether the sensor produced a valid measurement.
    pub valid: bool,
}

impl DistanceReading {
    /// Creates a valid distance reading.
    pub const fn valid(distance_mm: i32) -> Self {
        Self {
            distance_mm,
            valid: true,
        }
    }

    /// Creates a failed/invalid sensor reading.
    pub const fn fault() -> Self {
        Self {
            distance_mm: 0,
            valid: false,
        }
    }
}

/// Motor driver abstraction.
pub trait MotorDriver {
    /// Applies a clamped command to the motor.
    fn set_output(&mut self, command: i16);
    /// Returns the currently applied command.
    fn output(&self) -> i16;
    /// Turns the motor off.
    fn stop(&mut self);
}

/// Encoder driver abstraction.
pub trait EncoderDriver {
    /// Returns the latest encoder sample.
    fn read(&self) -> EncoderSample;
}

/// Distance-sensor driver abstraction.
pub trait DistanceSensorDriver {
    /// Returns the latest distance reading.
    fn read(&self) -> DistanceReading;
}

/// Simulated motor driver that starts off and clamps every command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimulatedMotorDriver {
    output: i16,
}

impl SimulatedMotorDriver {
    /// Creates a motor driver with its output off.
    pub const fn new() -> Self {
        Self { output: 0 }
    }
}

impl Default for SimulatedMotorDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl MotorDriver for SimulatedMotorDriver {
    fn set_output(&mut self, command: i16) {
        self.output = command.clamp(-MOTOR_MAX_COMMAND, MOTOR_MAX_COMMAND);
    }

    fn output(&self) -> i16 {
        self.output
    }

    fn stop(&mut self) {
        self.output = 0;
    }
}

impl EncoderDriver for SimulatedEncoder {
    fn read(&self) -> EncoderSample {
        self.sample()
    }
}

/// Simulated distance sensor with fault-injection support.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimulatedDistanceSensor {
    distance_mm: i32,
    valid: bool,
}

impl SimulatedDistanceSensor {
    /// Creates a valid distance sensor at `distance_mm`.
    pub const fn new(distance_mm: i32) -> Self {
        Self {
            distance_mm,
            valid: true,
        }
    }

    /// Injects a sensor fault so reads report an invalid measurement.
    pub fn inject_fault(&mut self) {
        self.valid = false;
    }

    /// Clears an injected sensor fault.
    pub fn clear_fault(&mut self) {
        self.valid = true;
    }

    /// Sets the measured distance and marks the sensor valid.
    pub fn set_distance_mm(&mut self, distance_mm: i32) {
        self.distance_mm = distance_mm;
        self.valid = true;
    }

    /// Returns the raw simulated distance in millimetres.
    pub const fn distance_mm(&self) -> i32 {
        self.distance_mm
    }

    /// Returns whether the sensor is currently valid.
    pub const fn is_valid(&self) -> bool {
        self.valid
    }

    fn advance_by(&mut self, delta_mm: i32) {
        self.distance_mm = self.distance_mm.saturating_sub(delta_mm);
    }
}

impl DistanceSensorDriver for SimulatedDistanceSensor {
    fn read(&self) -> DistanceReading {
        if self.valid {
            DistanceReading::valid(self.distance_mm)
        } else {
            DistanceReading::fault()
        }
    }
}

/// Sensor snapshot produced by a robot step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RobotSensors {
    /// Left encoder sample.
    pub left_encoder: EncoderSample,
    /// Right encoder sample.
    pub right_encoder: EncoderSample,
    /// Distance-sensor reading.
    pub distance: DistanceReading,
}

/// Simulated two-wheeled robot with motor, encoder, and distance drivers.
///
/// The robot starts stationary with its motors off. Calling
/// [`apply_outputs`](Self::apply_outputs) writes the simulated motor drivers,
/// and [`step`](Self::step) advances both encoder plants and the distance
/// sensor deterministically from those driver outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimulatedTwoWheelRobot {
    left_motor: SimulatedMotorDriver,
    right_motor: SimulatedMotorDriver,
    left_encoder: SimulatedEncoder,
    right_encoder: SimulatedEncoder,
    distance_sensor: SimulatedDistanceSensor,
}

impl SimulatedTwoWheelRobot {
    /// Creates a robot at encoder zero with the given initial distance.
    pub const fn new(initial_distance_mm: i32) -> Self {
        Self {
            left_motor: SimulatedMotorDriver::new(),
            right_motor: SimulatedMotorDriver::new(),
            left_encoder: SimulatedEncoder::new(0),
            right_encoder: SimulatedEncoder::new(0),
            distance_sensor: SimulatedDistanceSensor::new(initial_distance_mm),
        }
    }

    /// Applies the two motor driver outputs.
    pub fn apply_outputs(&mut self, outputs: MotorOutput) {
        self.left_motor.set_output(outputs.left);
        self.right_motor.set_output(outputs.right);
    }

    /// Stops both simulated motors.
    pub fn stop_motors(&mut self) {
        self.left_motor.stop();
        self.right_motor.stop();
    }

    /// Returns the current simulated motor driver outputs.
    pub fn motor_outputs(&self) -> MotorOutput {
        MotorOutput::new(self.left_motor.output(), self.right_motor.output())
    }

    /// Reads the current sensor snapshot without advancing the plant.
    pub fn sensors(&self) -> RobotSensors {
        RobotSensors {
            left_encoder: self.left_encoder.read(),
            right_encoder: self.right_encoder.read(),
            distance: self.distance_sensor.read(),
        }
    }

    /// Injects a distance-sensor fault.
    pub fn inject_sensor_fault(&mut self) {
        self.distance_sensor.inject_fault();
    }

    /// Clears an injected distance-sensor fault.
    pub fn clear_sensor_fault(&mut self) {
        self.distance_sensor.clear_fault();
    }

    /// Sets the simulated distance measurement.
    pub fn set_distance_mm(&mut self, distance_mm: i32) {
        self.distance_sensor.set_distance_mm(distance_mm);
    }

    /// Advances the simulated plant by one control tick.
    ///
    /// Both encoders step from the current motor driver outputs. When the
    /// distance sensor is valid, its measurement changes by the average wheel
    /// delta so forward motion reduces the measured distance.
    pub fn step(&mut self) -> RobotSensors {
        let left_command = self.left_motor.output();
        let right_command = self.right_motor.output();
        let left = self.left_encoder.step(left_command);
        let right = self.right_encoder.step(right_command);
        let average_delta = (left.delta_counts + right.delta_counts) / 2;
        self.distance_sensor.advance_by(average_delta);
        RobotSensors {
            left_encoder: left,
            right_encoder: right,
            distance: self.distance_sensor.read(),
        }
    }
}

/// Control inputs sampled once per robot control tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RobotInputs {
    /// Kernel tick at which the inputs were sampled.
    pub tick: Tick,
    /// Left encoder sample.
    pub left_encoder: EncoderSample,
    /// Right encoder sample.
    pub right_encoder: EncoderSample,
    /// Distance-sensor reading.
    pub distance: DistanceReading,
    /// Latched emergency-stop request for this tick.
    pub emergency_stop: bool,
    /// External fault request for this tick.
    pub fault: bool,
}

impl RobotInputs {
    /// Creates inputs from a sensor snapshot and zeroed control flags.
    pub const fn from_sensors(tick: Tick, sensors: RobotSensors) -> Self {
        Self {
            tick,
            left_encoder: sensors.left_encoder,
            right_encoder: sensors.right_encoder,
            distance: sensors.distance,
            emergency_stop: false,
            fault: false,
        }
    }
}

/// Tunable robot control settings used by the controller and replay tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlSettings {
    /// Desired distance to the target in millimetres.
    pub target_distance_mm: i32,
    /// Proportional distance error gain.
    pub gain: i32,
    /// Velocity damping gain.
    pub damping_gain: i32,
    /// Wheel encoder balance gain.
    pub balance_gain: i32,
    /// Maximum absolute wheel command.
    pub max_command: i16,
    /// Command timeout in kernel ticks.
    pub command_timeout_ticks: u32,
}

impl ControlSettings {
    /// Returns the default control settings.
    pub const fn default_settings() -> Self {
        Self {
            target_distance_mm: ROBOT_DEFAULT_TARGET_DISTANCE_MM,
            gain: ROBOT_DEFAULT_GAIN,
            damping_gain: ROBOT_DEFAULT_DAMPING_GAIN,
            balance_gain: ROBOT_DEFAULT_BALANCE_GAIN,
            max_command: ROBOT_MAX_COMMAND,
            command_timeout_ticks: ROBOT_DEFAULT_COMMAND_TIMEOUT_TICKS,
        }
    }
}

impl Default for ControlSettings {
    fn default() -> Self {
        Self::default_settings()
    }
}

/// Result of one deterministic control decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlDecision {
    /// Controller request before any driver/safety gating.
    pub command: MotorOutput,
    /// Motor output actually applied to the drivers.
    pub output: MotorOutput,
    /// Active safe-state reason after this decision, if any.
    pub safe_state: Option<SafeStateReason>,
}

/// Deterministic two-wheel robot controller with latched safe-state logic.
///
/// The controller starts in the boot-safe state. It must be armed explicitly;
/// a fault flag, invalid distance reading, emergency stop, or command timeout
/// latches the safe state and forces both outputs to zero. The same integer
/// arithmetic is used by firmware and the host replay tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RobotController {
    settings: ControlSettings,
    safety: SafeState,
}

impl RobotController {
    /// Creates a boot-safe controller with `settings`.
    pub const fn new(settings: ControlSettings) -> Self {
        Self {
            settings,
            safety: SafeState::new(settings.command_timeout_ticks),
        }
    }

    /// Returns the active control settings.
    pub const fn settings(&self) -> ControlSettings {
        self.settings
    }

    /// Returns the active safe-state reason, or `None` while armed.
    pub const fn safe_state(&self) -> Option<SafeStateReason> {
        self.safety.reason()
    }

    /// Returns whether the controller is currently safe (outputs off).
    pub const fn is_safe(&self) -> bool {
        self.safety.is_safe()
    }

    /// Returns whether the controller has been armed.
    pub const fn is_armed(&self) -> bool {
        self.safety.is_armed()
    }

    /// Captures the safety state immediately before a control step.
    pub const fn safety_snapshot(&self) -> SafeStateSnapshot {
        self.safety.snapshot()
    }

    /// Seeds the controller safety state from a recorded snapshot.
    ///
    /// Returns `false` without changing the controller if the snapshot is
    /// inconsistent.
    pub fn restore_safety_state(&mut self, snapshot: SafeStateSnapshot) -> bool {
        self.safety.restore(snapshot)
    }

    /// Arms the controller from the boot/cleared state.
    pub fn arm(&mut self, now: Tick) -> bool {
        self.safety.arm(now)
    }

    /// Latches an emergency stop.
    pub fn emergency_stop(&mut self) {
        self.safety.emergency_stop();
    }

    /// Latches a fatal fault reason.
    pub fn trip(&mut self, reason: SafeStateReason) {
        self.safety.trip(reason);
    }

    /// Clears an operator-recoverable emergency-stop/timeout latch.
    pub fn clear_operator_latch(&mut self) -> bool {
        self.safety.clear_operator_latch()
    }

    /// Computes the deterministic control law without safety gating.
    fn compute_command(&self, inputs: &RobotInputs) -> MotorOutput {
        let limit = i64::from(self.settings.max_command.clamp(0, MOTOR_MAX_COMMAND));
        let distance_error =
            i64::from(inputs.distance.distance_mm) - i64::from(self.settings.target_distance_mm);
        let average_velocity = (i64::from(inputs.left_encoder.velocity_counts_per_tick)
            + i64::from(inputs.right_encoder.velocity_counts_per_tick))
            / 2;
        let raw = i64::from(self.settings.gain) * distance_error
            - i64::from(self.settings.damping_gain) * average_velocity;
        let base = raw.clamp(-limit, limit);
        let balance_error = i64::from(inputs.left_encoder.position_counts)
            - i64::from(inputs.right_encoder.position_counts);
        let steer = (i64::from(self.settings.balance_gain) * balance_error).clamp(-limit, limit);
        let left = (base - steer).clamp(-limit, limit) as i16;
        let right = (base + steer).clamp(-limit, limit) as i16;
        MotorOutput::new(left, right)
    }

    /// Runs one deterministic control step and returns the decision.
    pub fn step(&mut self, inputs: &RobotInputs) -> ControlDecision {
        if inputs.fault || !inputs.distance.valid {
            self.safety.trip(SafeStateReason::Fault);
        }
        if inputs.emergency_stop {
            self.safety.emergency_stop();
        }
        if self.safety.check_timeout(inputs.tick) {
            return self.safe_decision();
        }
        let command = self.compute_command(inputs);
        let _ = self.safety.record_command(inputs.tick);
        let output = MotorOutput::new(
            self.safety.gate(command.left),
            self.safety.gate(command.right),
        );
        ControlDecision {
            command,
            output,
            safe_state: self.safety.reason(),
        }
    }

    fn safe_decision(&self) -> ControlDecision {
        ControlDecision {
            command: MotorOutput::ZERO,
            output: MotorOutput::ZERO,
            safe_state: self.safety.reason(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::deadline_after;

    fn sample(position: i32, velocity: i32) -> EncoderSample {
        EncoderSample {
            position_counts: position,
            delta_counts: 0,
            velocity_counts_per_tick: velocity,
        }
    }

    #[test]
    fn simulated_drivers_start_off_clamp_and_stop() {
        let mut motor = SimulatedMotorDriver::new();
        assert_eq!(motor.output(), 0);
        motor.set_output(1500);
        assert_eq!(motor.output(), MOTOR_MAX_COMMAND);
        motor.set_output(-1500);
        assert_eq!(motor.output(), -MOTOR_MAX_COMMAND);
        motor.stop();
        assert_eq!(motor.output(), 0);

        let encoder = SimulatedEncoder::new(10);
        assert_eq!(encoder.read().position_counts, 10);
        let sensor = SimulatedDistanceSensor::new(750);
        assert_eq!(sensor.read(), DistanceReading::valid(750));
        let mut faulted = sensor;
        faulted.inject_fault();
        assert_eq!(faulted.read(), DistanceReading::fault());
        faulted.clear_fault();
        assert!(faulted.read().valid);
    }

    #[test]
    fn simulated_two_wheel_robot_advances_encoders_and_distance() {
        let mut robot = SimulatedTwoWheelRobot::new(1000);
        assert!(robot.motor_outputs().is_zero());
        robot.apply_outputs(MotorOutput::new(1000, 1000));
        let sensors = robot.step();
        assert_eq!(sensors.left_encoder.position_counts, 50);
        assert_eq!(sensors.right_encoder.position_counts, 50);
        assert_eq!(sensors.left_encoder.velocity_counts_per_tick, 50);
        assert_eq!(sensors.distance, DistanceReading::valid(950));
        let next = robot.step();
        assert_eq!(next.left_encoder.position_counts, 125);
        assert_eq!(next.distance.distance_mm, 875);

        robot.apply_outputs(MotorOutput::new(-1000, -1000));
        let reverse = robot.step();
        assert_eq!(reverse.left_encoder.velocity_counts_per_tick, -12);
        assert_eq!(reverse.distance.distance_mm, 887);
    }

    #[test]
    fn controller_is_boot_safe_and_computes_deterministic_command() {
        let mut controller = RobotController::new(ControlSettings::default_settings());
        let inputs = RobotInputs {
            tick: 0,
            left_encoder: sample(0, 0),
            right_encoder: sample(0, 0),
            distance: DistanceReading::valid(800),
            emergency_stop: false,
            fault: false,
        };
        let boot = controller.step(&inputs);
        assert_eq!(boot.command, MotorOutput::ZERO);
        assert_eq!(boot.output, MotorOutput::ZERO);
        assert_eq!(boot.safe_state, Some(SafeStateReason::Boot));
        assert!(controller.is_safe());
        assert!(controller.arm(0));
        let decision = controller.step(&inputs);
        assert_eq!(decision.command, MotorOutput::new(600, 600));
        assert_eq!(decision.output, MotorOutput::new(600, 600));
        assert_eq!(decision.safe_state, None);

        // Damping uses the average encoder velocity and balance uses encoder
        // position differences; both are deterministic integer operations.
        let mut controller = RobotController::new(ControlSettings {
            target_distance_mm: 500,
            gain: 2,
            damping_gain: 1,
            balance_gain: 2,
            max_command: 400,
            command_timeout_ticks: 25,
        });
        assert!(controller.arm(0));
        let asymmetric = RobotInputs {
            tick: 1,
            left_encoder: sample(30, 20),
            right_encoder: sample(10, 10),
            distance: DistanceReading::valid(600),
            emergency_stop: false,
            fault: false,
        };
        // error = 100 -> 200; avg velocity = 15 -> 185; balance = 20 -> 40;
        // left = 185 - 40 = 145, right = 185 + 40 = 225.
        assert_eq!(
            controller.step(&asymmetric).output,
            MotorOutput::new(145, 225)
        );

        // Extremes saturate without overflow.
        let mut extreme = RobotController::new(ControlSettings {
            target_distance_mm: i32::MAX,
            gain: i32::MAX,
            damping_gain: i32::MAX,
            balance_gain: i32::MAX,
            max_command: ROBOT_MAX_COMMAND,
            command_timeout_ticks: 25,
        });
        assert!(extreme.arm(0));
        let extreme_inputs = RobotInputs {
            tick: 1,
            left_encoder: sample(i32::MIN, i32::MAX),
            right_encoder: sample(i32::MAX, i32::MIN),
            distance: DistanceReading::valid(i32::MIN),
            emergency_stop: false,
            fault: false,
        };
        let decision = extreme.step(&extreme_inputs);
        assert_eq!(decision.output, MotorOutput::new(0, -ROBOT_MAX_COMMAND));
    }

    #[test]
    fn controller_latches_emergency_stop_sensor_fault_and_timeout() {
        let settings = ControlSettings::default_settings();
        let base_inputs = RobotInputs {
            tick: 0,
            left_encoder: sample(0, 0),
            right_encoder: sample(0, 0),
            distance: DistanceReading::valid(800),
            emergency_stop: false,
            fault: false,
        };

        let mut controller = RobotController::new(settings);
        assert!(controller.arm(0));
        let mut estop = base_inputs;
        estop.emergency_stop = true;
        let decision = controller.step(&estop);
        assert_eq!(decision.output, MotorOutput::ZERO);
        assert_eq!(decision.safe_state, Some(SafeStateReason::EmergencyStop));
        assert!(!controller.arm(1));
        assert!(controller.clear_operator_latch());
        assert!(controller.arm(2));

        let mut fault = base_inputs;
        fault.tick = 2;
        fault.distance = DistanceReading::fault();
        let decision = controller.step(&fault);
        assert_eq!(decision.output, MotorOutput::ZERO);
        assert_eq!(decision.safe_state, Some(SafeStateReason::Fault));
        assert!(!controller.clear_operator_latch());

        let mut controller = RobotController::new(settings);
        assert!(controller.arm(100));
        let mut fresh = base_inputs;
        fresh.tick = 100;
        assert_eq!(controller.step(&fresh).output, MotorOutput::new(600, 600));
        fresh.tick = deadline_after(100, settings.command_timeout_ticks);
        let decision = controller.step(&fresh);
        assert_eq!(decision.output, MotorOutput::ZERO);
        assert_eq!(decision.safe_state, Some(SafeStateReason::CommandTimeout));
    }

    #[test]
    fn closed_loop_simulation_converges_and_is_repeatable() {
        fn run() -> (i32, u32, i32) {
            let mut robot = SimulatedTwoWheelRobot::new(800);
            let settings = ControlSettings::default_settings();
            let mut controller = RobotController::new(settings);
            assert!(controller.arm(0));
            let mut checksum = 0u32;
            let mut tick = 0u32;
            for _ in 0..30 {
                let sensors = robot.sensors();
                let inputs = RobotInputs::from_sensors(tick, sensors);
                let decision = controller.step(&inputs);
                checksum = checksum
                    .wrapping_mul(31)
                    .wrapping_add(decision.output.left as u16 as u32)
                    .wrapping_add(u32::from(decision.output.right as u16));
                robot.apply_outputs(decision.output);
                robot.step();
                tick += 5;
            }
            let final_sensors = robot.sensors();
            (
                final_sensors.distance.distance_mm,
                checksum,
                final_sensors.left_encoder.position_counts,
            )
        }
        let first = run();
        let second = run();
        assert_eq!(first, second);
        let (distance, checksum, position) = first;
        assert_eq!(distance, 505);
        assert_eq!(position, 295);
        assert_eq!(checksum, 0x3A67_8A06);
        assert!((distance - ROBOT_DEFAULT_TARGET_DISTANCE_MM).abs() <= 15);
    }

    #[test]
    fn every_safe_state_reason_forces_zero_motor_outputs() {
        let reasons = [
            SafeStateReason::Boot,
            SafeStateReason::EmergencyStop,
            SafeStateReason::Fault,
            SafeStateReason::Panic,
            SafeStateReason::WatchdogExpiry,
            SafeStateReason::Reset,
            SafeStateReason::CommandTimeout,
        ];
        for reason in reasons {
            let mut controller = RobotController::new(ControlSettings::default_settings());
            assert!(controller.arm(0));
            controller.trip(reason);
            let robot = SimulatedTwoWheelRobot::new(800);
            let sensors = robot.sensors();
            let decision = controller.step(&RobotInputs::from_sensors(1, sensors));
            assert_eq!(decision.command, MotorOutput::ZERO);
            assert_eq!(decision.output, MotorOutput::ZERO);
            assert_eq!(decision.safe_state, Some(reason));
            assert!(controller.is_safe());
        }
    }

    #[test]
    fn sensor_fault_stops_a_running_closed_loop_robot() {
        let mut robot = SimulatedTwoWheelRobot::new(800);
        let mut controller = RobotController::new(ControlSettings::default_settings());
        assert!(controller.arm(0));
        let sensors = robot.sensors();
        let decision = controller.step(&RobotInputs::from_sensors(0, sensors));
        assert!(!decision.output.is_zero());
        robot.apply_outputs(decision.output);
        robot.step();
        robot.inject_sensor_fault();
        let faulted = robot.sensors();
        let decision = controller.step(&RobotInputs::from_sensors(5, faulted));
        assert!(decision.output.is_zero());
        assert_eq!(decision.safe_state, Some(SafeStateReason::Fault));
        robot.apply_outputs(decision.output);
        assert!(robot.motor_outputs().is_zero());
    }
}
