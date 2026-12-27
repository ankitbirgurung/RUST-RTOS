//! Safe construction of a Cortex-M task's initial exception stack frame.
//!
//! A preemptive task starts by returning from an exception into Thread mode
//! using PSP with an extended (floating-point) exception frame. This module
//! defines that frame layout and writes it into a caller-provided stack slice
//! using only safe Rust, so the layout is host-testable.
//!
//! Frame layout from the lowest address (the task's initial PSP) upward:
//!
//! | Word offset | Contents |
//! | --- | --- |
//! | 0 | saved `EXC_RETURN` (`0xFFFF_FFED`, Thread mode, PSP, FP frame) |
//! | 1 | padding to keep the frame 8-byte aligned |
//! | 2..18 | saved `s16`..`s31` (zeroed initially) |
//! | 18..26 | saved `r4`..`r11` (zeroed initially) |
//! | 26 | `r0` (task argument) |
//! | 27 | `r1` (zero) |
//! | 28 | `r2` (zero) |
//! | 29 | `r3` (zero) |
//! | 30 | `r12` (zero) |
//! | 31 | `lr` (zero; task entries never return) |
//! | 32 | `pc` (entry point with the Thumb bit set) |
//! | 33 | `xPSR` (`0x0100_0000`, Thumb state) |
//! | 34..50 | hardware-stacked `s0`..`s15` (zeroed initially) |
//! | 50 | `FPSCR` (zero) |
//! | 51 | reserved word (zero) |
//!
//! The last 26 words are the ARMv7-M extended exception frame. Its basic
//! registers (`r0`..`r3`, `r12`, `lr`, `pc`, `xPSR`) come first at the lowest
//! addresses, followed by `s0`..`s15`, `FPSCR`, and the reserved word. The
//! frame is 0xD0 bytes from the saved PSP to the stack top, so relative to the
//! stack top the basic registers are at `r0 = -0x68`, `lr = -0x54`,
//! `pc = -0x50`, and `xPSR = -0x4C`; `s0`..`s15` occupy `-0x48`..`-0x0C`.

/// `EXC_RETURN` for a return to Thread mode using PSP with an extended
/// floating-point frame (bit 4 clear, bit 2 set).
pub const EXC_RETURN_THREAD_PSP_FP: u32 = 0xFFFF_FFED;

/// Initial `xPSR` value: Thumb state bit set, no pending exception.
pub const INITIAL_XPSR: u32 = 0x0100_0000;

/// Number of 32-bit words in the initial frame.
pub const INITIAL_FRAME_WORDS: usize = 52;

/// Size of the initial frame in bytes.
pub const INITIAL_FRAME_BYTES: usize = INITIAL_FRAME_WORDS * 4;

/// Word offset of the saved `EXC_RETURN`.
pub const WORD_EXC_RETURN: usize = 0;
/// Word offset of the alignment padding.
pub const WORD_PADDING: usize = 1;
/// Word offset of the first saved `s16` register (`s16`..`s31` follow).
pub const WORD_S16_S31: usize = 2;
/// Word offset of the first saved `r4` register (`r4`..`r11` follow).
pub const WORD_R4_R11: usize = 18;
/// Word offset of `r0`.
pub const WORD_R0: usize = 26;
/// Word offset of `r12`.
pub const WORD_R12: usize = 30;
/// Word offset of `lr`.
pub const WORD_LR: usize = 31;
/// Word offset of `pc`.
pub const WORD_PC: usize = 32;
/// Word offset of `xPSR`.
pub const WORD_XPSR: usize = 33;
/// Word offset of the first hardware-stacked `s0` register.
pub const WORD_S0_S15: usize = 34;
/// Word offset of `FPSCR`.
pub const WORD_FPSCR: usize = 50;
/// Word offset of the reserved hardware-frame word.
pub const WORD_RESERVED: usize = 51;

/// Writes an initial extended exception frame at the top of `stack`.
///
/// Returns the initial PSP value (the address of the frame's lowest word) on
/// success. The frame is placed at the end of `stack` and must be 8-byte
/// aligned. Returns `None` if the stack is too small or the frame start is not
/// 8-byte aligned.
///
/// `entry` is the task entry address; the Thumb bit is set in the stacked PC.
/// `arg` is passed to the task in `r0`.
pub fn write_initial_frame(stack: &mut [u32], entry: u32, arg: u32) -> Option<usize> {
    let frame_start_word = stack.len().checked_sub(INITIAL_FRAME_WORDS)?;
    let stack_addr = stack.as_ptr() as usize;
    let frame_addr = stack_addr.checked_add(frame_start_word.checked_mul(4)?)?;
    if frame_addr % 8 != 0 {
        return None;
    }

    let frame = &mut stack[frame_start_word..];
    frame.fill(0);
    frame[WORD_EXC_RETURN] = EXC_RETURN_THREAD_PSP_FP;
    frame[WORD_R0] = arg;
    frame[WORD_LR] = 0;
    frame[WORD_PC] = entry | 1;
    frame[WORD_XPSR] = INITIAL_XPSR;
    Some(frame_addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(align(8))]
    struct AlignedStack([u32; 1024]);

    #[test]
    fn initial_frame_has_expected_layout_and_alignment() {
        let mut stack = AlignedStack([0; 1024]);
        let base = stack.0.as_ptr() as usize;
        let sp = write_initial_frame(&mut stack.0, 0x0000_1234, 0xCAFE_BABE).unwrap();

        let expected_sp = base + (1024 - INITIAL_FRAME_WORDS) * 4;
        assert_eq!(sp, expected_sp);
        assert_eq!(sp % 8, 0);
        assert_eq!(INITIAL_FRAME_BYTES, 208);

        let frame = &stack.0[1024 - INITIAL_FRAME_WORDS..];
        assert_eq!(frame[WORD_EXC_RETURN], EXC_RETURN_THREAD_PSP_FP);
        assert_eq!(frame[WORD_EXC_RETURN] & 0x10, 0);
        assert_eq!(frame[WORD_PADDING], 0);
        assert!(frame[WORD_S16_S31..WORD_R4_R11].iter().all(|&w| w == 0));
        assert!(frame[WORD_R4_R11..WORD_R0].iter().all(|&w| w == 0));
        assert_eq!(frame[WORD_R0], 0xCAFE_BABE);
        assert!(frame[WORD_R0 + 1..WORD_PC].iter().all(|&w| w == 0));
        assert_eq!(frame[WORD_R12], 0);
        assert_eq!(frame[WORD_LR], 0);
        assert_eq!(frame[WORD_PC], 0x0000_1235);
        assert_eq!(frame[WORD_XPSR], INITIAL_XPSR);
        assert_eq!(frame[WORD_XPSR] & (1 << 24), 1 << 24);
        assert!(frame[WORD_S0_S15..WORD_FPSCR].iter().all(|&w| w == 0));
        assert_eq!(frame[WORD_FPSCR], 0);
        assert_eq!(frame[WORD_RESERVED], 0);
    }

    #[test]
    fn initial_frame_matches_arm_extended_frame_offsets() {
        let mut stack = AlignedStack([0; 1024]);
        let top = stack.0.as_ptr() as usize + core::mem::size_of_val(&stack.0);
        let sp = write_initial_frame(&mut stack.0, 0x0000_1234, 0xCAFE_BABE).unwrap();

        // The extended frame is 0x68 bytes: basic registers at the low end,
        // then s0-s15, FPSCR, and the reserved word at the high end.
        assert_eq!(top - sp, 0xD0);
        assert_eq!(sp + WORD_EXC_RETURN * 4, top - 0xD0);
        assert_eq!(sp + WORD_R0 * 4, top - 0x68);
        assert_eq!(sp + (WORD_R0 + 1) * 4, top - 0x64);
        assert_eq!(sp + WORD_R12 * 4, top - 0x58);
        assert_eq!(sp + WORD_LR * 4, top - 0x54);
        assert_eq!(sp + WORD_PC * 4, top - 0x50);
        assert_eq!(sp + WORD_XPSR * 4, top - 0x4C);
        assert_eq!(sp + WORD_S0_S15 * 4, top - 0x48);
        assert_eq!(sp + WORD_FPSCR * 4, top - 0x08);
        assert_eq!(sp + WORD_RESERVED * 4, top - 0x04);
        assert_eq!(WORD_R0, WORD_R4_R11 + 8);
        assert_eq!(WORD_XPSR + 1, WORD_S0_S15);
        assert_eq!(WORD_FPSCR + 1, WORD_RESERVED);
        assert_eq!(WORD_RESERVED + 1, INITIAL_FRAME_WORDS);
    }

    #[test]
    fn initial_frame_rejects_small_or_misaligned_stacks() {
        let mut small = AlignedStack([0; 1024]);
        assert_eq!(write_initial_frame(&mut small.0[..51], 0x100, 0), None);

        let mut misaligned = [0u32; 1025];
        let base = misaligned.as_ptr() as usize;
        let offset = if base % 8 == 0 { 1 } else { 0 };
        let slice = &mut misaligned[offset..offset + 1024];
        assert_eq!(write_initial_frame(slice, 0x100, 0), None);
    }

    #[test]
    fn initial_frame_uses_top_of_larger_stack() {
        let mut stack = AlignedStack([0; 1024]);
        let base = stack.0.as_ptr() as usize;
        let sp = write_initial_frame(&mut stack.0[..128], 0x200, 7).unwrap();
        assert_eq!(sp, base + (128 - INITIAL_FRAME_WORDS) * 4);
        assert_eq!(stack.0[128 - INITIAL_FRAME_WORDS + WORD_R0], 7);
    }
}
