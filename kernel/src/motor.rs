//! Hardware-independent motor-control demo helpers.
//!
//! This module provides a small simulated motor/encoder plant, a saturating
//! proportional controller with a latched emergency stop, and a fixed-rate
//! loop scheduler based on kernel ticks. It contains no hardware access, no
//! `unsafe` code, and no heap allocation. Firmware combines these pieces with
//! a real task loop and an urgent interrupt that only latches a stop request.

use crate::time::{deadline_after, has_reached, Tick, MAX_SLEEP_TICKS};

/// Maximum absolute command value accepted by the simulated motor and
/// controller (milli-duty units, `-1000..=1000`).
pub const MOTOR_MAX_COMMAND: i16 = 1000;

/// Default proportional gain used by [`MotorController::new`].
pub const MOTOR_DEFAULT_GAIN: i32 = 2;

/// Default fixed control period in kernel ticks.
pub const MOTOR_DEFAULT_PERIOD_TICKS: u32 = 5;

/// Divisor converting a controller command into target encoder counts per
/// tick for the simulated plant (`1000` command -> `100` counts/tick).
const PLANT_COUNTS_PER_COMMAND: i32 = 10;

/// Errors returned by motor-control helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotorError {
    /// A fixed-rate loop period of zero or above [`MAX_SLEEP_TICKS`] was given.
    InvalidPeriod,
}

/// One encoder reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderSample {
    /// Absolute encoder position in counts.
    pub position_counts: i32,
    /// Position change since the previous plant step, in counts.
    pub delta_counts: i32,
    /// Estimated shaft velocity in counts per control tick.
    pub velocity_counts_per_tick: i32,
}

/// Simulated motor plant with an attached encoder.
///
/// The plant is a deterministic integer first-order model: a command sets a
/// target velocity of `command / 10` counts per tick, the actual velocity
/// moves halfway toward that target each step, and the encoder position
/// advances by the resulting velocity. Positive and negative commands are
/// supported. No floating point is required.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimulatedEncoder {
    position_counts: i32,
    velocity_counts_per_tick: i32,
    last_delta_counts: i32,
}

impl SimulatedEncoder {
    /// Creates a stationary simulated motor/encoder at `initial_position_counts`.
    pub const fn new(initial_position_counts: i32) -> Self {
        Self {
            position_counts: initial_position_counts,
            velocity_counts_per_tick: 0,
            last_delta_counts: 0,
        }
    }

    /// Returns the current encoder position in counts.
    pub const fn position_counts(&self) -> i32 {
        self.position_counts
    }

    /// Returns the current estimated velocity in counts per control tick.
    pub const fn velocity_counts_per_tick(&self) -> i32 {
        self.velocity_counts_per_tick
    }

    /// Returns the current encoder sample without advancing the plant.
    pub const fn sample(&self) -> EncoderSample {
        EncoderSample {
            position_counts: self.position_counts,
            delta_counts: self.last_delta_counts,
            velocity_counts_per_tick: self.velocity_counts_per_tick,
        }
    }

    /// Advances the simulated plant by one control tick under `command` and
    /// returns the new encoder sample.
    ///
    /// Commands are clamped to `-MOTOR_MAX_COMMAND..=MOTOR_MAX_COMMAND`.
    pub fn step(&mut self, command: i16) -> EncoderSample {
        let clamped = command.clamp(-MOTOR_MAX_COMMAND, MOTOR_MAX_COMMAND);
        let target_velocity = i32::from(clamped) / PLANT_COUNTS_PER_COMMAND;
        self.velocity_counts_per_tick = (self.velocity_counts_per_tick + target_velocity) / 2;
        let before = self.position_counts;
        self.position_counts = self
            .position_counts
            .saturating_add(self.velocity_counts_per_tick);
        self.last_delta_counts = self.position_counts.wrapping_sub(before);
        self.sample()
    }
}

/// Saturating proportional motor controller with a latched emergency stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MotorController {
    target_counts: i32,
    gain: i32,
    max_command: i16,
    output: i16,
    latched: bool,
    updates: u32,
}

impl MotorController {
    /// Creates a controller with the default gain and command limit.
    pub const fn new(target_counts: i32, gain: i32) -> Self {
        Self::with_limits(target_counts, gain, MOTOR_MAX_COMMAND)
    }

    /// Creates a controller with an explicit absolute command limit.
    pub const fn with_limits(target_counts: i32, gain: i32, max_command: i16) -> Self {
        Self {
            target_counts,
            gain,
            max_command,
            output: 0,
            latched: false,
            updates: 0,
        }
    }

    /// Updates the controller from an encoder sample and returns the command.
    ///
    /// The proportional command is `gain * (target - position)`, clamped to
    /// `+/- max_command`. While the emergency stop is latched the output is
    /// always zero and no active update is counted.
    pub fn update(&mut self, sample: EncoderSample) -> i16 {
        if self.latched {
            self.output = 0;
            return 0;
        }
        let error = self.target_counts.saturating_sub(sample.position_counts);
        let gain = i64::from(self.gain.max(1));
        let limit = i64::from(self.max_command.max(1));
        let raw = i64::from(error) * gain;
        let command = raw.clamp(-limit, limit) as i16;
        self.output = command;
        self.updates = self.updates.saturating_add(1);
        command
    }

    /// Latches the emergency stop and forces the commanded output to zero.
    ///
    /// The latch remains set across later [`update`](Self::update) calls until
    /// [`clear_emergency_stop`](Self::clear_emergency_stop) is called
    /// explicitly.
    pub fn emergency_stop(&mut self) {
        self.latched = true;
        self.output = 0;
    }

    /// Clears the emergency-stop latch. This is an explicit operator reset; the
    /// latch never clears itself.
    pub fn clear_emergency_stop(&mut self) {
        self.latched = false;
        self.output = 0;
    }

    /// Returns whether the emergency stop is latched.
    pub const fn is_emergency_stopped(&self) -> bool {
        self.latched
    }

    /// Returns the most recent command (zero while latched).
    pub const fn output(&self) -> i16 {
        self.output
    }

    /// Returns the number of active controller updates since creation.
    pub const fn updates(&self) -> u32 {
        self.updates
    }

    /// Returns the target position in counts.
    pub const fn target_counts(&self) -> i32 {
        self.target_counts
    }

    /// Changes the target position in counts.
    pub fn set_target_counts(&mut self, target_counts: i32) {
        self.target_counts = target_counts;
    }
}

/// Fixed-rate loop scheduler for a control task.
///
/// The caller invokes [`wait_ticks`](Self::wait_ticks) after each control
/// iteration and sleeps for the returned number of ticks (yielding when it is
/// zero). The loop keeps deadlines aligned to multiples of `period_ticks` and
/// resynchronizes to `now + period_ticks` after a missed deadline. Deadlines
/// use wraparound-safe tick arithmetic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedRateLoop {
    period_ticks: u32,
    next_deadline: Option<Tick>,
    iterations: u32,
    missed_deadlines: u32,
}

impl FixedRateLoop {
    /// Creates a fixed-rate loop with a positive period no larger than
    /// [`MAX_SLEEP_TICKS`].
    pub const fn new(period_ticks: u32) -> Result<Self, MotorError> {
        if period_ticks == 0 || period_ticks > MAX_SLEEP_TICKS {
            return Err(MotorError::InvalidPeriod);
        }
        Ok(Self {
            period_ticks,
            next_deadline: None,
            iterations: 0,
            missed_deadlines: 0,
        })
    }

    /// Anchors the first deadline one period after `now` and resets counters.
    pub fn start(&mut self, now: Tick) {
        self.next_deadline = Some(deadline_after(now, self.period_ticks));
        self.iterations = 0;
        self.missed_deadlines = 0;
    }

    /// Returns how many ticks to wait before the next control iteration.
    ///
    /// If the loop has not been started, it behaves as if [`start`](Self::start)
    /// was called at `now`. If `now` has already reached the pending deadline,
    /// the missed deadline is counted and the loop resynchronizes to
    /// `now + period_ticks`. The returned wait is always at most the period.
    pub fn wait_ticks(&mut self, now: Tick) -> u32 {
        let deadline = match self.next_deadline {
            Some(deadline) => deadline,
            None => deadline_after(now, self.period_ticks),
        };
        self.iterations = self.iterations.saturating_add(1);
        if has_reached(now, deadline) {
            self.missed_deadlines = self.missed_deadlines.saturating_add(1);
            let target = deadline_after(now, self.period_ticks);
            self.next_deadline = Some(deadline_after(target, self.period_ticks));
            self.period_ticks
        } else {
            let wait = deadline.wrapping_sub(now);
            self.next_deadline = Some(deadline_after(deadline, self.period_ticks));
            wait
        }
    }

    /// Returns the configured control period in ticks.
    pub const fn period_ticks(&self) -> u32 {
        self.period_ticks
    }

    /// Returns how many waits have been scheduled since [`start`](Self::start).
    pub const fn iterations(&self) -> u32 {
        self.iterations
    }

    /// Returns how many deadlines were missed and resynchronized.
    pub const fn missed_deadlines(&self) -> u32 {
        self.missed_deadlines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulated_encoder_advances_toward_command_and_reports_delta() {
        let mut plant = SimulatedEncoder::new(0);
        assert_eq!(
            plant.sample(),
            EncoderSample {
                position_counts: 0,
                delta_counts: 0,
                velocity_counts_per_tick: 0,
            }
        );
        let first = plant.step(1000);
        assert_eq!(first.velocity_counts_per_tick, 50);
        assert_eq!(first.position_counts, 50);
        assert_eq!(first.delta_counts, 50);
        let second = plant.step(1000);
        assert_eq!(second.velocity_counts_per_tick, 75);
        assert_eq!(second.position_counts, 125);
        assert_eq!(second.delta_counts, 75);

        let coast = plant.step(0);
        assert_eq!(coast.velocity_counts_per_tick, 37);
        assert_eq!(coast.position_counts, 162);
        assert_eq!(coast.delta_counts, 37);

        let reverse = plant.step(-1000);
        assert_eq!(reverse.velocity_counts_per_tick, -31);
        assert_eq!(reverse.position_counts, 131);
        assert_eq!(reverse.delta_counts, -31);

        // Commands beyond the documented range clamp to the same plant input.
        let mut clamped = SimulatedEncoder::new(0);
        let clamped_sample = clamped.step(i16::MAX);
        let mut at_limit = SimulatedEncoder::new(0);
        let limit_sample = at_limit.step(MOTOR_MAX_COMMAND);
        assert_eq!(clamped_sample, limit_sample);
        assert_eq!(clamped_sample.position_counts, 50);
        assert_eq!(clamped_sample.delta_counts, 50);
        assert_eq!(clamped_sample.velocity_counts_per_tick, 50);
    }

    #[test]
    fn controller_computes_saturating_proportional_command() {
        let sample = |position_counts| EncoderSample {
            position_counts,
            delta_counts: 0,
            velocity_counts_per_tick: 0,
        };
        let mut controller = MotorController::new(300, 2);
        assert_eq!(controller.update(sample(0)), 600);
        assert_eq!(controller.output(), 600);
        assert_eq!(controller.update(sample(299)), 2);
        assert_eq!(controller.update(sample(400)), -200);
        assert_eq!(controller.updates(), 3);

        let mut limited = MotorController::with_limits(300, 2, 50);
        assert_eq!(limited.update(sample(0)), 50);
        assert_eq!(limited.update(sample(400)), -50);
        assert_eq!(limited.target_counts(), 300);
        limited.set_target_counts(500);
        assert_eq!(limited.target_counts(), 500);
    }

    #[test]
    fn controller_handles_extreme_errors_without_overflow() {
        let high = EncoderSample {
            position_counts: i32::MIN,
            delta_counts: 0,
            velocity_counts_per_tick: 0,
        };
        let low = EncoderSample {
            position_counts: i32::MAX,
            delta_counts: 0,
            velocity_counts_per_tick: 0,
        };
        let mut controller = MotorController::with_limits(i32::MAX, i32::MAX, MOTOR_MAX_COMMAND);
        assert_eq!(controller.update(high), MOTOR_MAX_COMMAND);
        let mut controller = MotorController::with_limits(i32::MIN, i32::MAX, MOTOR_MAX_COMMAND);
        assert_eq!(controller.update(low), -MOTOR_MAX_COMMAND);
    }

    #[test]
    fn emergency_stop_latches_zero_output_until_cleared() {
        let sample = EncoderSample {
            position_counts: 0,
            delta_counts: 0,
            velocity_counts_per_tick: 0,
        };
        let mut controller = MotorController::new(300, 2);
        assert_eq!(controller.update(sample), 600);
        assert!(!controller.is_emergency_stopped());
        controller.emergency_stop();
        assert!(controller.is_emergency_stopped());
        assert_eq!(controller.output(), 0);
        assert_eq!(controller.update(sample), 0);
        assert_eq!(controller.output(), 0);
        assert_eq!(controller.updates(), 1);
        // Repeating the latch is idempotent.
        controller.emergency_stop();
        assert_eq!(controller.update(sample), 0);
        controller.clear_emergency_stop();
        assert!(!controller.is_emergency_stopped());
        assert_eq!(controller.output(), 0);
        assert_eq!(controller.update(sample), 600);
        assert_eq!(controller.updates(), 2);
    }

    #[test]
    fn fixed_rate_loop_schedules_periodic_waits_and_handles_lateness() {
        assert_eq!(FixedRateLoop::new(0), Err(MotorError::InvalidPeriod));
        assert_eq!(
            FixedRateLoop::new(MAX_SLEEP_TICKS + 1),
            Err(MotorError::InvalidPeriod)
        );
        let mut loop_ = FixedRateLoop::new(5).unwrap();
        assert_eq!(loop_.period_ticks(), 5);
        loop_.start(100);
        assert_eq!(loop_.wait_ticks(100), 5);
        assert_eq!(loop_.wait_ticks(105), 5);
        assert_eq!(loop_.wait_ticks(110), 5);
        assert_eq!(loop_.iterations(), 3);
        assert_eq!(loop_.missed_deadlines(), 0);

        // A late wake within the period shortens the next wait.
        loop_.start(0);
        assert_eq!(loop_.wait_ticks(0), 5);
        assert_eq!(loop_.wait_ticks(7), 3);
        assert_eq!(loop_.wait_ticks(10), 5);
        assert_eq!(loop_.missed_deadlines(), 0);

        // Reaching or passing a deadline resynchronizes and counts the miss.
        loop_.start(0);
        assert_eq!(loop_.wait_ticks(0), 5);
        assert_eq!(loop_.wait_ticks(12), 5);
        assert_eq!(loop_.missed_deadlines(), 1);
        assert_eq!(loop_.wait_ticks(17), 5);
        assert_eq!(loop_.missed_deadlines(), 1);
        loop_.start(0);
        assert_eq!(loop_.wait_ticks(0), 5);
        assert_eq!(loop_.wait_ticks(10), 5);
        assert_eq!(loop_.missed_deadlines(), 1);
    }

    #[test]
    fn demo_scenario_makes_progress_then_latches_and_coasts_to_stop() {
        let mut plant = SimulatedEncoder::new(0);
        let mut controller = MotorController::new(300, 2);
        let mut loop_ = FixedRateLoop::new(5).unwrap();
        loop_.start(0);
        let mut now = 0u32;
        let mut pre_estop_position = 0;
        let mut pre_estop_error = 0;
        let mut pre_estop_command = 0;
        let mut post_estop_steps = 0u32;
        let mut all_post_estop_commands_zero = true;
        for iteration in 0..14u32 {
            if iteration == 7 {
                controller.emergency_stop();
            }
            let sample = plant.sample();
            let command = controller.update(sample);
            if controller.is_emergency_stopped() {
                post_estop_steps += 1;
                if command != 0 {
                    all_post_estop_commands_zero = false;
                }
            }
            if iteration == 6 {
                pre_estop_position = sample.position_counts;
                pre_estop_error = 300 - sample.position_counts;
                pre_estop_command = command;
            }
            let _ = plant.step(command);
            let wait = loop_.wait_ticks(now);
            assert_eq!(wait, 5);
            now += wait;
        }
        let final_sample = plant.sample();
        assert!(pre_estop_position > 0);
        assert!(pre_estop_position < 300);
        assert!(pre_estop_error < 300);
        assert!(pre_estop_command > 0);
        assert_eq!(post_estop_steps, 7);
        assert!(all_post_estop_commands_zero);
        assert_eq!(controller.output(), 0);
        assert_eq!(final_sample.velocity_counts_per_tick, 0);
        assert_eq!(loop_.iterations(), 14);
        assert_eq!(loop_.missed_deadlines(), 0);
    }

    #[test]
    fn fixed_rate_loop_handles_unstarted_and_wrapped_deadlines() {
        let mut loop_ = FixedRateLoop::new(5).unwrap();
        assert_eq!(loop_.wait_ticks(100), 5);
        assert_eq!(loop_.wait_ticks(105), 5);
        assert_eq!(loop_.iterations(), 2);
        assert_eq!(loop_.missed_deadlines(), 0);

        loop_.start(0xFFFF_FFFC);
        assert_eq!(loop_.wait_ticks(0xFFFF_FFFC), 5);
        assert_eq!(loop_.wait_ticks(0x0000_0001), 5);
        assert_eq!(loop_.wait_ticks(0x0000_0006), 5);
        assert_eq!(loop_.missed_deadlines(), 0);
    }
}
