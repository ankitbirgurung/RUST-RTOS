//! Monotonic time, tick units, and wraparound-safe deadline arithmetic.
//!
//! One kernel tick is one millisecond: [`TICKS_PER_MS`] is 1 and
//! [`TICK_HZ`] is 1000. Each platform derives its timer reload value from
//! [`TICK_HZ`] and its own clock frequency.
//!
//! Deadlines are compared with signed 32-bit differences, which is only valid
//! while the interval between "now" and a deadline is shorter than `2^31`
//! ticks. Sleep requests are therefore clamped to [`MAX_SLEEP_TICKS`]
//! (`2^31 - 1` ticks, about 24.85 days at 1 ms/tick).

/// A 32-bit monotonic tick value. One tick is one millisecond.
pub type Tick = u32;

/// Number of kernel ticks in one millisecond.
pub const TICKS_PER_MS: u32 = 1;

/// Kernel tick frequency in hertz.
pub const TICK_HZ: u32 = TICKS_PER_MS * 1_000;

/// Maximum sleep duration in ticks (`2^31 - 1`).
///
/// Longer requests are clamped so every armed deadline stays strictly inside
/// the half-range window in which [`has_reached`] and the earliest-deadline
/// search are correct.
pub const MAX_SLEEP_TICKS: u32 = i32::MAX as u32;

/// Converts milliseconds to kernel ticks, clamping to [`MAX_SLEEP_TICKS`].
pub const fn ms_to_ticks(ms: u32) -> Tick {
    let ticks = ms.saturating_mul(TICKS_PER_MS);
    if ticks > MAX_SLEEP_TICKS {
        MAX_SLEEP_TICKS
    } else {
        ticks
    }
}

/// Clamps a requested sleep duration to the supported range.
pub const fn clamp_sleep_ticks(ticks: Tick) -> Tick {
    if ticks > MAX_SLEEP_TICKS {
        MAX_SLEEP_TICKS
    } else {
        ticks
    }
}

/// Converts kernel ticks to whole milliseconds.
pub const fn ticks_to_ms(ticks: Tick) -> u32 {
    ticks / TICKS_PER_MS
}

/// Returns the deadline `ticks` ticks after `now`, wrapping modulo 2^32.
///
/// `ticks` is clamped to [`MAX_SLEEP_TICKS`] before the addition.
pub const fn deadline_after(now: Tick, ticks: u32) -> Tick {
    now.wrapping_add(clamp_sleep_ticks(ticks))
}

/// Returns whether `now` has reached `deadline`, safely across wraparound.
///
/// The comparison uses a signed difference, so it is correct as long as the
/// interval between `now` and `deadline` is at most `2^31 - 1` ticks. Deadlines
/// produced by [`deadline_after`] always satisfy that bound.
pub const fn has_reached(now: Tick, deadline: Tick) -> bool {
    (now.wrapping_sub(deadline) as i32) >= 0
}

/// Hardware-independent monotonic time source.
///
/// The kernel reads time through this interface. Platforms back it with their
/// timer interrupt tick counter; host tests use a simulated clock.
/// Implementations must be safe to read from thread context while the timer
/// interrupt updates the underlying counter.
pub trait Clock {
    /// Returns the current tick count.
    fn now(&self) -> Tick;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_units_are_milliseconds() {
        assert_eq!(TICKS_PER_MS, 1);
        assert_eq!(TICK_HZ, 1_000);
        assert_eq!(ms_to_ticks(250), 250);
        assert_eq!(ticks_to_ms(1_500), 1_500);
    }

    #[test]
    fn conversion_clamps_to_max_sleep() {
        assert_eq!(MAX_SLEEP_TICKS, 0x7FFF_FFFF);
        assert_eq!(ms_to_ticks(MAX_SLEEP_TICKS), MAX_SLEEP_TICKS);
        assert_eq!(ms_to_ticks(MAX_SLEEP_TICKS + 1), MAX_SLEEP_TICKS);
        assert_eq!(ms_to_ticks(u32::MAX), MAX_SLEEP_TICKS);
        assert_eq!(clamp_sleep_ticks(u32::MAX), MAX_SLEEP_TICKS);
    }

    #[test]
    fn deadline_wraparound_is_ordered() {
        let now = 0xFFFF_FFF0;
        let deadline = deadline_after(now, 0x20);
        assert_eq!(deadline, 0x10);

        assert!(!has_reached(0xFFFF_FFF0, deadline));
        assert!(!has_reached(0x0000_000F, deadline));
        assert!(has_reached(0x0000_0010, deadline));
        assert!(has_reached(0x0000_0011, deadline));
    }

    #[test]
    fn exact_deadline_is_reached() {
        assert!(has_reached(100, 100));
        assert!(!has_reached(99, 100));
    }

    #[test]
    fn maximum_sleep_is_not_immediately_expired() {
        let now = 1234;
        let deadline = deadline_after(now, u32::MAX);
        assert_eq!(deadline, now.wrapping_add(MAX_SLEEP_TICKS));
        assert!(!has_reached(now, deadline));
        assert!(!has_reached(
            now.wrapping_add(MAX_SLEEP_TICKS - 1),
            deadline
        ));
        assert!(has_reached(now.wrapping_add(MAX_SLEEP_TICKS), deadline));
    }
}
