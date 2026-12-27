//! Hardware-independent stack bounds and canary checks for preemptive tasks.
//!
//! Each preemptive task stack has a canary word at its lowest address and a
//! recorded `[low, high)` address range. On every context switch the
//! architecture checks both the canary and the saved stack pointer. This is
//! overflow **detection after the fact**: the canary and bounds do not stop a
//! task from writing below its stack, they only let the scheduler notice and
//! halt the system before the corrupted context runs again.

use crate::context::INITIAL_FRAME_WORDS;

/// Sentinel task ID used for the built-in idle context in stack diagnostics.
pub const IDLE_TASK_ID: u32 = u32::MAX;

/// Canary word written at the lowest word of every task stack.
pub const STACK_CANARY: u32 = 0xDEAD_BEEF;

/// Fill pattern written over every task stack at spawn to measure peak use.
///
/// The architecture fills a task stack with this word before writing the
/// canary and initial frame. When diagnostics scan upward from the canary, the
/// first word that differs from this pattern marks the lowest address the task
/// has touched. A task that happens to store this exact word in its deepest
/// slot can make the reported peak slightly smaller; this is a sampling
/// limitation, not a safety check.
pub const STACK_FILL_PATTERN: u32 = 0xA5A5_A5A5;

/// Number of 32-bit words occupied by the stack canary.
pub const STACK_CANARY_WORDS: usize = 1;

/// Size of the stack canary in bytes.
pub const STACK_CANARY_BYTES: u32 = (STACK_CANARY_WORDS * 4) as u32;

/// Words saved below the hardware frame by the PendSV prologue:
/// `EXC_RETURN` + padding, `s16`..`s31`, and `r4`..`r11`.
pub const PENDSV_SAVE_WORDS: usize = 2 + 16 + 8;

/// One extra word reserved for rounding an odd-word stack top down to the
/// 8-byte frame alignment used by [`crate::context::write_initial_frame`].
pub const STACK_ALIGNMENT_SLACK_WORDS: usize = 1;

/// Minimum stack size that can hold the canary, the initial extended frame,
/// and one full PendSV save without immediately touching the canary, including
/// the word that may be left unused when an odd-word stack top is rounded down
/// to 8 bytes.
///
/// A stack shorter than this is rejected by `preempt::spawn` and
/// `kernel::context::write_initial_frame`; a stack at least this large can
/// still overflow later if a task uses too much stack, which is detected after
/// the fact by [`StackBounds::check`].
pub const MIN_STACK_WORDS: usize =
    INITIAL_FRAME_WORDS + PENDSV_SAVE_WORDS + STACK_CANARY_WORDS + STACK_ALIGNMENT_SLACK_WORDS;

/// Counts the words a task has used from its fill pattern.
///
/// The canary word at index 0 is ignored because it is intentionally not the
/// fill pattern. Scanning from the canary toward the high end, the first word
/// that differs from [`STACK_FILL_PATTERN`] is the lowest touched word; every
/// word from there through the top of the stack counts as used. Returns zero
/// for an empty, canary-only, or untouched stack.
pub fn stack_peak_words(stack: &[u32]) -> u32 {
    if stack.len() <= STACK_CANARY_WORDS {
        return 0;
    }
    let Some(offset) = stack[STACK_CANARY_WORDS..]
        .iter()
        .position(|&word| word != STACK_FILL_PATTERN)
    else {
        return 0;
    };
    let lowest_touched = offset + STACK_CANARY_WORDS;
    (stack.len() - lowest_touched) as u32
}

/// Reason a stack check failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackCheckError {
    /// The canary word at the low end of the stack was modified.
    CanaryCorrupted,
    /// The saved stack pointer is outside the usable stack range.
    StackPointerOutOfBounds,
}

/// Address bounds of one task stack, including its low-end canary word.
///
/// The usable stack is `[low + 4, high)`; `low` holds [`STACK_CANARY`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackBounds {
    low: u32,
    high: u32,
}

impl StackBounds {
    /// Creates bounds for a stack spanning `[low, high)`.
    ///
    /// Returns `None` if the range is empty, reversed, or too small to contain
    /// the canary word.
    pub const fn new(low: u32, high: u32) -> Option<Self> {
        if high <= low {
            return None;
        }
        if high - low < STACK_CANARY_BYTES {
            return None;
        }
        Some(Self { low, high })
    }

    /// Computes bounds from a 32-bit-addressable stack slice.
    ///
    /// Returns `None` if the slice is empty, too small for the canary, or its
    /// address range does not fit in 32 bits (for example on a 64-bit host).
    pub fn from_slice(stack: &[u32]) -> Option<Self> {
        let low = u32::try_from(stack.as_ptr() as usize).ok()?;
        let bytes = u32::try_from(stack.len().checked_mul(4)?).ok()?;
        Self::new(low, low.checked_add(bytes)?)
    }

    /// Lowest address of the stack (the canary word).
    pub const fn low(self) -> u32 {
        self.low
    }

    /// One past the highest address of the stack.
    pub const fn high(self) -> u32 {
        self.high
    }

    /// Address of the canary word at the low end of the stack.
    pub const fn canary_addr(self) -> u32 {
        self.low
    }

    /// Lowest stack pointer value that does not overlap the canary word.
    pub const fn min_sp(self) -> u32 {
        self.low + STACK_CANARY_BYTES
    }

    /// Returns whether `sp` points inside the usable stack, above the canary
    /// and below the stack top.
    pub const fn contains_sp(self, sp: u32) -> bool {
        sp >= self.min_sp() && sp < self.high
    }

    /// Checks the canary value and the saved stack pointer.
    ///
    /// The canary is checked first, then the pointer bounds. A failure means
    /// the stack has already overflowed; this check does not prevent the write
    /// that caused it.
    pub const fn check(self, sp: u32, canary: u32) -> Result<(), StackCheckError> {
        if canary != STACK_CANARY {
            return Err(StackCheckError::CanaryCorrupted);
        }
        if !self.contains_sp(sp) {
            return Err(StackCheckError::StackPointerOutOfBounds);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_reject_invalid_ranges() {
        assert_eq!(StackBounds::new(0x2000_1000, 0x2000_1000), None);
        assert_eq!(StackBounds::new(0x2000_1004, 0x2000_1000), None);
        assert_eq!(StackBounds::new(0x2000_1000, 0x2000_1003), None);
        assert_eq!(
            StackBounds::new(0x2000_1000, 0x2000_1004),
            Some(StackBounds {
                low: 0x2000_1000,
                high: 0x2000_1004
            })
        );
    }

    #[test]
    fn contains_sp_excludes_canary_and_top() {
        let bounds = StackBounds::new(0x2000_1000, 0x2000_2000).unwrap();
        assert_eq!(bounds.low(), 0x2000_1000);
        assert_eq!(bounds.high(), 0x2000_2000);
        assert_eq!(bounds.canary_addr(), 0x2000_1000);
        assert_eq!(bounds.min_sp(), 0x2000_1004);
        assert!(!bounds.contains_sp(0x2000_0FFC));
        assert!(!bounds.contains_sp(0x2000_1000));
        assert!(!bounds.contains_sp(0x2000_1003));
        assert!(bounds.contains_sp(0x2000_1004));
        assert!(bounds.contains_sp(0x2000_1FFC));
        assert!(!bounds.contains_sp(0x2000_2000));
        assert!(!bounds.contains_sp(0x2000_2004));
    }

    #[test]
    fn check_accepts_intact_canary_and_in_bounds_sp() {
        let bounds = StackBounds::new(0x2000_1000, 0x2000_2000).unwrap();
        assert_eq!(bounds.check(0x2000_1F00, STACK_CANARY), Ok(()));
        assert_eq!(bounds.check(0x2000_1004, STACK_CANARY), Ok(()));
    }

    #[test]
    fn check_reports_corrupted_canary_and_out_of_bounds_sp() {
        let bounds = StackBounds::new(0x2000_1000, 0x2000_2000).unwrap();
        assert_eq!(
            bounds.check(0x2000_1F00, STACK_CANARY ^ 1),
            Err(StackCheckError::CanaryCorrupted)
        );
        assert_eq!(
            bounds.check(0x2000_1000, STACK_CANARY),
            Err(StackCheckError::StackPointerOutOfBounds)
        );
        assert_eq!(
            bounds.check(0x2000_2000, STACK_CANARY),
            Err(StackCheckError::StackPointerOutOfBounds)
        );
        assert_eq!(
            bounds.check(0x2000_0F00, STACK_CANARY ^ 1),
            Err(StackCheckError::CanaryCorrupted)
        );
    }

    #[test]
    fn fill_pattern_peak_counts_used_words_above_the_canary() {
        let mut stack = [STACK_FILL_PATTERN; 16];
        stack[0] = STACK_CANARY;
        assert_eq!(stack_peak_words(&stack), 0);
        assert_eq!(stack_peak_words(&stack[..1]), 0);
        assert_eq!(stack_peak_words(&[]), 0);

        // Touch four words at the top; the canary must not count as used.
        stack[12] = 0x1111_1111;
        assert_eq!(stack_peak_words(&stack), 4);
        stack[15] = 0x2222_2222;
        assert_eq!(stack_peak_words(&stack), 4);

        // A deeper write extends the high-water mark through the top.
        stack[4] = 0x3333_3333;
        assert_eq!(stack_peak_words(&stack), 12);

        // Corrupting the canary does not change the fill-pattern scan; the
        // switch-time canary check is a separate overflow detector.
        stack[0] = 0;
        assert_eq!(stack_peak_words(&stack), 12);
    }

    #[test]
    fn minimum_stack_holds_canary_initial_frame_and_pendsv_save() {
        assert_eq!(PENDSV_SAVE_WORDS, 26);
        assert_eq!(STACK_ALIGNMENT_SLACK_WORDS, 1);
        assert_eq!(MIN_STACK_WORDS, 80);
        assert_eq!(MIN_STACK_WORDS * 4, 320);
        let bounds = StackBounds::new(0x2000_0000, 0x2000_0000 + 320).unwrap();
        let initial_sp = bounds.high() - (INITIAL_FRAME_WORDS as u32) * 4;
        let saved_sp = initial_sp - (PENDSV_SAVE_WORDS as u32) * 4;
        assert_eq!(saved_sp, bounds.low() + 8);
        assert_eq!(saved_sp, bounds.min_sp() + 4);
        assert!(saved_sp > bounds.canary_addr());
        assert!(bounds.contains_sp(saved_sp));
    }
}
