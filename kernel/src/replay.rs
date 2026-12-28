//! Deterministic replay of recorded robot control steps.
//!
//! [`replay_records`] runs the shared [`RobotController`] over recorded
//! [`BlackBoxRecord`] inputs and compares each decision's command, gated motor
//! output, and safe state with what was recorded. Passing the recorded
//! [`ControlSettings`] checks that outputs match the recording; passing changed
//! settings performs the same deterministic replay for what-if analysis and
//! reports the first decision that differs.
//!
//! What-if replay intentionally reuses the recorded sensor inputs. It does not
//! simulate how changed outputs would have altered the robot's subsequent
//! motion, so the first differing decision is meaningful but later decisions
//! are not a prediction of a real robot's trajectory.

use crate::blackbox::BlackBoxRecord;
use crate::robot::{ControlSettings, MotorOutput, RobotController};
use crate::safety::SafeStateReason;
use crate::time::Tick;

/// Recorded or replayed controller decision fields compared by replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecisionSnapshot {
    /// Controller request before safety gating.
    pub command: MotorOutput,
    /// Motor output applied to the drivers.
    pub output: MotorOutput,
    /// Active safe-state reason, or `None` while armed.
    pub safe_state: Option<SafeStateReason>,
}

impl DecisionSnapshot {
    /// Builds a snapshot from a recorded black-box record.
    pub const fn from_record(record: &BlackBoxRecord) -> Self {
        Self {
            command: record.command(),
            output: record.output(),
            safe_state: record.safe_state(),
        }
    }
}

/// First decision where replay differs from the recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayDifference {
    /// Zero-based chronological record index.
    pub index: usize,
    /// Recorded sequence number.
    pub sequence: u32,
    /// Recorded kernel tick.
    pub tick: Tick,
    /// Decision stored in the black box.
    pub recorded: DecisionSnapshot,
    /// Decision produced by replaying the same inputs and settings.
    pub replayed: DecisionSnapshot,
}

/// Summary of a replay run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayReport {
    /// Number of records considered.
    pub total: usize,
    /// Number of leading records whose decisions matched.
    pub matched: usize,
    /// First differing decision, if any.
    pub first_difference: Option<ReplayDifference>,
}

impl ReplayReport {
    /// Returns whether every recorded decision matched replay.
    pub const fn outputs_match(&self) -> bool {
        self.first_difference.is_none()
    }
}

/// Replays `records` with `settings` and returns the first difference.
///
/// The controller is seeded from the pre-step safety state stored in the oldest
/// record, then each record's inputs and tick are replayed through the shared
/// [`RobotController`]. This remains exact after the ring buffer has wrapped
/// and the original arming step is no longer present. Replay stops at the first
/// differing decision and reports how many leading records matched.
pub fn replay_records(records: &[BlackBoxRecord], settings: ControlSettings) -> ReplayReport {
    let mut controller = RobotController::new(settings);
    if let Some(first) = records.first() {
        let _ = controller.restore_safety_state(first.pre_step_state());
    }
    let mut matched = 0usize;
    for (index, record) in records.iter().enumerate() {
        let inputs = record.to_inputs();
        let decision = controller.step(&inputs);
        let replayed = DecisionSnapshot {
            command: decision.command,
            output: decision.output,
            safe_state: decision.safe_state,
        };
        let recorded = DecisionSnapshot::from_record(record);
        if recorded != replayed {
            return ReplayReport {
                total: records.len(),
                matched,
                first_difference: Some(ReplayDifference {
                    index,
                    sequence: record.sequence,
                    tick: record.tick,
                    recorded,
                    replayed,
                }),
            };
        }
        matched += 1;
    }
    ReplayReport {
        total: records.len(),
        matched,
        first_difference: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blackbox::{
        BlackBox, BlackBoxFreezeReason, BlackBoxRecord, RECORD_FLAG_ARM_REQUEST,
    };
    use crate::robot::{
        ControlDecision, DistanceReading, MotorOutput, RobotInputs, SimulatedTwoWheelRobot,
    };
    use crate::safety::{SafeStateReason, SafeStateSnapshot};

    fn record_from(
        inputs: &RobotInputs,
        decision: &ControlDecision,
        arm: bool,
        pre_state: SafeStateSnapshot,
    ) -> BlackBoxRecord {
        let mut record = BlackBoxRecord::from_decision(inputs, decision);
        record.set_arm_requested(arm);
        record.set_pre_step_state(pre_state);
        record
    }

    fn recorded_run(steps: usize) -> std::vec::Vec<BlackBoxRecord> {
        let settings = ControlSettings::default_settings();
        let mut robot = SimulatedTwoWheelRobot::new(800);
        let mut controller = RobotController::new(settings);
        let mut records = std::vec::Vec::new();
        let mut tick = 0u32;
        for index in 0..steps {
            let arm = index == 0;
            if arm {
                assert!(controller.arm(tick));
            }
            let pre_state = controller.safety_snapshot();
            let inputs = RobotInputs::from_sensors(tick, robot.sensors());
            let decision = controller.step(&inputs);
            records.push(record_from(&inputs, &decision, arm, pre_state));
            robot.apply_outputs(decision.output);
            robot.step();
            tick += 5;
        }
        records
    }

    #[test]
    fn recorded_outputs_replay_exactly() {
        let records = recorded_run(20);
        let report = replay_records(&records, ControlSettings::default_settings());
        assert_eq!(report.total, 20);
        assert_eq!(report.matched, 20);
        assert!(report.outputs_match());
        assert_eq!(report.first_difference, None);
    }

    #[test]
    fn changed_gain_reports_first_differing_decision() {
        let records = recorded_run(20);
        let mut settings = ControlSettings::default_settings();
        settings.gain += 1;
        let report = replay_records(&records, settings);
        assert_eq!(report.total, 20);
        assert_eq!(report.matched, 0);
        assert!(!report.outputs_match());
        let difference = report.first_difference.unwrap();
        assert_eq!(difference.index, 0);
        assert_eq!(difference.tick, 0);
        assert_eq!(difference.recorded.output, MotorOutput::new(600, 600));
        assert_ne!(difference.recorded.output, difference.replayed.output);
    }

    #[test]
    fn changed_timeout_reports_first_timeout_decision() {
        let records = recorded_run(20);
        let mut settings = ControlSettings::default_settings();
        settings.command_timeout_ticks = 5;
        let report = replay_records(&records, settings);
        let difference = report.first_difference.unwrap();
        assert_eq!(report.matched, 1);
        assert_eq!(difference.index, 1);
        assert_eq!(difference.tick, 5);
        assert_eq!(difference.recorded.safe_state, None);
        assert_eq!(
            difference.replayed.safe_state,
            Some(SafeStateReason::CommandTimeout)
        );
        assert_eq!(difference.replayed.output, MotorOutput::ZERO);
    }

    #[test]
    fn replay_checks_commands_outputs_and_safe_state() {
        let mut records = recorded_run(4);
        records[2].output_left = records[2].output_left.wrapping_add(1);
        let report = replay_records(&records, ControlSettings::default_settings());
        assert_eq!(report.matched, 2);
        let difference = report.first_difference.unwrap();
        assert_eq!(difference.index, 2);
        assert_eq!(
            difference.recorded.output.left,
            difference.replayed.output.left + 1
        );
    }

    #[test]
    fn replay_handles_fault_freeze_records() {
        let settings = ControlSettings::default_settings();
        let mut controller = RobotController::new(settings);
        assert!(controller.arm(0));
        let inputs = RobotInputs {
            tick: 0,
            left_encoder: crate::motor::EncoderSample {
                position_counts: 0,
                delta_counts: 0,
                velocity_counts_per_tick: 0,
            },
            right_encoder: crate::motor::EncoderSample {
                position_counts: 0,
                delta_counts: 0,
                velocity_counts_per_tick: 0,
            },
            distance: DistanceReading::valid(800),
            emergency_stop: false,
            fault: false,
        };
        let first_pre_state = controller.safety_snapshot();
        let decision = controller.step(&inputs);
        let first = record_from(&inputs, &decision, true, first_pre_state);
        let mut faulted = inputs;
        faulted.tick = 5;
        faulted.fault = true;
        let second_pre_state = controller.safety_snapshot();
        let decision = controller.step(&faulted);
        let second = record_from(&faulted, &decision, false, second_pre_state);
        assert_eq!(decision.safe_state, Some(SafeStateReason::Fault));
        let report = replay_records(&[first, second], settings);
        assert!(report.outputs_match());
        assert_eq!(report.matched, 2);

        let mut blackbox = BlackBox::<4>::new(settings);
        blackbox.push(first).unwrap();
        blackbox.push(second).unwrap();
        assert!(blackbox.freeze(BlackBoxFreezeReason::Fault));
        assert!(blackbox.verify().is_ok());
        assert!(blackbox.get(0).unwrap().flags & RECORD_FLAG_ARM_REQUEST != 0);
        assert!(blackbox.get(1).unwrap().flags & RECORD_FLAG_ARM_REQUEST == 0);
    }

    #[test]
    fn driving_steps_change_outputs_before_a_sensor_failure_replays_exactly() {
        let settings = ControlSettings::default_settings();
        let mut robot = SimulatedTwoWheelRobot::new(800);
        let mut controller = RobotController::new(settings);
        let mut records = std::vec::Vec::new();
        let mut driving_outputs = std::vec::Vec::new();
        let mut tick = 0u32;
        assert!(controller.arm(tick));
        // Four normal driving steps, matching the product demo's approach.
        for index in 0..4 {
            let pre_state = controller.safety_snapshot();
            let inputs = RobotInputs::from_sensors(tick, robot.sensors());
            let decision = controller.step(&inputs);
            assert!(!decision.output.is_zero());
            driving_outputs.push(decision.output);
            records.push(record_from(&inputs, &decision, index == 0, pre_state));
            robot.apply_outputs(decision.output);
            robot.step();
            tick += 5;
        }
        assert!(driving_outputs.windows(2).any(|pair| pair[0] != pair[1]));
        assert!(driving_outputs.iter().all(|output| !output.is_zero()));

        // Inject the distance-sensor failure while the robot is driving.
        robot.inject_sensor_fault();
        let pre_state = controller.safety_snapshot();
        let inputs = RobotInputs::from_sensors(tick, robot.sensors());
        let decision = controller.step(&inputs);
        assert_eq!(decision.safe_state, Some(SafeStateReason::Fault));
        assert!(decision.output.is_zero());
        records.push(record_from(&inputs, &decision, false, pre_state));

        let report = replay_records(&records, settings);
        assert_eq!(report.total, 5);
        assert_eq!(report.matched, 5);
        assert!(report.outputs_match());
        assert!(records[4].sensor_fault());
        assert!(records[4].output().is_zero());
    }

    #[test]
    fn wrapped_ring_replays_exactly_after_several_wraps() {
        let settings = ControlSettings::default_settings();
        let mut robot = SimulatedTwoWheelRobot::new(800);
        let mut controller = RobotController::new(settings);
        let mut blackbox = BlackBox::<4>::new(settings);
        let mut tick = 0u32;
        let mut outputs = std::vec::Vec::new();
        // 20 steps wrap a capacity-4 ring five times; the oldest surviving
        // record no longer carries the original arm request.
        for index in 0..20 {
            let arm = index == 0;
            if arm {
                assert!(controller.arm(tick));
            }
            let pre_state = controller.safety_snapshot();
            let inputs = RobotInputs::from_sensors(tick, robot.sensors());
            let decision = controller.step(&inputs);
            outputs.push(decision.output);
            let record = record_from(&inputs, &decision, arm, pre_state);
            blackbox.push(record).unwrap();
            robot.apply_outputs(decision.output);
            robot.step();
            tick += 5;
        }
        assert_eq!(blackbox.len(), 4);
        assert_eq!(blackbox.next_sequence(), 20);
        assert!(blackbox.verify().is_ok());
        let oldest = blackbox.get(0).unwrap();
        assert_eq!(oldest.sequence, 16);
        assert!(!oldest.arm_requested());
        assert!(oldest.pre_armed());
        assert_eq!(oldest.pre_safe_state(), None);
        assert_eq!(oldest.pre_last_command_tick(), Some(75));
        assert!(outputs.iter().any(|output| !output.is_zero()));
        assert!(outputs.windows(2).any(|pair| pair[0] != pair[1]));

        let mut records = std::vec::Vec::new();
        for index in 0..blackbox.len() {
            records.push(*blackbox.get(index).unwrap());
        }
        let report = replay_records(&records, settings);
        assert_eq!(report.total, 4);
        assert_eq!(report.matched, 4);
        assert!(report.outputs_match());
    }

    #[test]
    fn wrapped_ring_seeds_a_latched_safe_state_and_last_command_tick() {
        let settings = ControlSettings::default_settings();
        let mut controller = RobotController::new(settings);
        assert!(controller.arm(0));
        let mut blackbox = BlackBox::<4>::new(settings);
        let base = RobotInputs {
            tick: 0,
            left_encoder: crate::motor::EncoderSample {
                position_counts: 0,
                delta_counts: 0,
                velocity_counts_per_tick: 0,
            },
            right_encoder: crate::motor::EncoderSample {
                position_counts: 0,
                delta_counts: 0,
                velocity_counts_per_tick: 0,
            },
            distance: DistanceReading::valid(800),
            emergency_stop: false,
            fault: false,
        };
        // Record enough steps to wrap past the original armed step and latch
        // CommandTimeout, so the oldest record carries both the latched reason
        // and the old last-command tick.
        for index in 0..8u32 {
            let mut inputs = base;
            inputs.tick = index * 30;
            let pre_state = controller.safety_snapshot();
            let decision = controller.step(&inputs);
            let record = record_from(&inputs, &decision, index == 0, pre_state);
            blackbox.push(record).unwrap();
        }
        assert_eq!(blackbox.len(), 4);
        let oldest = blackbox.get(0).unwrap();
        assert_eq!(oldest.sequence, 4);
        assert_eq!(
            oldest.pre_safe_state(),
            Some(SafeStateReason::CommandTimeout)
        );
        assert_eq!(oldest.pre_last_command_tick(), Some(0));
        assert_eq!(oldest.safe_state(), Some(SafeStateReason::CommandTimeout));

        let mut records = std::vec::Vec::new();
        for index in 0..blackbox.len() {
            records.push(*blackbox.get(index).unwrap());
        }
        let report = replay_records(&records, settings);
        assert!(report.outputs_match());
        assert_eq!(report.matched, 4);
    }
}
