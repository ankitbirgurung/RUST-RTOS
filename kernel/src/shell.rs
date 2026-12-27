//! Fixed-buffer line editing and command parsing for the NANO-RX shell.
//!
//! The shell runs on the preemptive scheduler and has no heap. [`LineEditor`]
//! turns received UART bytes into echo/backspace/end-of-line events while
//! holding at most [`MAX_LINE_BYTES`] bytes, and [`parse_command`] recognizes
//! the built-in commands from a completed line. Both types are hardware
//! independent and host-tested.

/// Maximum number of bytes stored in one command line, excluding the
/// terminator.
pub const MAX_LINE_BYTES: usize = 64;

/// Result of feeding one received byte to [`LineEditor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEvent {
    /// The byte was consumed with no visible action (for example the `\n` of a
    /// `\r\n` pair, or an unsupported control byte).
    Ignored,
    /// Append this printable byte to the terminal echo.
    Echo(u8),
    /// Erase the previous echoed character (`\b`, space, `\b`).
    Backspace,
    /// A CR or LF terminator completed the line. The caller should inspect
    /// [`LineEditor::line`] and [`LineEditor::is_too_long`], handle the line,
    /// and call [`LineEditor::reset`] before feeding more bytes.
    End {
        /// Whether more than [`MAX_LINE_BYTES`] characters were entered.
        too_long: bool,
    },
}

/// Fixed-capacity line editor for one interactive command line.
///
/// Printable ASCII bytes (`0x20..=0x7e`) are stored and echoed while space
/// remains. Once the buffer holds [`MAX_LINE_BYTES`] bytes, further printable
/// bytes are counted as excess and are **not** echoed. Backspace (`0x08`) and
/// delete (`0x7f`) first discard excess bytes without erasing visible text,
/// then remove stored characters with [`LineEvent::Backspace`]. CR, LF, and
/// CRLF all terminate the line; the LF of a CRLF pair is ignored so it does
/// not produce an extra empty line. Other control bytes are ignored.
pub struct LineEditor {
    buffer: [u8; MAX_LINE_BYTES],
    len: usize,
    overflow: usize,
    skip_lf: bool,
}

impl LineEditor {
    /// Creates an empty line editor.
    pub const fn new() -> Self {
        Self {
            buffer: [0; MAX_LINE_BYTES],
            len: 0,
            overflow: 0,
            skip_lf: false,
        }
    }

    /// Feeds one received byte and returns the visible/terminal action.
    pub fn feed(&mut self, byte: u8) -> LineEvent {
        if self.skip_lf {
            self.skip_lf = false;
            if byte == b'\n' {
                return LineEvent::Ignored;
            }
        }

        match byte {
            b'\r' | b'\n' => {
                if byte == b'\r' {
                    self.skip_lf = true;
                }
                LineEvent::End {
                    too_long: self.overflow > 0,
                }
            }
            b'\x08' | b'\x7f' => {
                if self.overflow > 0 {
                    // Excess bytes were never echoed, so removing one must not
                    // erase the last visible character.
                    self.overflow -= 1;
                    LineEvent::Ignored
                } else if self.len > 0 {
                    self.len -= 1;
                    LineEvent::Backspace
                } else {
                    LineEvent::Ignored
                }
            }
            b' '..=b'~' => {
                if self.len < MAX_LINE_BYTES {
                    self.buffer[self.len] = byte;
                    self.len += 1;
                    LineEvent::Echo(byte)
                } else {
                    self.overflow = self.overflow.saturating_add(1);
                    LineEvent::Ignored
                }
            }
            _ => LineEvent::Ignored,
        }
    }

    /// Returns the bytes currently stored for the line.
    ///
    /// When [`Self::is_too_long`] is true this is the first
    /// [`MAX_LINE_BYTES`] bytes of the overlong input.
    pub fn line(&self) -> &[u8] {
        &self.buffer[..self.len]
    }

    /// Returns the number of stored bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns whether the line is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns whether more than [`MAX_LINE_BYTES`] bytes were entered.
    pub fn is_too_long(&self) -> bool {
        self.overflow > 0
    }

    /// Returns the number of excess bytes beyond the fixed buffer.
    pub fn overflow_bytes(&self) -> usize {
        self.overflow
    }

    /// Clears the line and excess-byte count for the next command.
    ///
    /// The CRLF skip state is preserved so the LF that follows a CR
    /// terminator is still ignored after the line is reset.
    pub fn reset(&mut self) {
        self.len = 0;
        self.overflow = 0;
    }
}

impl Default for LineEditor {
    fn default() -> Self {
        Self::new()
    }
}

/// Action accepted by the `demo` shell command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoAction {
    /// Start the producer/consumer demo.
    Start,
    /// Stop the producer/consumer demo.
    Stop,
    /// Show whether the demo is running and its progress counters.
    Status,
}

/// Built-in shell command parsed from a completed line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    /// Whitespace-only line.
    Empty,
    /// Show available commands.
    Help,
    /// Show kernel uptime.
    Uptime,
    /// Show registered tasks and stack use.
    Tasks,
    /// Show kernel errors and UART receive loss counters.
    Errors,
    /// Show product and kernel version information.
    Version,
    /// Reset the system.
    Reboot,
    /// Exit QEMU through semihosting.
    Shutdown,
    /// Start, stop, or query the producer/consumer demo.
    Demo(DemoAction),
    /// Show the accepted `demo` subcommands.
    DemoUsage,
    /// Unrecognized command text, trimmed of surrounding spaces and tabs.
    Unknown(&'a [u8]),
}

/// Parses a completed line into a built-in command.
///
/// Leading and trailing ASCII spaces and tabs are ignored. Command names are
/// case-sensitive and exact; extra words make the line an unknown command
/// (except `demo` alone, which reports its usage).
pub fn parse_command(line: &[u8]) -> Command<'_> {
    let trimmed = trim_ascii_whitespace(line);
    match trimmed {
        b"" => Command::Empty,
        b"help" => Command::Help,
        b"uptime" => Command::Uptime,
        b"tasks" => Command::Tasks,
        b"errors" => Command::Errors,
        b"version" => Command::Version,
        b"reboot" => Command::Reboot,
        b"shutdown" => Command::Shutdown,
        b"demo" => Command::DemoUsage,
        b"demo start" => Command::Demo(DemoAction::Start),
        b"demo stop" => Command::Demo(DemoAction::Stop),
        b"demo status" => Command::Demo(DemoAction::Status),
        other => Command::Unknown(other),
    }
}

fn trim_ascii_whitespace(mut line: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = line.split_first() {
        if first == b' ' || first == b'\t' {
            line = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = line.split_last() {
        if last == b' ' || last == b'\t' {
            line = rest;
        } else {
            break;
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_editor_stores_and_echoes_printable_ascii() {
        let mut editor = LineEditor::new();
        assert!(editor.is_empty());
        assert_eq!(editor.feed(b'h'), LineEvent::Echo(b'h'));
        assert_eq!(editor.feed(0x01), LineEvent::Ignored);
        assert_eq!(editor.feed(b'i'), LineEvent::Echo(b'i'));
        assert_eq!(editor.feed(b' '), LineEvent::Echo(b' '));
        assert_eq!(editor.feed(b'!'), LineEvent::Echo(b'!'));
        assert_eq!(editor.line(), b"hi !");
        assert_eq!(editor.len(), 4);
        assert!(!editor.is_empty());
        assert!(!editor.is_too_long());
        assert_eq!(editor.overflow_bytes(), 0);
    }

    #[test]
    fn line_editor_backspace_and_delete_edit_without_underflow() {
        let mut editor = LineEditor::new();
        assert_eq!(editor.feed(b'\x08'), LineEvent::Ignored);
        assert_eq!(editor.feed(b'\x7f'), LineEvent::Ignored);
        assert!(editor.is_empty());

        for byte in b"abc" {
            assert_eq!(editor.feed(*byte), LineEvent::Echo(*byte));
        }
        assert_eq!(editor.feed(b'\x08'), LineEvent::Backspace);
        assert_eq!(editor.line(), b"ab");
        assert_eq!(editor.feed(b'\x7f'), LineEvent::Backspace);
        assert_eq!(editor.line(), b"a");
        assert_eq!(editor.feed(b'\x08'), LineEvent::Backspace);
        assert_eq!(editor.line(), b"");
        assert_eq!(editor.feed(b'\x08'), LineEvent::Ignored);
    }

    #[test]
    fn line_editor_treats_cr_lf_and_crlf_as_single_terminators() {
        let mut editor = LineEditor::new();

        assert_eq!(editor.feed(b'o'), LineEvent::Echo(b'o'));
        assert_eq!(editor.feed(b'k'), LineEvent::Echo(b'k'));
        assert_eq!(editor.feed(b'\r'), LineEvent::End { too_long: false });
        assert_eq!(editor.line(), b"ok");
        editor.reset();
        assert!(editor.is_empty());
        assert_eq!(editor.feed(b'\n'), LineEvent::Ignored);

        assert_eq!(editor.feed(b'a'), LineEvent::Echo(b'a'));
        assert_eq!(editor.feed(b'\n'), LineEvent::End { too_long: false });
        assert_eq!(editor.line(), b"a");
        editor.reset();

        // An LF after an LF is a new empty line, not part of a CRLF pair.
        assert_eq!(editor.feed(b'\n'), LineEvent::End { too_long: false });
        editor.reset();

        // A bare CR terminates once; the next printable byte starts a new line.
        assert_eq!(editor.feed(b'b'), LineEvent::Echo(b'b'));
        assert_eq!(editor.feed(b'\r'), LineEvent::End { too_long: false });
        editor.reset();
        assert_eq!(editor.feed(b'c'), LineEvent::Echo(b'c'));
        assert_eq!(editor.line(), b"c");
    }

    #[test]
    fn line_editor_flags_overlong_lines_and_allows_backspace_recovery() {
        let mut editor = LineEditor::new();
        for _ in 0..MAX_LINE_BYTES {
            assert_eq!(editor.feed(b'a'), LineEvent::Echo(b'a'));
        }
        assert_eq!(editor.len(), MAX_LINE_BYTES);
        assert!(!editor.is_too_long());

        // Bytes past the limit are counted but not echoed.
        assert_eq!(editor.feed(b'b'), LineEvent::Ignored);
        assert_eq!(editor.feed(b'c'), LineEvent::Ignored);
        assert!(editor.is_too_long());
        assert_eq!(editor.overflow_bytes(), 2);
        assert_eq!(editor.len(), MAX_LINE_BYTES);
        assert_eq!(editor.line(), &[b'a'; MAX_LINE_BYTES]);

        // Backspace discards excess (never echoed) bytes first without erasing
        // visible text, then removes stored characters with a Backspace event.
        assert_eq!(editor.feed(b'\x08'), LineEvent::Ignored);
        assert_eq!(editor.overflow_bytes(), 1);
        assert!(editor.is_too_long());
        assert_eq!(editor.feed(b'\x08'), LineEvent::Ignored);
        assert!(!editor.is_too_long());
        assert_eq!(editor.line(), &[b'a'; MAX_LINE_BYTES]);
        assert_eq!(editor.feed(b'\x08'), LineEvent::Backspace);
        assert_eq!(editor.len(), MAX_LINE_BYTES - 1);
        assert_eq!(editor.line(), &[b'a'; MAX_LINE_BYTES - 1]);

        // Recovery back to exactly the limit makes the line valid again.
        assert_eq!(editor.feed(b'd'), LineEvent::Echo(b'd'));
        assert_eq!(editor.feed(b'\r'), LineEvent::End { too_long: false });
        editor.reset();
        assert!(!editor.is_too_long());
        assert_eq!(editor.len(), 0);

        // An overlong line reports the flag at end-of-line, then reset clears it.
        for _ in 0..MAX_LINE_BYTES {
            assert_eq!(editor.feed(b'x'), LineEvent::Echo(b'x'));
        }
        assert_eq!(editor.feed(b'x'), LineEvent::Ignored);
        assert_eq!(editor.feed(b'\n'), LineEvent::End { too_long: true });
        editor.reset();
        assert!(!editor.is_too_long());
        assert!(editor.is_empty());
    }

    #[test]
    fn parse_command_matches_known_commands_and_trims_whitespace() {
        assert_eq!(parse_command(b""), Command::Empty);
        assert_eq!(parse_command(b"   \t "), Command::Empty);
        assert_eq!(parse_command(b"help"), Command::Help);
        assert_eq!(parse_command(b"  help\t"), Command::Help);
        assert_eq!(parse_command(b"uptime"), Command::Uptime);
        assert_eq!(parse_command(b"\ttasks "), Command::Tasks);
        assert_eq!(parse_command(b"errors"), Command::Errors);
        assert_eq!(parse_command(b"version"), Command::Version);
        assert_eq!(parse_command(b"reboot"), Command::Reboot);
        assert_eq!(parse_command(b"shutdown"), Command::Shutdown);
        assert_eq!(parse_command(b"demo"), Command::DemoUsage);
        assert_eq!(
            parse_command(b"  demo start\t"),
            Command::Demo(DemoAction::Start)
        );
        assert_eq!(parse_command(b"demo stop"), Command::Demo(DemoAction::Stop));
        assert_eq!(
            parse_command(b"demo status"),
            Command::Demo(DemoAction::Status)
        );
        assert_eq!(
            parse_command(b"demo bogus"),
            Command::Unknown(b"demo bogus")
        );
        assert_eq!(parse_command(b"HELP"), Command::Unknown(b"HELP"));
        assert_eq!(parse_command(b"help me"), Command::Unknown(b"help me"));
        assert_eq!(parse_command(b"  bogus  "), Command::Unknown(b"bogus"));
    }
}
