//! Hardware-independent stack bounds, MPU guard planning, and canary checks.
//!
//! Every preemptive task stack has a 512-byte MPU guard region at its lowest
//! address, followed by a canary word and the usable stack. The guard is large
//! enough to contain a worst-case hardware exception frame (up to 108 bytes
//! including alignment padding) and ordinary local frames up to 256 bytes plus
//! compiler frame overhead, so an overflow faults in `MemManage` before it can
//! write below the guard. The Cortex-M architecture maps the guard region
//! no-access for the running task so a downward overflow faults before it can
//! corrupt memory below the stack. The recorded `[low, high)` bounds cover the
//! usable stack and canary (excluding the guard); on every context switch the
//! architecture also checks the canary and saved stack pointer. The canary
//! check remains an after-the-fact detector for cases such as deliberate canary
//! damage that do not touch the guard region.
//!
//! A very large local frame can still skip the guard: if a function prologue
//! subtracts more than 512 bytes from the stack pointer in one step and then
//! writes below the guard without touching the guard addresses, the MPU does
//! not fault on the skipped region. The guard is a bounded guard band, not a
//! complete memory-protection boundary; the switch-time canary and bounds
//! checks remain the fallback after such an overflow.

use crate::context::INITIAL_FRAME_WORDS;

/// Sentinel task ID used for the built-in idle context in stack diagnostics.
pub const IDLE_TASK_ID: u32 = u32::MAX;

/// Canary word written at the lowest word of every usable stack.
pub const STACK_CANARY: u32 = 0xDEAD_BEEF;

/// Fill pattern written over every task stack at spawn to measure peak use.
///
/// The architecture fills the usable stack with this word before writing the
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

/// Size of the MPU stack guard region at the bottom of every task stack.
///
/// 512 bytes is a power-of-two ARMv7-M MPU region large enough to cover a
/// worst-case hardware exception frame (up to 108 bytes including alignment
/// padding) and local arrays up to 256 bytes plus compiler frame overhead
/// without writing below the guard. The guard base must be aligned to this
/// size. The guard sits immediately below the canary word.
pub const MPU_GUARD_BYTES: u32 = 512;

/// Number of 32-bit words in the MPU stack guard region.
pub const MPU_GUARD_WORDS: usize = (MPU_GUARD_BYTES / 4) as usize;

/// Required alignment of a guarded task stack base, in bytes.
pub const MPU_GUARD_ALIGNMENT: u32 = MPU_GUARD_BYTES;

/// Words saved below the hardware frame by the PendSV prologue:
/// `EXC_RETURN` + padding, `s16`..`s31`, and `r4`..`r11`.
pub const PENDSV_SAVE_WORDS: usize = 2 + 16 + 8;

/// One extra word reserved for rounding an odd-word stack top down to the
/// 8-byte frame alignment used by [`crate::context::write_initial_frame`].
pub const STACK_ALIGNMENT_SLACK_WORDS: usize = 1;

/// Minimum usable stack size, excluding the MPU guard, that can hold the
/// canary, the initial extended frame, and one full PendSV save without
/// immediately touching the canary, including the word that may be left unused
/// when an odd-word stack top is rounded down to 8 bytes.
pub const MIN_USABLE_STACK_WORDS: usize =
    INITIAL_FRAME_WORDS + PENDSV_SAVE_WORDS + STACK_CANARY_WORDS + STACK_ALIGNMENT_SLACK_WORDS;

/// Minimum total stack storage in 32-bit words, including the 128-word MPU
/// guard region.
///
/// A stack slice shorter than this, or not aligned to [`MPU_GUARD_ALIGNMENT`],
/// is rejected by `preempt::spawn` and the C ABI. A stack at least this large
/// can still overflow later if a task uses too much stack; the MPU guard faults
/// on an access into the guard, while [`StackBounds::check`] still detects
/// canary damage or an out-of-bounds saved PSP on a context switch. A very
/// large local frame that skips over the guard can still bypass the MPU and is
/// only detected after the fact by the canary/bounds check.
pub const MIN_STACK_WORDS: usize = MPU_GUARD_WORDS + MIN_USABLE_STACK_WORDS;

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

/// Address bounds of one task's usable stack, including its low-end canary
/// word.
///
/// The usable stack is `[low + 4, high)`; `low` holds [`STACK_CANARY`]. A
/// guarded stack slice passed to `preempt::spawn` reserves the 512-byte guard
/// region immediately below `low`.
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
    /// This constructor does not reserve an MPU guard; use
    /// [`Self::from_guarded_slice`] for task stacks.
    pub fn from_slice(stack: &[u32]) -> Option<Self> {
        let low = u32::try_from(stack.as_ptr() as usize).ok()?;
        let bytes = u32::try_from(stack.len().checked_mul(4)?).ok()?;
        Self::new(low, low.checked_add(bytes)?)
    }

    /// Computes usable bounds from a guarded task stack slice.
    ///
    /// The first [`MPU_GUARD_WORDS`] words of the slice are reserved for the
    /// MPU guard region; the canary begins at the next word. Returns `None` if
    /// the stack is shorter than [`MIN_STACK_WORDS`], its base is not aligned
    /// to [`MPU_GUARD_ALIGNMENT`], or its address range does not fit in 32
    /// bits.
    pub fn from_guarded_slice(stack: &[u32]) -> Option<Self> {
        let base = u32::try_from(stack.as_ptr() as usize).ok()?;
        Self::from_guarded_base(base, stack.len())
    }

    fn from_guarded_base(base: u32, words: usize) -> Option<Self> {
        if words < MIN_STACK_WORDS || !base.is_multiple_of(MPU_GUARD_ALIGNMENT) {
            return None;
        }
        let bytes = u32::try_from(words.checked_mul(4)?).ok()?;
        let high = base.checked_add(bytes)?;
        let low = base.checked_add(MPU_GUARD_BYTES)?;
        Self::new(low, high)
    }

    /// Lowest address of the usable stack (the canary word).
    pub const fn low(self) -> u32 {
        self.low
    }

    /// One past the highest address of the usable stack.
    pub const fn high(self) -> u32 {
        self.high
    }

    /// Address of the canary word at the low end of the usable stack.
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

/// Address bounds of a 512-byte MPU stack guard region `[low, high)`.
///
/// The region is always exactly [`MPU_GUARD_BYTES`] bytes and its base is
/// aligned to [`MPU_GUARD_ALIGNMENT`]. The architecture programs this region
/// with no access for the running task. A very large local frame can still
/// jump over this bounded region before writing below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackGuard {
    low: u32,
    high: u32,
}

impl StackGuard {
    /// Creates a guard region spanning `[low, high)`.
    ///
    /// Returns `None` unless the range is exactly [`MPU_GUARD_BYTES`] bytes
    /// and `low` is aligned to [`MPU_GUARD_ALIGNMENT`].
    pub const fn new(low: u32, high: u32) -> Option<Self> {
        if !low.is_multiple_of(MPU_GUARD_ALIGNMENT) {
            return None;
        }
        match low.checked_add(MPU_GUARD_BYTES) {
            Some(expected) if expected == high => Some(Self { low, high }),
            _ => None,
        }
    }

    /// Returns the guard region immediately below `bounds`.
    ///
    /// Returns `None` if `bounds.low()` is too small or not aligned so that
    /// the guard base is 512-byte aligned.
    pub const fn below(bounds: StackBounds) -> Option<Self> {
        if bounds.low() < MPU_GUARD_BYTES {
            return None;
        }
        let low = bounds.low() - MPU_GUARD_BYTES;
        Self::new(low, bounds.low())
    }

    /// Lowest address of the guard region.
    pub const fn low(self) -> u32 {
        self.low
    }

    /// One past the highest address of the guard region.
    pub const fn high(self) -> u32 {
        self.high
    }

    /// Size of the guard region in bytes.
    pub const fn bytes(self) -> u32 {
        MPU_GUARD_BYTES
    }

    /// Returns whether `address` lies inside the guard region.
    pub const fn contains(self, address: u32) -> bool {
        address >= self.low && address < self.high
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
    fn minimum_stack_holds_guard_canary_initial_frame_and_pendsv_save() {
        assert_eq!(PENDSV_SAVE_WORDS, 26);
        assert_eq!(STACK_ALIGNMENT_SLACK_WORDS, 1);
        assert_eq!(MPU_GUARD_WORDS, 128);
        assert_eq!(MPU_GUARD_BYTES, 512);
        assert_eq!(MPU_GUARD_ALIGNMENT, 512);
        assert_eq!(MIN_USABLE_STACK_WORDS, 80);
        assert_eq!(MIN_STACK_WORDS, 208);
        assert_eq!(MIN_STACK_WORDS * 4, 832);
        let bounds = StackBounds::new(0x2000_0000, 0x2000_0000 + 320).unwrap();
        let initial_sp = bounds.high() - (INITIAL_FRAME_WORDS as u32) * 4;
        let saved_sp = initial_sp - (PENDSV_SAVE_WORDS as u32) * 4;
        assert_eq!(saved_sp, bounds.low() + 8);
        assert_eq!(saved_sp, bounds.min_sp() + 4);
        assert!(saved_sp > bounds.canary_addr());
        assert!(bounds.contains_sp(saved_sp));
    }

    #[test]
    fn guard_region_geometry_and_guarded_slice_bounds() {
        let base = 0x2000_0200u32;
        let bounds = StackBounds::from_guarded_base(base, MIN_STACK_WORDS).unwrap();
        assert_eq!(bounds.low(), base + MPU_GUARD_BYTES);
        assert_eq!(bounds.high(), base + (MIN_STACK_WORDS as u32) * 4);

        let guard = StackGuard::below(bounds).unwrap();
        assert_eq!(guard.low(), base);
        assert_eq!(guard.high(), base + MPU_GUARD_BYTES);
        assert_eq!(guard.bytes(), 512);
        assert!(guard.contains(base));
        assert!(guard.contains(base + 511));
        assert!(!guard.contains(base + 512));
        assert!(!guard.contains(base - 4));

        assert_eq!(
            StackBounds::from_guarded_base(base, MIN_STACK_WORDS - 1),
            None
        );
        assert_eq!(
            StackBounds::from_guarded_base(base + 4, MIN_STACK_WORDS),
            None,
            "a 4-byte-shifted base must be rejected"
        );
    }

    #[test]
    fn guard_covers_local_arrays_up_to_256_bytes_with_frame_overhead() {
        // A 256-byte local array plus up to 248 bytes of compiler frame
        // overhead stays inside the 512-byte guard even when the stack pointer
        // is only 8 bytes above the guard, so the prologue and first array
        // write fault in MemManage instead of skipping below the guard.
        let frame = 256u32 + 248;
        let min_sp_above_guard = 8u32;
        let new_sp = MPU_GUARD_BYTES + min_sp_above_guard - frame;
        assert!(new_sp > 0 && new_sp < MPU_GUARD_BYTES);
    }

    #[test]
    fn guard_rejects_bad_alignment_size_and_small_bounds() {
        assert_eq!(StackGuard::new(0x2000_0040, 0x2000_0240), None);
        assert_eq!(StackGuard::new(0x2000_0200, 0x2000_02FC), None);
        assert_eq!(
            StackGuard::new(0x2000_0200, 0x2000_0400),
            Some(StackGuard {
                low: 0x2000_0200,
                high: 0x2000_0400
            })
        );
        assert_eq!(
            StackGuard::below(StackBounds::new(0x2000_0200, 0x2000_1200).unwrap()),
            Some(StackGuard {
                low: 0x2000_0000,
                high: 0x2000_0200
            })
        );
        assert_eq!(
            StackGuard::below(StackBounds::new(0x2000_0040, 0x2000_1040).unwrap()),
            None
        );
        assert_eq!(StackGuard::below(StackBounds::new(0, 0x100).unwrap()), None);
    }
}
