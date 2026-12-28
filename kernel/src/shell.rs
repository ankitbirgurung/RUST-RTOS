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

/// Action accepted by the `usb` shell command.
#[cfg(feature = "usb-storage")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbAction {
    /// Insert the simulated stick and mount its FAT filesystem.
    Insert,
    /// Eject the simulated stick.
    Eject,
    /// Show media and capacity status.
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
    /// Show the shell event group's latched bits and waiter count.
    Events,
    /// Set event bits in the shell event group.
    EventSet(u32),
    /// Clear event bits in the shell event group.
    EventClear(u32),
    /// Wait up to `ticks` for any of `mask` in the shell event group.
    EventWait {
        /// Event bits to wait for.
        mask: u32,
        /// Maximum wait in kernel ticks.
        ticks: u32,
    },
    /// Show the accepted `event` subcommands.
    EventUsage,
    /// List bound software timer slots and the shell timer callback count.
    Timers,
    /// Start or restart the shell one-shot or periodic timer.
    TimerStart {
        /// Timer period in kernel ticks.
        ticks: u32,
        /// Whether the timer repeats until stopped.
        periodic: bool,
    },
    /// Stop the shell software timer.
    TimerStop,
    /// Show the accepted `timer` subcommands.
    TimerUsage,
    /// Show critical-task watchdog entries.
    Watchdog,
    /// Register the shell task with the watchdog for `ticks` ticks.
    WatchdogRegister(u32),
    /// Check in the shell task's watchdog entry.
    WatchdogKick,
    /// Remove the shell task's watchdog entry.
    WatchdogUnregister,
    /// Dump the persistent robot black box.
    BlackboxDump,
    /// Clear the persistent robot black box, including a latched failure.
    BlackboxClear,
    /// Run the sensor-failure/crash/reboot/dump black-box demo.
    BlackboxDemo,
    /// Insert, eject, or query the simulated USB stick.
    #[cfg(feature = "usb-storage")]
    Usb(UsbAction),
    /// Show the accepted `usb` subcommands.
    #[cfg(feature = "usb-storage")]
    UsbUsage,
    /// List a directory on the simulated USB stick (`/` when omitted).
    #[cfg(feature = "usb-storage")]
    FileList(&'a str),
    /// Read a file on the simulated USB stick to the console.
    #[cfg(feature = "usb-storage")]
    FileRead(&'a str),
    /// Create or replace a file on the simulated USB stick with inline data.
    #[cfg(feature = "usb-storage")]
    FileWrite {
        /// Destination path.
        path: &'a str,
        /// Bytes to store.
        data: &'a [u8],
    },
    /// Copy one file on the simulated USB stick to another path.
    #[cfg(feature = "usb-storage")]
    FileCopy {
        /// Existing source path.
        source: &'a str,
        /// Destination path.
        destination: &'a str,
    },
    /// Remove a file or empty directory on the simulated USB stick.
    #[cfg(feature = "usb-storage")]
    FileRemove(&'a str),
    /// Create a directory on the simulated USB stick.
    #[cfg(feature = "usb-storage")]
    FileMkdir(&'a str),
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
        b"events" => Command::Events,
        b"timers" => Command::Timers,
        b"watchdog" => Command::Watchdog,
        b"blackbox" | b"blackbox dump" => Command::BlackboxDump,
        b"blackbox clear" => Command::BlackboxClear,
        b"blackbox demo" => Command::BlackboxDemo,
        other => parse_extended_command(other),
    }
}

/// Splits the first whitespace-delimited token from `input`.
fn split_token(input: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut start = 0;
    while start < input.len() && (input[start] == b' ' || input[start] == b'\t') {
        start += 1;
    }
    if start == input.len() {
        return None;
    }
    let mut end = start;
    while end < input.len() && input[end] != b' ' && input[end] != b'\t' {
        end += 1;
    }
    Some((&input[start..end], &input[end..]))
}

/// Parses one unsigned decimal or `0x`/`0X`-prefixed hexadecimal token.
fn parse_u32_token(input: &[u8]) -> Option<u32> {
    let (token, rest) = split_token(input)?;
    if split_token(rest).is_some() || token.is_empty() {
        return None;
    }
    let (digits, radix) =
        if token.len() > 2 && token[0] == b'0' && (token[1] == b'x' || token[1] == b'X') {
            (&token[2..], 16u32)
        } else {
            (token, 10u32)
        };
    let mut value = 0u32;
    for &byte in digits {
        let digit = match byte {
            b'0'..=b'9' => u32::from(byte - b'0'),
            b'a'..=b'f' if radix == 16 => u32::from(byte - b'a') + 10,
            b'A'..=b'F' if radix == 16 => u32::from(byte - b'A') + 10,
            _ => return None,
        };
        if digit >= radix {
            return None;
        }
        value = value.checked_mul(radix)?.checked_add(digit)?;
    }
    Some(value)
}

fn parse_extended_command<'a>(trimmed: &'a [u8]) -> Command<'a> {
    let Some((command, rest)) = split_token(trimmed) else {
        return Command::Empty;
    };
    match command {
        b"event" => parse_event_command(trimmed, rest),
        b"timer" => parse_timer_command(trimmed, rest),
        b"watchdog" => parse_watchdog_command(trimmed, rest),
        #[cfg(feature = "usb-storage")]
        b"usb" => parse_usb_command(trimmed, rest),
        #[cfg(feature = "usb-storage")]
        b"ls" => parse_ls_command(trimmed, rest),
        #[cfg(feature = "usb-storage")]
        b"cat" => parse_single_path_command(trimmed, rest)
            .map_or(Command::Unknown(trimmed), Command::FileRead),
        #[cfg(feature = "usb-storage")]
        b"rm" => parse_single_path_command(trimmed, rest)
            .map_or(Command::Unknown(trimmed), Command::FileRemove),
        #[cfg(feature = "usb-storage")]
        b"mkdir" => parse_single_path_command(trimmed, rest)
            .map_or(Command::Unknown(trimmed), Command::FileMkdir),
        #[cfg(feature = "usb-storage")]
        b"write" => parse_write_command(trimmed, rest),
        #[cfg(feature = "usb-storage")]
        b"cp" => parse_copy_command(trimmed, rest),
        _ => Command::Unknown(trimmed),
    }
}

#[cfg(feature = "usb-storage")]
fn parse_path_token(token: &[u8]) -> Option<&str> {
    core::str::from_utf8(token).ok()
}

#[cfg(feature = "usb-storage")]
fn parse_usb_command<'a>(trimmed: &'a [u8], rest: &'a [u8]) -> Command<'a> {
    let Some((subcommand, args)) = split_token(rest) else {
        return Command::UsbUsage;
    };
    if split_token(args).is_some() {
        return Command::Unknown(trimmed);
    }
    match subcommand {
        b"insert" => Command::Usb(UsbAction::Insert),
        b"eject" => Command::Usb(UsbAction::Eject),
        b"status" => Command::Usb(UsbAction::Status),
        _ => Command::Unknown(trimmed),
    }
}

#[cfg(feature = "usb-storage")]
fn parse_ls_command<'a>(trimmed: &'a [u8], rest: &'a [u8]) -> Command<'a> {
    let Some((token, tail)) = split_token(rest) else {
        return Command::FileList("");
    };
    if split_token(tail).is_some() {
        return Command::Unknown(trimmed);
    }
    match parse_path_token(token) {
        Some(path) => Command::FileList(path),
        None => Command::Unknown(trimmed),
    }
}

#[cfg(feature = "usb-storage")]
fn parse_single_path_command<'a>(_trimmed: &'a [u8], rest: &'a [u8]) -> Option<&'a str> {
    let (token, tail) = split_token(rest)?;
    if split_token(tail).is_some() {
        return None;
    }
    parse_path_token(token)
}

#[cfg(feature = "usb-storage")]
fn parse_write_command<'a>(trimmed: &'a [u8], rest: &'a [u8]) -> Command<'a> {
    let Some((token, data)) = split_token(rest) else {
        return Command::Unknown(trimmed);
    };
    let Some(path) = parse_path_token(token) else {
        return Command::Unknown(trimmed);
    };
    Command::FileWrite {
        path,
        data: trim_ascii_whitespace(data),
    }
}

#[cfg(feature = "usb-storage")]
fn parse_copy_command<'a>(trimmed: &'a [u8], rest: &'a [u8]) -> Command<'a> {
    let Some((source_token, tail)) = split_token(rest) else {
        return Command::Unknown(trimmed);
    };
    let Some((destination_token, tail)) = split_token(tail) else {
        return Command::Unknown(trimmed);
    };
    if split_token(tail).is_some() {
        return Command::Unknown(trimmed);
    }
    let (Some(source), Some(destination)) = (
        parse_path_token(source_token),
        parse_path_token(destination_token),
    ) else {
        return Command::Unknown(trimmed);
    };
    Command::FileCopy {
        source,
        destination,
    }
}

fn parse_event_command<'a>(trimmed: &'a [u8], rest: &[u8]) -> Command<'a> {
    let Some((subcommand, args)) = split_token(rest) else {
        return Command::EventUsage;
    };
    match subcommand {
        b"status" if split_token(args).is_none() => Command::Events,
        b"set" => match parse_u32_token(args) {
            Some(mask) => Command::EventSet(mask),
            None => Command::Unknown(trimmed),
        },
        b"clear" => match parse_u32_token(args) {
            Some(mask) => Command::EventClear(mask),
            None => Command::Unknown(trimmed),
        },
        b"wait" => {
            let Some((mask, ticks_rest)) = split_token(args) else {
                return Command::Unknown(trimmed);
            };
            let Some(ticks) = parse_u32_token(ticks_rest) else {
                return Command::Unknown(trimmed);
            };
            let Some(mask) = parse_u32_token(mask) else {
                return Command::Unknown(trimmed);
            };
            Command::EventWait { mask, ticks }
        }
        _ => Command::Unknown(trimmed),
    }
}

fn parse_timer_command<'a>(trimmed: &'a [u8], rest: &[u8]) -> Command<'a> {
    let Some((subcommand, args)) = split_token(rest) else {
        return Command::TimerUsage;
    };
    match subcommand {
        b"stop" if split_token(args).is_none() => Command::TimerStop,
        b"start" => {
            let Some((ticks_token, tail)) = split_token(args) else {
                return Command::Unknown(trimmed);
            };
            let Some(ticks) = parse_u32_token(ticks_token) else {
                return Command::Unknown(trimmed);
            };
            match split_token(tail) {
                None => Command::TimerStart {
                    ticks,
                    periodic: false,
                },
                Some((mode, tail)) if mode == b"periodic" && split_token(tail).is_none() => {
                    Command::TimerStart {
                        ticks,
                        periodic: true,
                    }
                }
                _ => Command::Unknown(trimmed),
            }
        }
        _ => Command::Unknown(trimmed),
    }
}

fn parse_watchdog_command<'a>(trimmed: &'a [u8], rest: &[u8]) -> Command<'a> {
    let Some((subcommand, args)) = split_token(rest) else {
        return Command::Watchdog;
    };
    match subcommand {
        b"register" => match parse_u32_token(args) {
            Some(ticks) => Command::WatchdogRegister(ticks),
            None => Command::Unknown(trimmed),
        },
        b"kick" if split_token(args).is_none() => Command::WatchdogKick,
        b"unregister" if split_token(args).is_none() => Command::WatchdogUnregister,
        _ => Command::Unknown(trimmed),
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

    #[test]
    fn parse_command_parses_events_timers_and_watchdog_commands() {
        assert_eq!(parse_command(b"events"), Command::Events);
        assert_eq!(parse_command(b"event"), Command::EventUsage);
        assert_eq!(parse_command(b"event status"), Command::Events);
        assert_eq!(parse_command(b"event set 5"), Command::EventSet(5));
        assert_eq!(parse_command(b"event set 0x1A"), Command::EventSet(0x1A));
        assert_eq!(
            parse_command(b"event clear 0X10"),
            Command::EventClear(0x10)
        );
        assert_eq!(
            parse_command(b"event wait 0x4 25"),
            Command::EventWait {
                mask: 0x4,
                ticks: 25
            }
        );
        assert_eq!(parse_command(b"event set"), Command::Unknown(b"event set"));
        assert_eq!(
            parse_command(b"event set nope"),
            Command::Unknown(b"event set nope")
        );
        assert_eq!(
            parse_command(b"event wait 1"),
            Command::Unknown(b"event wait 1")
        );
        assert_eq!(
            parse_command(b"event wait 1 2 3"),
            Command::Unknown(b"event wait 1 2 3")
        );
        assert_eq!(
            parse_command(b"event wait 4294967296 1"),
            Command::Unknown(b"event wait 4294967296 1")
        );

        assert_eq!(parse_command(b"timers"), Command::Timers);
        assert_eq!(parse_command(b"timer"), Command::TimerUsage);
        assert_eq!(
            parse_command(b"timer start 10"),
            Command::TimerStart {
                ticks: 10,
                periodic: false
            }
        );
        assert_eq!(
            parse_command(b"timer start 0x10 periodic"),
            Command::TimerStart {
                ticks: 0x10,
                periodic: true
            }
        );
        assert_eq!(parse_command(b"timer stop"), Command::TimerStop);
        assert_eq!(
            parse_command(b"timer start 0"),
            Command::TimerStart {
                ticks: 0,
                periodic: false
            }
        );
        assert_eq!(
            parse_command(b"timer start 5 bogus"),
            Command::Unknown(b"timer start 5 bogus")
        );
        assert_eq!(
            parse_command(b"timer stop now"),
            Command::Unknown(b"timer stop now")
        );

        assert_eq!(parse_command(b"watchdog"), Command::Watchdog);
        assert_eq!(
            parse_command(b"watchdog register 500"),
            Command::WatchdogRegister(500)
        );
        assert_eq!(parse_command(b"watchdog kick"), Command::WatchdogKick);
        assert_eq!(
            parse_command(b"watchdog unregister"),
            Command::WatchdogUnregister
        );
        assert_eq!(
            parse_command(b"watchdog register"),
            Command::Unknown(b"watchdog register")
        );
        assert_eq!(
            parse_command(b"watchdog kick extra"),
            Command::Unknown(b"watchdog kick extra")
        );
        assert_eq!(
            parse_command(b"watchdog bogus"),
            Command::Unknown(b"watchdog bogus")
        );

        assert_eq!(parse_command(b"blackbox"), Command::BlackboxDump);
        assert_eq!(parse_command(b"  blackbox dump\t"), Command::BlackboxDump);
        assert_eq!(parse_command(b"blackbox clear"), Command::BlackboxClear);
        assert_eq!(parse_command(b"  blackbox clear\t"), Command::BlackboxClear);
        assert_eq!(parse_command(b"blackbox demo"), Command::BlackboxDemo);
        assert_eq!(
            parse_command(b"blackbox bogus"),
            Command::Unknown(b"blackbox bogus")
        );
    }

    #[cfg(feature = "usb-storage")]
    #[test]
    fn parse_command_parses_usb_and_file_commands() {
        assert_eq!(parse_command(b"usb"), Command::UsbUsage);
        assert_eq!(
            parse_command(b"usb insert"),
            Command::Usb(UsbAction::Insert)
        );
        assert_eq!(
            parse_command(b"  usb eject\t"),
            Command::Usb(UsbAction::Eject)
        );
        assert_eq!(
            parse_command(b"usb status"),
            Command::Usb(UsbAction::Status)
        );
        assert_eq!(
            parse_command(b"usb insert extra"),
            Command::Unknown(b"usb insert extra")
        );
        assert_eq!(parse_command(b"usb bogus"), Command::Unknown(b"usb bogus"));

        assert_eq!(parse_command(b"ls"), Command::FileList(""));
        assert_eq!(parse_command(b"  ls docs\t"), Command::FileList("docs"));
        assert_eq!(parse_command(b"ls a b"), Command::Unknown(b"ls a b"));
        assert_eq!(
            parse_command(b"cat docs/a.txt"),
            Command::FileRead("docs/a.txt")
        );
        assert_eq!(parse_command(b"cat"), Command::Unknown(b"cat"));
        assert_eq!(parse_command(b"cat a b"), Command::Unknown(b"cat a b"));
        assert_eq!(
            parse_command(b"write notes.txt hello world  "),
            Command::FileWrite {
                path: "notes.txt",
                data: b"hello world"
            }
        );
        assert_eq!(
            parse_command(b"write empty.txt"),
            Command::FileWrite {
                path: "empty.txt",
                data: b""
            }
        );
        assert_eq!(parse_command(b"write"), Command::Unknown(b"write"));
        assert_eq!(
            parse_command(b"cp a.txt b.txt"),
            Command::FileCopy {
                source: "a.txt",
                destination: "b.txt"
            }
        );
        assert_eq!(parse_command(b"cp a.txt"), Command::Unknown(b"cp a.txt"));
        assert_eq!(
            parse_command(b"cp a.txt b.txt c.txt"),
            Command::Unknown(b"cp a.txt b.txt c.txt")
        );
        assert_eq!(
            parse_command(b"rm docs/a.txt"),
            Command::FileRemove("docs/a.txt")
        );
        assert_eq!(parse_command(b"rm"), Command::Unknown(b"rm"));
        assert_eq!(parse_command(b"mkdir docs"), Command::FileMkdir("docs"));
        assert_eq!(parse_command(b"mkdir"), Command::Unknown(b"mkdir"));
        assert_eq!(parse_command(b"mkdir a b"), Command::Unknown(b"mkdir a b"));
    }

    #[cfg(not(feature = "usb-storage"))]
    #[test]
    fn parse_command_rejects_usb_and_file_commands_without_feature() {
        assert_eq!(
            parse_command(b"usb insert"),
            Command::Unknown(b"usb insert")
        );
        assert_eq!(parse_command(b"ls"), Command::Unknown(b"ls"));
        assert_eq!(parse_command(b"cat a.txt"), Command::Unknown(b"cat a.txt"));
        assert_eq!(
            parse_command(b"write a.txt data"),
            Command::Unknown(b"write a.txt data")
        );
        assert_eq!(
            parse_command(b"cp a.txt b.txt"),
            Command::Unknown(b"cp a.txt b.txt")
        );
        assert_eq!(parse_command(b"rm a.txt"), Command::Unknown(b"rm a.txt"));
        assert_eq!(
            parse_command(b"mkdir docs"),
            Command::Unknown(b"mkdir docs")
        );
    }
}
