//! Hardware-independent motor safe-state supervision.
//!
//! A [`SafeState`] is latched at boot and whenever an emergency stop, fault,
//! panic, watchdog expiry, reset, or command timeout occurs. While a safe
//! state is active, [`SafeState::gate`] forces every motor command to zero.
//! Clearing a transient latch never restarts the motors by itself: the caller
//! must explicitly arm the output again.
//!
//! This module contains no hardware access, no `unsafe` code, and no heap
//! allocation. Firmware installs a safe-state hook with the Cortex-M fault
//! layer so fatal paths latch the state before reporting or exiting.

use crate::time::{deadline_after, has_reached, Tick, MAX_SLEEP_TICKS};

/// Reason the system is held in the motor safe state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SafeStateReason {
    /// Power-on/reset default: motors are off until explicitly armed.
    Boot = 0,
    /// Emergency-stop input or explicit emergency-stop request.
    EmergencyStop = 1,
    /// A fault (including a sensor fault or fatal CPU exception) occurred.
    Fault = 2,
    /// The system panic path ran.
    Panic = 3,
    /// A critical-task watchdog deadline expired.
    WatchdogExpiry = 4,
    /// A system reset was requested or completed.
    Reset = 5,
    /// No fresh control command arrived before the command timeout.
    CommandTimeout = 6,
}

impl SafeStateReason {
    /// Returns the numeric encoding used for persistent reason markers.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a numeric reason. Unknown values map to [`Self::Fault`] so a
    /// corrupted persistent marker can never be mistaken for an armed state.
    pub const fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Boot,
            1 => Self::EmergencyStop,
            2 => Self::Fault,
            3 => Self::Panic,
            4 => Self::WatchdogExpiry,
            5 => Self::Reset,
            6 => Self::CommandTimeout,
            _ => Self::Fault,
        }
    }

    /// Returns a short stable name for diagnostics and black-box dumps.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Boot => "Boot",
            Self::EmergencyStop => "EmergencyStop",
            Self::Fault => "Fault",
            Self::Panic => "Panic",
            Self::WatchdogExpiry => "WatchdogExpiry",
            Self::Reset => "Reset",
            Self::CommandTimeout => "CommandTimeout",
        }
    }
}

/// Snapshot of the controller safety state immediately before a control step.
///
/// The snapshot records everything needed to seed deterministic replay from
/// the oldest record still held in a wrapped ring: whether the supervisor was
/// armed, the latched safe-state reason, and the tick of the last accepted
/// command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SafeStateSnapshot {
    /// Active safe-state reason, or `None` when armed and safe.
    pub reason: Option<SafeStateReason>,
    /// Whether the supervisor has been armed since boot/clear.
    pub armed: bool,
    /// Tick of the last accepted command, if any.
    pub last_command_tick: Option<Tick>,
}

impl SafeStateSnapshot {
    /// Returns whether the snapshot obeys the supervisor's state invariant.
    ///
    /// A supervisor is armed exactly when no safe-state reason is latched.
    pub const fn is_consistent(&self) -> bool {
        self.reason.is_none() == self.armed
    }
}

/// Latched motor safe-state supervisor.
///
/// The supervisor starts in the safe state with reason [`SafeStateReason::Boot`].
/// Calling [`arm`](Self::arm) leaves the boot state, after which the caller must
/// refresh the command watchdog with [`record_command`](Self::record_command).
/// If no command is recorded before the timeout, [`check_timeout`](Self::check_timeout)
/// latches [`SafeStateReason::CommandTimeout`]. Any fatal condition can latch
/// its reason with [`trip`](Self::trip); latches never clear automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SafeState {
    reason: Option<SafeStateReason>,
    timeout_ticks: u32,
    last_command_tick: Option<Tick>,
    armed: bool,
}

impl SafeState {
    /// Creates a boot-safe supervisor with the given command timeout.
    ///
    /// A timeout of zero causes the first timeout check after arming to latch
    /// [`SafeStateReason::CommandTimeout`]. Longer values are clamped to
    /// [`MAX_SLEEP_TICKS`] so deadline arithmetic stays wraparound-safe.
    pub const fn new(timeout_ticks: u32) -> Self {
        let timeout_ticks = if timeout_ticks > MAX_SLEEP_TICKS {
            MAX_SLEEP_TICKS
        } else {
            timeout_ticks
        };
        Self {
            reason: Some(SafeStateReason::Boot),
            timeout_ticks,
            last_command_tick: None,
            armed: false,
        }
    }

    /// Returns the active safe-state reason, or `None` when armed and safe.
    pub const fn reason(&self) -> Option<SafeStateReason> {
        self.reason
    }

    /// Returns whether the supervisor is holding the motors off.
    pub const fn is_safe(&self) -> bool {
        self.reason.is_some()
    }

    /// Returns whether the supervisor has been armed since boot/clear.
    pub const fn is_armed(&self) -> bool {
        self.armed
    }

    /// Returns the configured command timeout in ticks.
    pub const fn timeout_ticks(&self) -> u32 {
        self.timeout_ticks
    }

    /// Returns the tick of the last accepted command, if any.
    pub const fn last_command_tick(&self) -> Option<Tick> {
        self.last_command_tick
    }

    /// Captures the complete safety state for black-box recording or replay.
    pub const fn snapshot(&self) -> SafeStateSnapshot {
        SafeStateSnapshot {
            reason: self.reason,
            armed: self.armed,
            last_command_tick: self.last_command_tick,
        }
    }

    /// Restores a previously captured safety state.
    ///
    /// Returns `false` without modifying the supervisor when `snapshot` is
    /// inconsistent (for example armed while a safe-state reason is latched).
    pub fn restore(&mut self, snapshot: SafeStateSnapshot) -> bool {
        if !snapshot.is_consistent() {
            return false;
        }
        self.reason = snapshot.reason;
        self.armed = snapshot.armed;
        self.last_command_tick = snapshot.last_command_tick;
        true
    }

    /// Arms the motors, leaving the boot/cleared state.
    ///
    /// Only a boot/cleared latch can be armed; an emergency stop, fault,
    /// panic, watchdog expiry, reset, or command timeout latch must be cleared
    /// explicitly with [`clear_operator_latch`](Self::clear_operator_latch)
    /// first, and the output remains off until a new command is recorded.
    /// Returns `true` when arming succeeded.
    pub fn arm(&mut self, now: Tick) -> bool {
        if self.reason != Some(SafeStateReason::Boot) {
            return false;
        }
        self.reason = None;
        self.armed = true;
        self.last_command_tick = Some(now);
        true
    }

    /// Records a fresh control command and refreshes the command timeout.
    ///
    /// Returns `false` without changing state when a safe-state latch is
    /// active. The caller should still gate its output through
    /// [`gate`](Self::gate) on every control step.
    pub fn record_command(&mut self, now: Tick) -> bool {
        if self.is_safe() {
            return false;
        }
        self.last_command_tick = Some(now);
        true
    }

    /// Checks the command timeout against `now`, latching
    /// [`SafeStateReason::CommandTimeout`] if the deadline has been reached.
    ///
    /// Returns whether the supervisor is safe after the check.
    pub fn check_timeout(&mut self, now: Tick) -> bool {
        if self.is_safe() {
            return true;
        }
        let Some(last) = self.last_command_tick else {
            self.trip(SafeStateReason::CommandTimeout);
            return true;
        };
        let deadline = deadline_after(last, self.timeout_ticks);
        if has_reached(now, deadline) {
            self.trip(SafeStateReason::CommandTimeout);
            true
        } else {
            false
        }
    }

    /// Latches an emergency stop.
    pub fn emergency_stop(&mut self) {
        self.trip(SafeStateReason::EmergencyStop);
    }

    /// Latches `reason`, holding the motors off until an explicit clear/arm.
    pub fn trip(&mut self, reason: SafeStateReason) {
        self.reason = Some(reason);
        self.armed = false;
    }

    /// Clears an operator-recoverable latch (emergency stop or command
    /// timeout) back to the boot-safe state.
    ///
    /// Fatal latches (fault, panic, watchdog expiry, reset) are never cleared
    /// here. After clearing, the motors remain off until [`arm`](Self::arm) and
    /// a fresh [`record_command`](Self::record_command). Returns `true` when the
    /// latch was cleared.
    pub fn clear_operator_latch(&mut self) -> bool {
        match self.reason {
            Some(SafeStateReason::EmergencyStop) | Some(SafeStateReason::CommandTimeout) => {
                self.reason = Some(SafeStateReason::Boot);
                self.armed = false;
                self.last_command_tick = None;
                true
            }
            _ => false,
        }
    }

    /// Forces `command` to zero while the safe state is active.
    pub const fn gate(&self, command: i16) -> i16 {
        if self.reason.is_some() {
            0
        } else {
            command
        }
    }

    /// Checks the command timeout and gates `command` in one step.
    pub fn apply(&mut self, command: i16, now: Tick) -> i16 {
        if self.check_timeout(now) {
            0
        } else {
            self.gate(command)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_is_safe_and_gates_output_until_armed() {
        let mut safety = SafeState::new(10);
        assert_eq!(safety.reason(), Some(SafeStateReason::Boot));
        assert!(safety.is_safe());
        assert!(!safety.is_armed());
        assert_eq!(safety.gate(700), 0);
        assert_eq!(safety.apply(700, 0), 0);
        assert!(!safety.record_command(0));
        assert!(safety.arm(5));
        assert!(!safety.is_safe());
        assert_eq!(safety.reason(), None);
        assert!(safety.is_armed());
        assert_eq!(safety.last_command_tick(), Some(5));
        assert_eq!(safety.gate(700), 700);
        assert_eq!(safety.apply(700, 14), 700);
        assert!(safety.record_command(14));
        assert_eq!(safety.apply(700, 23), 700);
    }

    #[test]
    fn command_timeout_latches_and_requires_clear_and_arm() {
        let mut safety = SafeState::new(10);
        assert!(safety.arm(100));
        assert_eq!(safety.apply(500, 109), 500);
        assert!(!safety.check_timeout(109));
        assert_eq!(safety.apply(500, 110), 0);
        assert_eq!(safety.reason(), Some(SafeStateReason::CommandTimeout));
        assert!(!safety.record_command(110));
        assert!(!safety.arm(110));
        assert!(safety.clear_operator_latch());
        assert_eq!(safety.reason(), Some(SafeStateReason::Boot));
        assert_eq!(safety.gate(500), 0);
        assert!(safety.arm(120));
        assert_eq!(safety.apply(500, 120), 500);

        let mut zero_timeout = SafeState::new(0);
        assert!(zero_timeout.arm(1));
        assert_eq!(zero_timeout.apply(123, 1), 0);
        assert_eq!(zero_timeout.reason(), Some(SafeStateReason::CommandTimeout));
    }

    #[test]
    fn command_timeout_handles_tick_wraparound() {
        let mut safety = SafeState::new(20);
        let start = 0xFFFF_FFF0;
        assert!(safety.arm(start));
        assert_eq!(safety.apply(321, 0x0000_0003), 321);
        assert_eq!(safety.apply(321, 0x0000_0004), 0);
        assert_eq!(safety.reason(), Some(SafeStateReason::CommandTimeout));
        assert_eq!(SafeState::new(u32::MAX).timeout_ticks(), MAX_SLEEP_TICKS);
    }

    #[test]
    fn emergency_stop_latches_zero_output() {
        let mut safety = SafeState::new(100);
        assert!(safety.arm(0));
        assert_eq!(safety.apply(900, 1), 900);
        safety.emergency_stop();
        assert_eq!(safety.reason(), Some(SafeStateReason::EmergencyStop));
        assert_eq!(safety.gate(900), 0);
        assert_eq!(safety.apply(900, 2), 0);
        assert!(!safety.arm(3));
        assert!(safety.clear_operator_latch());
        assert_eq!(safety.gate(900), 0);
        assert!(safety.arm(4));
        assert_eq!(safety.gate(900), 900);
    }

    #[test]
    fn fatal_reasons_latch_until_an_explicit_new_boot_state() {
        for reason in [
            SafeStateReason::Fault,
            SafeStateReason::Panic,
            SafeStateReason::WatchdogExpiry,
            SafeStateReason::Reset,
        ] {
            let mut safety = SafeState::new(50);
            assert!(safety.arm(0));
            assert_eq!(safety.gate(1000), 1000);
            safety.trip(reason);
            assert_eq!(safety.reason(), Some(reason));
            assert!(safety.is_safe());
            assert_eq!(safety.gate(1000), 0);
            assert_eq!(safety.apply(1000, 1), 0);
            assert!(!safety.arm(2));
            assert!(!safety.clear_operator_latch());
            assert_eq!(safety.reason(), Some(reason));
            assert_eq!(safety.gate(1000), 0);
        }
    }

    #[test]
    fn snapshot_restores_armed_latched_and_last_command_state() {
        let mut safety = SafeState::new(25);
        let boot = safety.snapshot();
        assert_eq!(
            boot,
            SafeStateSnapshot {
                reason: Some(SafeStateReason::Boot),
                armed: false,
                last_command_tick: None,
            }
        );
        assert!(boot.is_consistent());
        assert!(safety.arm(10));
        assert!(safety.record_command(20));
        let armed = safety.snapshot();
        assert_eq!(
            armed,
            SafeStateSnapshot {
                reason: None,
                armed: true,
                last_command_tick: Some(20),
            }
        );
        safety.trip(SafeStateReason::Fault);
        let latched = safety.snapshot();
        assert_eq!(
            latched,
            SafeStateSnapshot {
                reason: Some(SafeStateReason::Fault),
                armed: false,
                last_command_tick: Some(20),
            }
        );
        assert!(latched.is_consistent());

        let mut restored = SafeState::new(25);
        assert!(restored.restore(armed));
        assert_eq!(restored.snapshot(), armed);
        assert_eq!(restored.gate(500), 500);
        assert!(restored.restore(latched));
        assert_eq!(restored.snapshot(), latched);
        assert_eq!(restored.gate(500), 0);

        let inconsistent = SafeStateSnapshot {
            reason: Some(SafeStateReason::Fault),
            armed: true,
            last_command_tick: Some(20),
        };
        assert!(!inconsistent.is_consistent());
        assert!(!restored.restore(inconsistent));
        assert_eq!(restored.snapshot(), latched);
    }

    #[test]
    fn reason_round_trips_and_unknown_values_are_faults() {
        for reason in [
            SafeStateReason::Boot,
            SafeStateReason::EmergencyStop,
            SafeStateReason::Fault,
            SafeStateReason::Panic,
            SafeStateReason::WatchdogExpiry,
            SafeStateReason::Reset,
            SafeStateReason::CommandTimeout,
        ] {
            assert_eq!(SafeStateReason::from_u8(reason.as_u8()), reason);
            assert!(!reason.name().is_empty());
        }
        assert_eq!(SafeStateReason::from_u8(0xFF), SafeStateReason::Fault);
    }
}
