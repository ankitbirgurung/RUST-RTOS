//! Host replay and timeline tool for NANO-RX black-box dumps.
//!
//! The tool parses the line-oriented text dump produced by the firmware
//! `blackbox` shell command, prints the recorded timeline, replays the same
//! inputs through the shared deterministic robot controller, and checks that
//! every replayed command, motor output, and safe state matches the recording.

use std::env;
use std::fs;
use std::process::ExitCode;

const USAGE: &str = "usage: nano-replay <blackbox-dump.txt> [--gain <n>] [--damping <n>] [--balance <n>] [--target-mm <n>] [--max-command <n>] [--timeout <ticks>]";

use kernel::blackbox::{
    BlackBoxFreezeReason, BlackBoxRecord, BLACKBOX_MAGIC, BLACKBOX_VERSION, HEADER_RAM_BYTES,
    NO_SAFE_STATE, RECORD_FLAG_PRE_ARMED, RECORD_FLAG_PRE_LAST_COMMAND, RECORD_RAM_BYTES,
};
use kernel::replay::replay_records;
use kernel::robot::{ControlSettings, MotorOutput};
use kernel::safety::SafeStateReason;

#[derive(Debug)]
struct DumpHeader {
    magic: u32,
    version: u16,
    record_size: u16,
    capacity: u16,
    count: u16,
    head: u16,
    next_sequence: u32,
    frozen: u8,
    freeze_reason: String,
    checksum: u32,
    records_crc: u32,
    memory_bytes: usize,
    header_bytes: usize,
    record_bytes: usize,
}

#[derive(Debug)]
struct Dump {
    header: DumpHeader,
    settings: ControlSettings,
    records: Vec<BlackBoxRecord>,
}

fn parse_number<T: TryFrom<u64>>(value: &str) -> Result<T, String> {
    let parsed = if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16)
    } else {
        value.parse::<u64>()
    }
    .map_err(|_| format!("invalid number '{value}'"))?;
    T::try_from(parsed).map_err(|_| format!("number '{value}' out of range"))
}

fn parse_i16(value: &str) -> Result<i16, String> {
    value
        .parse::<i16>()
        .map_err(|_| format!("invalid i16 '{value}'"))
}

fn parse_i32(value: &str) -> Result<i32, String> {
    value
        .parse::<i32>()
        .map_err(|_| format!("invalid i32 '{value}'"))
}

fn parse_u16(value: &str) -> Result<u16, String> {
    parse_number(value)
}

fn parse_u32(value: &str) -> Result<u32, String> {
    parse_number(value)
}

fn parse_u8(value: &str) -> Result<u8, String> {
    parse_number(value)
}

fn parse_pair(value: &str) -> Result<MotorOutput, String> {
    let (left, right) = value
        .split_once(',')
        .ok_or_else(|| format!("expected left,right pair, got '{value}'"))?;
    Ok(MotorOutput::new(parse_i16(left)?, parse_i16(right)?))
}

fn parse_safe(value: &str) -> Result<Option<SafeStateReason>, String> {
    match value {
        "None" => Ok(None),
        "Boot" => Ok(Some(SafeStateReason::Boot)),
        "EmergencyStop" => Ok(Some(SafeStateReason::EmergencyStop)),
        "Fault" => Ok(Some(SafeStateReason::Fault)),
        "Panic" => Ok(Some(SafeStateReason::Panic)),
        "WatchdogExpiry" => Ok(Some(SafeStateReason::WatchdogExpiry)),
        "Reset" => Ok(Some(SafeStateReason::Reset)),
        "CommandTimeout" => Ok(Some(SafeStateReason::CommandTimeout)),
        other => Err(format!("unknown safe state '{other}'")),
    }
}

const CRC32_POLY: u32 = 0xEDB8_8320;

fn crc32_init() -> u32 {
    0xFFFF_FFFF
}

fn crc32_finish(state: u32) -> u32 {
    state ^ 0xFFFF_FFFF
}

fn crc32_update(mut state: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        state ^= u32::from(byte);
        for _ in 0..8 {
            if state & 1 != 0 {
                state = (state >> 1) ^ CRC32_POLY;
            } else {
                state >>= 1;
            }
        }
    }
    state
}

fn crc32_u8(state: u32, value: u8) -> u32 {
    crc32_update(state, &[value])
}

fn crc32_u16(state: u32, value: u16) -> u32 {
    crc32_update(state, &value.to_le_bytes())
}

fn crc32_u32(state: u32, value: u32) -> u32 {
    crc32_update(state, &value.to_le_bytes())
}

fn compute_header_checksum(
    header: &DumpHeader,
    freeze_reason: u8,
    settings: &ControlSettings,
) -> u32 {
    let mut crc = crc32_init();
    crc = crc32_u32(crc, header.magic);
    crc = crc32_u16(crc, header.version);
    crc = crc32_u16(crc, header.record_size);
    crc = crc32_u16(crc, header.capacity);
    crc = crc32_u8(crc, header.frozen);
    crc = crc32_u8(crc, freeze_reason);
    crc = crc32_u16(crc, header.head);
    crc = crc32_u16(crc, header.count);
    crc = crc32_u32(crc, header.next_sequence);
    crc = crc32_u32(crc, header.records_crc);
    crc = crc32_u32(crc, settings.target_distance_mm as u32);
    crc = crc32_u32(crc, settings.gain as u32);
    crc = crc32_u32(crc, settings.damping_gain as u32);
    crc = crc32_u32(crc, settings.balance_gain as u32);
    crc = crc32_u16(crc, settings.max_command as u16);
    crc = crc32_u32(crc, settings.command_timeout_ticks);
    crc32_finish(crc)
}

fn crc32_record(mut crc: u32, record: &BlackBoxRecord) -> u32 {
    crc = crc32_u32(crc, record.sequence);
    crc = crc32_u32(crc, record.tick);
    crc = crc32_u32(crc, record.left_position as u32);
    crc = crc32_u32(crc, record.left_delta as u32);
    crc = crc32_u32(crc, record.left_velocity as u32);
    crc = crc32_u32(crc, record.right_position as u32);
    crc = crc32_u32(crc, record.right_delta as u32);
    crc = crc32_u32(crc, record.right_velocity as u32);
    crc = crc32_u32(crc, record.distance_mm as u32);
    crc = crc32_u16(crc, record.flags);
    crc = crc32_u16(crc, record.command_left as u16);
    crc = crc32_u16(crc, record.command_right as u16);
    crc = crc32_u16(crc, record.output_left as u16);
    crc = crc32_u16(crc, record.output_right as u16);
    crc = crc32_u8(crc, record.safe_state);
    crc = crc32_u32(crc, record.pre_last_command_tick);
    crc = crc32_u8(crc, record.pre_safe_state);
    crc
}

fn compute_records_crc(records: &[BlackBoxRecord]) -> u32 {
    let mut crc = crc32_init();
    for record in records {
        crc = crc32_record(crc, record);
    }
    crc
}

fn parse_header(line: &str) -> Result<DumpHeader, String> {
    let mut magic = None;
    let mut version = None;
    let mut record_size = None;
    let mut capacity = None;
    let mut count = None;
    let mut head = None;
    let mut next_sequence = None;
    let mut frozen = None;
    let mut freeze_reason = None;
    let mut checksum = None;
    let mut records_crc = None;
    let mut memory_bytes = None;
    let mut header_bytes = None;
    let mut record_bytes = None;
    for token in line.split_whitespace().skip(1) {
        let (key, value) = token
            .split_once('=')
            .ok_or_else(|| format!("malformed header token '{token}'"))?;
        match key {
            "magic" => magic = Some(parse_u32(value)?),
            "version" => version = Some(parse_u16(value)?),
            "record_size" => record_size = Some(parse_u16(value)?),
            "capacity" => capacity = Some(parse_u16(value)?),
            "count" => count = Some(parse_u16(value)?),
            "head" => head = Some(parse_u16(value)?),
            "next_sequence" => next_sequence = Some(parse_u32(value)?),
            "frozen" => frozen = Some(parse_u8(value)?),
            "freeze_reason" => freeze_reason = Some(value.to_owned()),
            "checksum" => checksum = Some(parse_u32(value)?),
            "records_crc" => records_crc = Some(parse_u32(value)?),
            "memory_bytes" => memory_bytes = Some(parse_number(value)?),
            "header_bytes" => header_bytes = Some(parse_number(value)?),
            "record_bytes" => record_bytes = Some(parse_number(value)?),
            other => return Err(format!("unknown header field '{other}'")),
        }
    }
    Ok(DumpHeader {
        magic: magic.ok_or("missing header magic")?,
        version: version.ok_or("missing header version")?,
        record_size: record_size.ok_or("missing header record_size")?,
        capacity: capacity.ok_or("missing header capacity")?,
        count: count.ok_or("missing header count")?,
        head: head.ok_or("missing header head")?,
        next_sequence: next_sequence.ok_or("missing header next_sequence")?,
        frozen: frozen.ok_or("missing header frozen")?,
        freeze_reason: freeze_reason.ok_or("missing header freeze_reason")?,
        checksum: checksum.ok_or("missing header checksum")?,
        records_crc: records_crc.ok_or("missing header records_crc")?,
        memory_bytes: memory_bytes.ok_or("missing header memory_bytes")?,
        header_bytes: header_bytes.ok_or("missing header header_bytes")?,
        record_bytes: record_bytes.ok_or("missing header record_bytes")?,
    })
}

fn parse_settings(line: &str) -> Result<ControlSettings, String> {
    let mut settings = ControlSettings::default_settings();
    let mut seen_target = false;
    let mut seen_gain = false;
    let mut seen_damping = false;
    let mut seen_balance = false;
    let mut seen_max = false;
    let mut seen_timeout = false;
    for token in line.split_whitespace().skip(1) {
        let (key, value) = token
            .split_once('=')
            .ok_or_else(|| format!("malformed settings token '{token}'"))?;
        match key {
            "target_mm" => {
                settings.target_distance_mm = parse_i32(value)?;
                seen_target = true;
            }
            "gain" => {
                settings.gain = parse_i32(value)?;
                seen_gain = true;
            }
            "damping" => {
                settings.damping_gain = parse_i32(value)?;
                seen_damping = true;
            }
            "balance" => {
                settings.balance_gain = parse_i32(value)?;
                seen_balance = true;
            }
            "max_command" => {
                settings.max_command = parse_i16(value)?;
                seen_max = true;
            }
            "timeout" => {
                settings.command_timeout_ticks = parse_u32(value)?;
                seen_timeout = true;
            }
            other => return Err(format!("unknown settings field '{other}'")),
        }
    }
    if !(seen_target && seen_gain && seen_damping && seen_balance && seen_max && seen_timeout) {
        return Err("settings line is missing one or more fields".to_owned());
    }
    Ok(settings)
}

fn parse_record(line: &str) -> Result<BlackBoxRecord, String> {
    let mut record = BlackBoxRecord::zero();
    let mut arm = None;
    let mut cmd = None;
    let mut out = None;
    let mut safe = None;
    let mut pre_armed = None;
    let mut pre_safe = None;
    let mut pre_last_cmd = None;
    let mut seen_sequence = false;
    let mut seen_tick = false;
    let mut seen_left_position = false;
    let mut seen_left_delta = false;
    let mut seen_left_velocity = false;
    let mut seen_right_position = false;
    let mut seen_right_delta = false;
    let mut seen_right_velocity = false;
    let mut seen_distance = false;
    let mut seen_flags = false;
    for token in line.split_whitespace().skip(1) {
        let (key, value) = token
            .split_once('=')
            .ok_or_else(|| format!("malformed record token '{token}'"))?;
        match key {
            "index" => {
                let _ = parse_number::<usize>(value)?;
            }
            "seq" => {
                record.sequence = parse_u32(value)?;
                seen_sequence = true;
            }
            "tick" => {
                record.tick = parse_u32(value)?;
                seen_tick = true;
            }
            "lp" => {
                record.left_position = parse_i32(value)?;
                seen_left_position = true;
            }
            "ld" => {
                record.left_delta = parse_i32(value)?;
                seen_left_delta = true;
            }
            "lv" => {
                record.left_velocity = parse_i32(value)?;
                seen_left_velocity = true;
            }
            "rp" => {
                record.right_position = parse_i32(value)?;
                seen_right_position = true;
            }
            "rd" => {
                record.right_delta = parse_i32(value)?;
                seen_right_delta = true;
            }
            "rv" => {
                record.right_velocity = parse_i32(value)?;
                seen_right_velocity = true;
            }
            "dist" => {
                record.distance_mm = parse_i32(value)?;
                seen_distance = true;
            }
            "flags" => {
                record.flags = parse_u16(value)?;
                seen_flags = true;
            }
            "arm" => arm = Some(parse_u8(value)?),
            "cmd" => cmd = Some(parse_pair(value)?),
            "out" => out = Some(parse_pair(value)?),
            "safe" => safe = Some(parse_safe(value)?),
            "pre_armed" => pre_armed = Some(parse_u8(value)?),
            "pre_safe" => pre_safe = Some(parse_safe(value)?),
            "pre_last_cmd" => {
                pre_last_cmd = Some(if value == "None" {
                    None
                } else {
                    Some(parse_u32(value)?)
                });
            }
            other => return Err(format!("unknown record field '{other}'")),
        }
    }
    if !(seen_sequence
        && seen_tick
        && seen_left_position
        && seen_left_delta
        && seen_left_velocity
        && seen_right_position
        && seen_right_delta
        && seen_right_velocity
        && seen_distance
        && seen_flags)
    {
        return Err("record is missing one or more numeric fields".to_owned());
    }
    let cmd = cmd.ok_or("record missing cmd")?;
    let out = out.ok_or("record missing out")?;
    record.command_left = cmd.left;
    record.command_right = cmd.right;
    record.output_left = out.left;
    record.output_right = out.right;
    record.safe_state = safe
        .ok_or("record missing safe")?
        .map_or(NO_SAFE_STATE, SafeStateReason::as_u8);
    let arm = arm.ok_or("record missing arm")?;
    if (arm != 0) != record.arm_requested() {
        return Err("record arm field disagrees with flags".to_owned());
    }
    let pre_armed = pre_armed.ok_or("record missing pre_armed")?;
    if pre_armed > 1 {
        return Err("record pre_armed field is invalid".to_owned());
    }
    if (pre_armed != 0) != (record.flags & RECORD_FLAG_PRE_ARMED != 0) {
        return Err("record pre_armed field disagrees with flags".to_owned());
    }
    let pre_safe = pre_safe.ok_or("record missing pre_safe")?;
    let pre_last_cmd = pre_last_cmd.ok_or("record missing pre_last_cmd")?;
    if pre_last_cmd.is_some() != (record.flags & RECORD_FLAG_PRE_LAST_COMMAND != 0) {
        return Err("record pre_last_cmd field disagrees with flags".to_owned());
    }
    record.set_pre_armed(pre_armed != 0);
    record.set_pre_safe_state(pre_safe);
    record.set_pre_last_command_tick(pre_last_cmd);
    Ok(record)
}

fn parse_dump(text: &str) -> Result<Dump, String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let start = lines
        .iter()
        .position(|line| line.starts_with("BLACKBOX v"))
        .ok_or("no BLACKBOX dump found in input")?;
    let first = lines[start];
    if first != format!("BLACKBOX v{BLACKBOX_VERSION}") {
        return Err(format!("unsupported dump header '{first}'"));
    }
    let header_line = lines.get(start + 1).ok_or("missing header line")?;
    let settings_line = lines.get(start + 2).ok_or("missing settings line")?;
    let header = parse_header(header_line)?;
    let settings = parse_settings(settings_line)?;
    let mut records = Vec::new();
    let mut saw_end = false;
    for line in &lines[start + 3..] {
        if *line == "BLACKBOX END" {
            saw_end = true;
            break;
        }
        if line.is_empty() {
            continue;
        }
        if line.starts_with("record ") {
            records.push(parse_record(line)?);
        } else {
            return Err(format!("unexpected dump line '{line}'"));
        }
    }
    if !saw_end {
        return Err("dump is missing BLACKBOX END".to_owned());
    }
    if header.version != BLACKBOX_VERSION {
        return Err(format!("unsupported dump version {}", header.version));
    }
    if header.magic != BLACKBOX_MAGIC {
        return Err(format!("invalid header magic 0x{:08X}", header.magic));
    }
    if usize::from(header.count) != records.len() {
        return Err(format!(
            "header count {} does not match {} records",
            header.count,
            records.len()
        ));
    }
    if header.count > header.capacity || header.capacity == 0 {
        return Err("header count/capacity is invalid".to_owned());
    }
    if header.head >= header.capacity {
        return Err("header head is outside the ring capacity".to_owned());
    }
    if header.count < header.capacity && header.head != header.count {
        return Err("header head/count geometry is invalid".to_owned());
    }
    if header.frozen > 1 {
        return Err("header frozen flag is invalid".to_owned());
    }
    if usize::from(header.record_size) != header.record_bytes
        || header.record_bytes != RECORD_RAM_BYTES
        || std::mem::size_of::<BlackBoxRecord>() != RECORD_RAM_BYTES
    {
        return Err("header record_size/record_bytes is invalid".to_owned());
    }
    if header.header_bytes != HEADER_RAM_BYTES
        || header.memory_bytes
            != header.header_bytes + usize::from(header.capacity) * header.record_bytes
    {
        return Err("header memory_bytes/header_bytes is invalid".to_owned());
    }
    let freeze_reason = BlackBoxFreezeReason::from_name(&header.freeze_reason)
        .ok_or_else(|| format!("unknown freeze reason '{}'", header.freeze_reason))?;
    if (header.frozen != 0) != (freeze_reason != BlackBoxFreezeReason::None) {
        return Err("header frozen flag disagrees with freeze_reason".to_owned());
    }
    let computed_header = compute_header_checksum(&header, freeze_reason.as_u8(), &settings);
    if computed_header != header.checksum {
        return Err(format!(
            "header checksum mismatch: computed 0x{:08X}, dump 0x{:08X}",
            computed_header, header.checksum
        ));
    }
    let computed_records = compute_records_crc(&records);
    if computed_records != header.records_crc {
        return Err(format!(
            "records checksum mismatch: computed 0x{:08X}, dump 0x{:08X}",
            computed_records, header.records_crc
        ));
    }
    Ok(Dump {
        header,
        settings,
        records,
    })
}

fn safe_name(safe: Option<SafeStateReason>) -> &'static str {
    safe.map_or("None", SafeStateReason::name)
}

fn print_timeline(dump: &Dump) {
    println!("timeline:");
    for (index, record) in dump.records.iter().enumerate() {
        let cmd = record.command();
        let out = record.output();
        println!(
            "  #{:02} seq={} tick={} dist={} valid={} estop={} fault={} arm={} cmd=({}, {}) out=({}, {}) safe={}",
            index,
            record.sequence,
            record.tick,
            record.distance_mm,
            record.distance_valid(),
            record.emergency_stop(),
            record.fault_requested(),
            record.arm_requested(),
            cmd.left,
            cmd.right,
            out.left,
            out.right,
            safe_name(record.safe_state())
        );
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Overrides {
    target_mm: Option<i32>,
    gain: Option<i32>,
    damping: Option<i32>,
    balance: Option<i32>,
    max_command: Option<i16>,
    timeout: Option<u32>,
}

impl Overrides {
    fn is_empty(&self) -> bool {
        self.target_mm.is_none()
            && self.gain.is_none()
            && self.damping.is_none()
            && self.balance.is_none()
            && self.max_command.is_none()
            && self.timeout.is_none()
    }

    fn apply(&self, recorded: ControlSettings) -> (ControlSettings, Vec<String>) {
        let mut settings = recorded;
        let mut changes = Vec::new();
        if let Some(value) = self.target_mm {
            changes.push(format!(
                "target_mm {} -> {}",
                settings.target_distance_mm, value
            ));
            settings.target_distance_mm = value;
        }
        if let Some(value) = self.gain {
            changes.push(format!("gain {} -> {}", settings.gain, value));
            settings.gain = value;
        }
        if let Some(value) = self.damping {
            changes.push(format!("damping {} -> {}", settings.damping_gain, value));
            settings.damping_gain = value;
        }
        if let Some(value) = self.balance {
            changes.push(format!("balance {} -> {}", settings.balance_gain, value));
            settings.balance_gain = value;
        }
        if let Some(value) = self.max_command {
            changes.push(format!("max_command {} -> {}", settings.max_command, value));
            settings.max_command = value;
        }
        if let Some(value) = self.timeout {
            changes.push(format!(
                "timeout {} -> {}",
                settings.command_timeout_ticks, value
            ));
            settings.command_timeout_ticks = value;
        }
        (settings, changes)
    }
}

struct Options {
    path: String,
    overrides: Overrides,
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut path = None;
    let mut overrides = Overrides::default();
    let mut index = 0usize;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--gain" | "--damping" | "--balance" | "--target-mm" | "--max-command"
            | "--timeout" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| format!("missing value for {arg}"))?;
                match arg {
                    "--gain" => overrides.gain = Some(parse_i32(value)?),
                    "--damping" => overrides.damping = Some(parse_i32(value)?),
                    "--balance" => overrides.balance = Some(parse_i32(value)?),
                    "--target-mm" => overrides.target_mm = Some(parse_i32(value)?),
                    "--max-command" => overrides.max_command = Some(parse_i16(value)?),
                    "--timeout" => overrides.timeout = Some(parse_u32(value)?),
                    _ => unreachable!(),
                }
            }
            _ if arg.starts_with("--") => return Err(format!("unknown option '{arg}'\n{USAGE}")),
            _ => {
                if path.is_some() {
                    return Err(format!("unexpected extra argument '{arg}'\n{USAGE}"));
                }
                path = Some(arg.to_owned());
            }
        }
        index += 1;
    }
    let path = path.ok_or_else(|| USAGE.to_owned())?;
    Ok(Options { path, overrides })
}

fn print_what_if(dump: &Dump, overrides: &Overrides) {
    let (settings, changes) = overrides.apply(dump.settings);
    println!(
        "what-if settings: target_mm={} gain={} damping={} balance={} max_command={} timeout={}",
        settings.target_distance_mm,
        settings.gain,
        settings.damping_gain,
        settings.balance_gain,
        settings.max_command,
        settings.command_timeout_ticks
    );
    println!("what-if changes: {}", changes.join(", "));
    let report = replay_records(&dump.records, settings);
    println!(
        "what-if replay: records={} matched={} first_difference={}",
        report.total,
        report.matched,
        report.first_difference.is_some()
    );
    if let Some(difference) = report.first_difference {
        println!(
            "what-if first difference: index={} seq={} tick={} recorded_cmd=({}, {}) recorded_out=({}, {}) recorded_safe={} replayed_cmd=({}, {}) replayed_out=({}, {}) replayed_safe={}",
            difference.index,
            difference.sequence,
            difference.tick,
            difference.recorded.command.left,
            difference.recorded.command.right,
            difference.recorded.output.left,
            difference.recorded.output.right,
            safe_name(difference.recorded.safe_state),
            difference.replayed.command.left,
            difference.replayed.command.right,
            difference.replayed.output.left,
            difference.replayed.output.right,
            safe_name(difference.replayed.safe_state)
        );
    } else {
        println!("what-if: no decision differs from the recording");
    }
    println!(
        "what-if note: replay uses the recorded sensor inputs only. Changing the motor outputs would change the robot's later motion, so decisions after the first difference are not a prediction of how the robot would then have moved."
    );
}

fn print_report(dump: &Dump) {
    println!("NANO-RX black box replay");
    println!(
        "header: magic=0x{:08X} version={} record_size={} capacity={} count={} head={} next_sequence={} frozen={} reason={} checksum=0x{:08X} records_crc=0x{:08X}",
        dump.header.magic,
        dump.header.version,
        dump.header.record_size,
        dump.header.capacity,
        dump.header.count,
        dump.header.head,
        dump.header.next_sequence,
        dump.header.frozen,
        dump.header.freeze_reason,
        dump.header.checksum,
        dump.header.records_crc
    );
    println!(
        "recorder RAM: total={} bytes header={} record={} bytes ({} records max)",
        dump.header.memory_bytes,
        dump.header.header_bytes,
        dump.header.record_bytes,
        dump.header.capacity
    );
    println!(
        "settings: target_mm={} gain={} damping={} balance={} max_command={} timeout={}",
        dump.settings.target_distance_mm,
        dump.settings.gain,
        dump.settings.damping_gain,
        dump.settings.balance_gain,
        dump.settings.max_command,
        dump.settings.command_timeout_ticks
    );
    print_timeline(dump);
    let report = replay_records(&dump.records, dump.settings);
    println!(
        "replay: records={} matched={} outputs_match={}",
        report.total,
        report.matched,
        report.outputs_match()
    );
    if let Some(difference) = report.first_difference {
        println!(
            "first difference: index={} seq={} tick={} recorded_cmd=({}, {}) recorded_out=({}, {}) recorded_safe={} replayed_cmd=({}, {}) replayed_out=({}, {}) replayed_safe={}",
            difference.index,
            difference.sequence,
            difference.tick,
            difference.recorded.command.left,
            difference.recorded.command.right,
            difference.recorded.output.left,
            difference.recorded.output.right,
            safe_name(difference.recorded.safe_state),
            difference.replayed.command.left,
            difference.replayed.command.right,
            difference.replayed.output.left,
            difference.replayed.output.right,
            safe_name(difference.replayed.safe_state)
        );
    }
}

fn run(args: &[String]) -> Result<bool, String> {
    let options = parse_options(args)?;
    let text = fs::read_to_string(&options.path)
        .map_err(|error| format!("cannot read '{}': {error}", options.path))?;
    let dump = parse_dump(&text)?;
    print_report(&dump);
    let report = replay_records(&dump.records, dump.settings);
    if !options.overrides.is_empty() {
        print_what_if(&dump, &options.overrides);
    }
    Ok(report.outputs_match())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("nano-replay: {error}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::blackbox::BlackBox;
    use kernel::robot::{ControlSettings, RobotController, RobotInputs, SimulatedTwoWheelRobot};

    fn sample_dump_with(mut alter: impl FnMut(&mut BlackBoxRecord)) -> String {
        let settings = ControlSettings::default_settings();
        let mut blackbox = BlackBox::<16>::new(settings);
        let mut robot = SimulatedTwoWheelRobot::new(800);
        let mut controller = RobotController::new(settings);
        let mut tick = 0u32;
        for index in 0..5 {
            let arm = index == 0;
            if arm {
                assert!(controller.arm(tick));
            }
            let pre_state = controller.safety_snapshot();
            let inputs = RobotInputs::from_sensors(tick, robot.sensors());
            let decision = controller.step(&inputs);
            let mut record = BlackBoxRecord::from_decision(&inputs, &decision);
            record.set_arm_requested(arm);
            record.set_pre_step_state(pre_state);
            if index == 0 {
                alter(&mut record);
            }
            blackbox.push(record).unwrap();
            robot.apply_outputs(decision.output);
            robot.step();
            tick += 5;
        }
        blackbox.freeze(kernel::blackbox::BlackBoxFreezeReason::Manual);
        let mut text = String::new();
        blackbox.write_dump(&mut text).unwrap();
        text
    }

    fn sample_dump() -> String {
        sample_dump_with(|_| {})
    }

    #[test]
    fn parses_dump_and_replays_exact_outputs() {
        let dump = parse_dump(&sample_dump()).unwrap();
        assert_eq!(dump.header.count, 5);
        assert_eq!(dump.records.len(), 5);
        assert_eq!(dump.settings, ControlSettings::default_settings());
        let report = replay_records(&dump.records, dump.settings);
        assert!(report.outputs_match());
        assert_eq!(report.matched, 5);
        assert_eq!(dump.header.freeze_reason, "Manual");
    }

    #[test]
    fn detects_recorded_output_mismatch_in_a_checksum_valid_dump() {
        let text = sample_dump_with(|record| {
            record.output_left = record.output_left.wrapping_add(1);
        });
        let dump = parse_dump(&text).unwrap();
        let report = replay_records(&dump.records, dump.settings);
        assert!(!report.outputs_match());
        let difference = report.first_difference.unwrap();
        assert_eq!(difference.index, 0);
        assert_eq!(difference.recorded.output.left, 601);
        assert_eq!(difference.replayed.output.left, 600);
    }

    #[test]
    fn rejects_altered_dumps_via_header_and_record_checksums() {
        let text = sample_dump();
        let altered_record = text.replacen("out=600,600", "out=601,600", 1);
        assert_ne!(text, altered_record);
        let error = parse_dump(&altered_record).unwrap_err();
        assert!(error.contains("checksum"), "unexpected error: {error}");

        let altered_header = text.replacen("gain=2", "gain=3", 1);
        assert_ne!(text, altered_header);
        let error = parse_dump(&altered_header).unwrap_err();
        assert!(
            error.contains("header checksum"),
            "unexpected error: {error}"
        );

        let altered_reason = text.replacen("freeze_reason=Manual", "freeze_reason=Fault", 1);
        assert_ne!(text, altered_reason);
        assert!(parse_dump(&altered_reason).is_err());

        let altered_checksum = text.replacen("checksum=0x", "checksum=0x1", 1);
        assert_ne!(text, altered_checksum);
        assert!(parse_dump(&altered_checksum).is_err());

        let altered_records_crc = text.replacen("records_crc=0x", "records_crc=0x1", 1);
        assert_ne!(text, altered_records_crc);
        assert!(parse_dump(&altered_records_crc).is_err());

        let altered_pre_state = text.replacen("pre_armed=1", "pre_armed=0", 1);
        assert_ne!(text, altered_pre_state);
        assert!(parse_dump(&altered_pre_state).is_err());
    }

    #[test]
    fn rejects_truncated_or_inconsistent_dumps() {
        let text = sample_dump();
        assert!(parse_dump(&text.replacen("BLACKBOX END", "", 1)).is_err());
        assert!(parse_dump(&text.replacen("count=5", "count=4", 1)).is_err());
        assert!(parse_dump("").is_err());
    }

    #[test]
    fn accepts_a_full_terminal_transcript_containing_a_dump() {
        let dump = sample_dump().replace('\n', "\r\n");
        let transcript = format!(
            "NANO-RX 1.2.0 (2026) - Ankit Bir Gurung\r\n\
             Platform: MPS2 AN386\r\n\
             Boot self-tests: 12 passed, 0 failed (8 kernel + 4 platform)\r\n\
             NANO-RX READY\r\n\
             nano-rx> blackbox\r\n\
             blackbox\r\n\
             {dump}\
             nano-rx> shutdown\r\n\
             Shutting down...\r\n"
        );
        let parsed = parse_dump(&transcript).unwrap();
        assert_eq!(parsed.header.count, 5);
        let report = replay_records(&parsed.records, parsed.settings);
        assert!(report.outputs_match());
        assert_eq!(report.matched, 5);

        let demo_transcript = format!(
            "Blackbox demo: injecting sensor failure\r\n\
             [PANIC] blackbox demo crash after sensor failure\r\n\
             NANO-RX READY\r\n\
             BLACKBOX DEMO DUMP BEGIN\r\n\
             {dump}\
             BLACKBOX DEMO DUMP END\r\n\
             nano-rx> "
        );
        let parsed = parse_dump(&demo_transcript).unwrap();
        assert_eq!(parsed.records.len(), 5);
    }

    #[test]
    fn rejects_an_altered_dump_embedded_in_a_transcript() {
        let dump = sample_dump()
            .replace('\n', "\r\n")
            .replacen("out=600,600", "out=601,600", 1);
        let transcript =
            format!("banner\r\nBLACKBOX DEMO DUMP BEGIN\r\n{dump}BLACKBOX DEMO DUMP END\r\n");
        assert!(parse_dump(&transcript).is_err());
    }

    #[test]
    fn parses_what_if_overrides_and_reports_first_difference() {
        let args: Vec<String> = [
            "dump.txt",
            "--gain",
            "3",
            "--timeout",
            "5",
            "--max-command",
            "400",
        ]
        .iter()
        .map(|value| (*value).to_owned())
        .collect();
        let options = parse_options(&args).unwrap();
        assert_eq!(options.path, "dump.txt");
        assert!(!options.overrides.is_empty());
        assert_eq!(options.overrides.gain, Some(3));
        assert_eq!(options.overrides.timeout, Some(5));
        assert_eq!(options.overrides.max_command, Some(400));

        let dump = parse_dump(&sample_dump()).unwrap();
        let (settings, changes) = options.overrides.apply(dump.settings);
        assert_eq!(settings.gain, 3);
        assert_eq!(settings.command_timeout_ticks, 5);
        assert_eq!(settings.max_command, 400);
        assert_eq!(changes.len(), 3);
        let report = replay_records(&dump.records, settings);
        let difference = report.first_difference.unwrap();
        assert_eq!(difference.index, 0);
        assert_ne!(difference.recorded.output, difference.replayed.output);

        assert!(parse_options(&["dump.txt".to_owned(), "--bogus".to_owned()]).is_err());
        assert!(parse_options(&[]).is_err());
    }
}
