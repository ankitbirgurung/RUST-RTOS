//! Fixed-size, checksummed robot black box with reset survival.
//!
//! [`BlackBox`] stores a fixed-capacity ring of [`BlackBoxRecord`] entries
//! containing ticks, sensor inputs, controller commands, motor outputs, and the
//! safe-state reason. The recorder has no heap and no `unsafe` code. Its
//! header and active records are protected by two CRC-32 checksums; a valid
//! buffer is preserved across a reset when the firmware places it in the
//! `.uninit` RAM section and calls [`BlackBox::init`] again on the next boot.
//! Calling [`BlackBox::freeze`] latches a failure reason and rejects further
//! pushes so the evidence leading to the failure remains intact.
//!
//! The checksum work is incremental while the ring is filling and is
//! recomputed over the active records only when a full ring overwrites its
//! oldest entry. Exact RAM and CPU work accounting is exposed through
//! [`BlackBox::memory_bytes`], [`BlackBox::record_bytes`],
//! [`BlackBox::header_bytes`], and the `*_CRC_BYTES` constants.

use core::fmt;
use core::mem::size_of;

use crate::robot::{ControlDecision, ControlSettings, DistanceReading, MotorOutput, RobotInputs};
use crate::safety::{SafeStateReason, SafeStateSnapshot};
use crate::time::Tick;

/// Magic number identifying an initialized black box (`BBX1` in little-endian
/// byte order).
pub const BLACKBOX_MAGIC: u32 = 0x3158_4242;
/// Format version for the black-box header and record encoding.
pub const BLACKBOX_VERSION: u16 = 2;
/// Marker stored in a record when no safe state is active.
pub const NO_SAFE_STATE: u8 = 0xFF;

/// Record flag: the distance reading was valid for this sample.
pub const RECORD_FLAG_DISTANCE_VALID: u16 = 1 << 0;
/// Record flag: an emergency-stop request was present.
pub const RECORD_FLAG_EMERGENCY_STOP: u16 = 1 << 1;
/// Record flag: an external fault request was present.
pub const RECORD_FLAG_FAULT_REQUEST: u16 = 1 << 2;
/// Record flag: the distance sensor reported a fault.
pub const RECORD_FLAG_SENSOR_FAULT: u16 = 1 << 3;
/// Record flag: the controller was armed immediately before this step.
pub const RECORD_FLAG_ARM_REQUEST: u16 = 1 << 4;
/// Record flag: the controller was armed immediately before this step
/// (captured in the pre-step safety state).
pub const RECORD_FLAG_PRE_ARMED: u16 = 1 << 5;
/// Record flag: the pre-step safety state includes a last command tick.
pub const RECORD_FLAG_PRE_LAST_COMMAND: u16 = 1 << 6;

/// Serialized bytes in one header (excluding the checksum field itself).
pub const HEADER_CRC_BYTES: usize = 46;
/// Serialized bytes in one record.
pub const RECORD_CRC_BYTES: usize = 52;
/// Static RAM size of the black-box header in bytes.
pub const HEADER_RAM_BYTES: usize = 52;
/// Static RAM size of one black-box record in bytes.
pub const RECORD_RAM_BYTES: usize = 52;

/// Errors returned by black-box operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlackBoxError {
    /// The header magic does not match [`BLACKBOX_MAGIC`].
    InvalidMagic,
    /// The header format version is not [`BLACKBOX_VERSION`].
    UnsupportedVersion,
    /// The capacity, record size, head, or count is inconsistent.
    InvalidGeometry,
    /// The active-record CRC does not match the header.
    CorruptRecords,
    /// The header CRC does not match the header fields.
    CorruptHeader,
    /// The recorder is frozen and rejects new records.
    Frozen,
}

impl fmt::Display for BlackBoxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => f.write_str("invalid magic"),
            Self::UnsupportedVersion => f.write_str("unsupported version"),
            Self::InvalidGeometry => f.write_str("invalid geometry"),
            Self::CorruptRecords => f.write_str("corrupt records"),
            Self::CorruptHeader => f.write_str("corrupt header"),
            Self::Frozen => f.write_str("frozen"),
        }
    }
}

/// Reason the black box was frozen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BlackBoxFreezeReason {
    /// No freeze reason recorded.
    None = 0,
    /// Emergency stop was latched.
    EmergencyStop = 1,
    /// A fault or fatal CPU exception occurred.
    Fault = 2,
    /// The system panicked.
    Panic = 3,
    /// A critical-task watchdog deadline expired.
    WatchdogExpiry = 4,
    /// A system reset was requested.
    Reset = 5,
    /// No fresh command arrived before the command timeout.
    CommandTimeout = 6,
    /// The distance sensor failed.
    SensorFailure = 7,
    /// The demo injected a crash/failure condition.
    Crash = 8,
    /// An operator or test froze the recorder manually.
    Manual = 9,
}

impl BlackBoxFreezeReason {
    /// Returns the numeric encoding used in the header.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a numeric reason. Unknown values map to [`Self::Crash`] so a
    /// corrupt header cannot hide a failure.
    pub const fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::None,
            1 => Self::EmergencyStop,
            2 => Self::Fault,
            3 => Self::Panic,
            4 => Self::WatchdogExpiry,
            5 => Self::Reset,
            6 => Self::CommandTimeout,
            7 => Self::SensorFailure,
            8 => Self::Crash,
            9 => Self::Manual,
            _ => Self::Crash,
        }
    }

    /// Maps a safe-state reason to a freeze reason, if it represents a failure.
    ///
    /// Boot and reset are normal safe states, not failures, so they do not
    /// freeze the recorder. The motors remain gated by the safe-state latch.
    pub const fn from_safe_state(reason: SafeStateReason) -> Option<Self> {
        match reason {
            SafeStateReason::Boot | SafeStateReason::Reset => None,
            SafeStateReason::EmergencyStop => Some(Self::EmergencyStop),
            SafeStateReason::Fault => Some(Self::Fault),
            SafeStateReason::Panic => Some(Self::Panic),
            SafeStateReason::WatchdogExpiry => Some(Self::WatchdogExpiry),
            SafeStateReason::CommandTimeout => Some(Self::CommandTimeout),
        }
    }

    /// Decodes a freeze reason from its stable dump name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "None" => Some(Self::None),
            "EmergencyStop" => Some(Self::EmergencyStop),
            "Fault" => Some(Self::Fault),
            "Panic" => Some(Self::Panic),
            "WatchdogExpiry" => Some(Self::WatchdogExpiry),
            "Reset" => Some(Self::Reset),
            "CommandTimeout" => Some(Self::CommandTimeout),
            "SensorFailure" => Some(Self::SensorFailure),
            "Crash" => Some(Self::Crash),
            "Manual" => Some(Self::Manual),
            _ => None,
        }
    }

    /// Returns a short stable name for dumps and the replay tool.
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::EmergencyStop => "EmergencyStop",
            Self::Fault => "Fault",
            Self::Panic => "Panic",
            Self::WatchdogExpiry => "WatchdogExpiry",
            Self::Reset => "Reset",
            Self::CommandTimeout => "CommandTimeout",
            Self::SensorFailure => "SensorFailure",
            Self::Crash => "Crash",
            Self::Manual => "Manual",
        }
    }
}

/// One recorded control step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlackBoxRecord {
    /// Monotonic record sequence number assigned by [`BlackBox::push`].
    pub sequence: u32,
    /// Kernel tick of the control step.
    pub tick: Tick,
    /// Left encoder position in counts.
    pub left_position: i32,
    /// Left encoder delta in counts.
    pub left_delta: i32,
    /// Left encoder velocity in counts/tick.
    pub left_velocity: i32,
    /// Right encoder position in counts.
    pub right_position: i32,
    /// Right encoder delta in counts.
    pub right_delta: i32,
    /// Right encoder velocity in counts/tick.
    pub right_velocity: i32,
    /// Distance-sensor measurement in millimetres.
    pub distance_mm: i32,
    /// Input flags (`RECORD_FLAG_*`).
    pub flags: u16,
    /// Controller command for the left wheel.
    pub command_left: i16,
    /// Controller command for the right wheel.
    pub command_right: i16,
    /// Motor driver output for the left wheel.
    pub output_left: i16,
    /// Motor driver output for the right wheel.
    pub output_right: i16,
    /// Active safe-state reason after this step, or [`NO_SAFE_STATE`].
    pub safe_state: u8,
    /// Safe-state reason immediately before this step, or [`NO_SAFE_STATE`].
    pub pre_safe_state: u8,
    /// Last accepted command tick immediately before this step.
    ///
    /// Only meaningful when [`RECORD_FLAG_PRE_LAST_COMMAND`] is set.
    pub pre_last_command_tick: u32,
}

impl BlackBoxRecord {
    /// Creates an all-zero record (used for fixed-array initialization).
    pub const fn zero() -> Self {
        Self {
            sequence: 0,
            tick: 0,
            left_position: 0,
            left_delta: 0,
            left_velocity: 0,
            right_position: 0,
            right_delta: 0,
            right_velocity: 0,
            distance_mm: 0,
            flags: 0,
            command_left: 0,
            command_right: 0,
            output_left: 0,
            output_right: 0,
            safe_state: NO_SAFE_STATE,
            pre_safe_state: NO_SAFE_STATE,
            pre_last_command_tick: 0,
        }
    }

    /// Builds a record from one controller step's inputs and decision.
    ///
    /// The sequence number is assigned by [`BlackBox::push`].
    pub fn from_decision(inputs: &RobotInputs, decision: &ControlDecision) -> Self {
        let mut flags = 0u16;
        if inputs.distance.valid {
            flags |= RECORD_FLAG_DISTANCE_VALID;
        } else {
            flags |= RECORD_FLAG_SENSOR_FAULT;
        }
        if inputs.emergency_stop {
            flags |= RECORD_FLAG_EMERGENCY_STOP;
        }
        if inputs.fault {
            flags |= RECORD_FLAG_FAULT_REQUEST;
        }
        Self {
            sequence: 0,
            tick: inputs.tick,
            left_position: inputs.left_encoder.position_counts,
            left_delta: inputs.left_encoder.delta_counts,
            left_velocity: inputs.left_encoder.velocity_counts_per_tick,
            right_position: inputs.right_encoder.position_counts,
            right_delta: inputs.right_encoder.delta_counts,
            right_velocity: inputs.right_encoder.velocity_counts_per_tick,
            distance_mm: inputs.distance.distance_mm,
            flags,
            command_left: decision.command.left,
            command_right: decision.command.right,
            output_left: decision.output.left,
            output_right: decision.output.right,
            safe_state: decision
                .safe_state
                .map_or(NO_SAFE_STATE, SafeStateReason::as_u8),
            pre_safe_state: NO_SAFE_STATE,
            pre_last_command_tick: 0,
        }
    }

    /// Reconstructs the controller inputs recorded in this record.
    pub fn to_inputs(&self) -> RobotInputs {
        RobotInputs {
            tick: self.tick,
            left_encoder: crate::motor::EncoderSample {
                position_counts: self.left_position,
                delta_counts: self.left_delta,
                velocity_counts_per_tick: self.left_velocity,
            },
            right_encoder: crate::motor::EncoderSample {
                position_counts: self.right_position,
                delta_counts: self.right_delta,
                velocity_counts_per_tick: self.right_velocity,
            },
            distance: DistanceReading {
                distance_mm: self.distance_mm,
                valid: self.flags & RECORD_FLAG_DISTANCE_VALID != 0,
            },
            emergency_stop: self.flags & RECORD_FLAG_EMERGENCY_STOP != 0,
            fault: self.flags & RECORD_FLAG_FAULT_REQUEST != 0,
        }
    }

    /// Reconstructs the recorded controller command.
    pub const fn command(&self) -> MotorOutput {
        MotorOutput::new(self.command_left, self.command_right)
    }

    /// Reconstructs the recorded motor driver output.
    pub const fn output(&self) -> MotorOutput {
        MotorOutput::new(self.output_left, self.output_right)
    }

    /// Returns the recorded safe-state reason, or `None` while active.
    pub const fn safe_state(&self) -> Option<SafeStateReason> {
        if self.safe_state == NO_SAFE_STATE {
            None
        } else {
            Some(SafeStateReason::from_u8(self.safe_state))
        }
    }

    /// Returns whether the recorded distance reading was valid.
    pub const fn distance_valid(&self) -> bool {
        self.flags & RECORD_FLAG_DISTANCE_VALID != 0
    }

    /// Returns whether an emergency stop was requested.
    pub const fn emergency_stop(&self) -> bool {
        self.flags & RECORD_FLAG_EMERGENCY_STOP != 0
    }

    /// Returns whether an external fault was requested.
    pub const fn fault_requested(&self) -> bool {
        self.flags & RECORD_FLAG_FAULT_REQUEST != 0
    }

    /// Returns whether the distance sensor reported a fault.
    pub const fn sensor_fault(&self) -> bool {
        self.flags & RECORD_FLAG_SENSOR_FAULT != 0
    }

    /// Marks whether the controller was armed immediately before this step.
    pub fn set_arm_requested(&mut self, requested: bool) {
        if requested {
            self.flags |= RECORD_FLAG_ARM_REQUEST;
        } else {
            self.flags &= !RECORD_FLAG_ARM_REQUEST;
        }
    }

    /// Returns whether the controller was armed immediately before this step.
    pub const fn arm_requested(&self) -> bool {
        self.flags & RECORD_FLAG_ARM_REQUEST != 0
    }

    /// Stores the complete controller safety state seen before this step.
    pub fn set_pre_step_state(&mut self, state: SafeStateSnapshot) {
        self.set_pre_armed(state.armed);
        self.set_pre_safe_state(state.reason);
        self.set_pre_last_command_tick(state.last_command_tick);
    }

    /// Returns the controller safety state seen before this step.
    pub const fn pre_step_state(&self) -> SafeStateSnapshot {
        SafeStateSnapshot {
            reason: self.pre_safe_state(),
            armed: self.pre_armed(),
            last_command_tick: self.pre_last_command_tick(),
        }
    }

    /// Stores whether the controller was armed immediately before this step.
    pub fn set_pre_armed(&mut self, armed: bool) {
        if armed {
            self.flags |= RECORD_FLAG_PRE_ARMED;
        } else {
            self.flags &= !RECORD_FLAG_PRE_ARMED;
        }
    }

    /// Returns whether the controller was armed immediately before this step.
    pub const fn pre_armed(&self) -> bool {
        self.flags & RECORD_FLAG_PRE_ARMED != 0
    }

    /// Stores the safe-state reason active immediately before this step.
    pub fn set_pre_safe_state(&mut self, reason: Option<SafeStateReason>) {
        self.pre_safe_state = reason.map_or(NO_SAFE_STATE, SafeStateReason::as_u8);
    }

    /// Returns the safe-state reason active immediately before this step.
    pub const fn pre_safe_state(&self) -> Option<SafeStateReason> {
        if self.pre_safe_state == NO_SAFE_STATE {
            None
        } else {
            Some(SafeStateReason::from_u8(self.pre_safe_state))
        }
    }

    /// Stores the last accepted command tick seen before this step.
    pub fn set_pre_last_command_tick(&mut self, tick: Option<Tick>) {
        match tick {
            Some(tick) => {
                self.flags |= RECORD_FLAG_PRE_LAST_COMMAND;
                self.pre_last_command_tick = tick;
            }
            None => {
                self.flags &= !RECORD_FLAG_PRE_LAST_COMMAND;
                self.pre_last_command_tick = 0;
            }
        }
    }

    /// Returns the last accepted command tick seen before this step.
    pub const fn pre_last_command_tick(&self) -> Option<Tick> {
        if self.flags & RECORD_FLAG_PRE_LAST_COMMAND != 0 {
            Some(self.pre_last_command_tick)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlackBoxHeader {
    magic: u32,
    version: u16,
    record_size: u16,
    capacity: u16,
    frozen: u8,
    freeze_reason: u8,
    head: u16,
    count: u16,
    next_sequence: u32,
    records_crc: u32,
    checksum: u32,
    settings: ControlSettings,
}

impl BlackBoxHeader {
    const fn zero(settings: ControlSettings) -> Self {
        Self {
            magic: 0,
            version: 0,
            record_size: 0,
            capacity: 0,
            frozen: 0,
            freeze_reason: BlackBoxFreezeReason::None as u8,
            head: 0,
            count: 0,
            next_sequence: 0,
            records_crc: 0,
            checksum: 0,
            settings,
        }
    }
}

/// Fixed-capacity ring buffer of recorded robot control steps.
///
/// The type is safe to place in a firmware `.uninit` static: [`init`](Self::init)
/// preserves a valid existing buffer (including its frozen state and records)
/// across a reset and clears anything that fails magic, geometry, or checksum
/// validation.
#[repr(C)]
pub struct BlackBox<const N: usize> {
    header: BlackBoxHeader,
    records: [BlackBoxRecord; N],
}

impl<const N: usize> BlackBox<N> {
    /// Creates an uninitialized black box for a static `.uninit` initializer.
    ///
    /// Call [`init`](Self::init) before recording or reading.
    pub const fn uninit() -> Self {
        Self {
            header: BlackBoxHeader::zero(ControlSettings::default_settings()),
            records: [BlackBoxRecord::zero(); N],
        }
    }

    /// Creates an initialized empty black box.
    pub fn new(settings: ControlSettings) -> Self {
        let mut blackbox = Self::uninit();
        blackbox.clear(settings);
        blackbox
    }

    /// Restores a valid persistent buffer or initializes an empty one.
    ///
    /// A buffer whose magic, version, geometry, and checksums are valid is kept
    /// intact, which is how the black box survives a system reset. Anything
    /// else (including first-boot `.uninit` RAM) is cleared with `settings`.
    pub fn init(&mut self, settings: ControlSettings) {
        if self.verify().is_ok() {
            return;
        }
        self.clear(settings);
    }

    /// Clears all records, latches, and header state and records `settings`.
    ///
    /// This is the recovery path for an operator who has captured a failure
    /// record: the cleared recorder is unfrozen and accepts new records again.
    pub fn clear(&mut self, settings: ControlSettings) {
        self.header = BlackBoxHeader::zero(settings);
        self.header.magic = BLACKBOX_MAGIC;
        self.header.version = BLACKBOX_VERSION;
        self.header.record_size = size_of::<BlackBoxRecord>() as u16;
        self.header.capacity = N as u16;
        self.header.records_crc = crc32_init();
        for record in &mut self.records {
            *record = BlackBoxRecord::zero();
        }
        self.refresh_header_checksum();
    }

    /// Appends one record to the ring, overwriting the oldest when full.
    ///
    /// Returns the assigned sequence number. A frozen recorder rejects pushes
    /// with [`BlackBoxError::Frozen`] without modifying any record.
    pub fn push(&mut self, mut record: BlackBoxRecord) -> Result<u32, BlackBoxError> {
        if N == 0 || self.header.magic != BLACKBOX_MAGIC {
            return Err(BlackBoxError::InvalidGeometry);
        }
        if self.header.frozen != 0 {
            return Err(BlackBoxError::Frozen);
        }
        let sequence = self.header.next_sequence;
        record.sequence = sequence;
        let head = usize::from(self.header.head);
        if head >= N || usize::from(self.header.count) > N {
            return Err(BlackBoxError::InvalidGeometry);
        }
        self.records[head] = record;
        self.header.next_sequence = sequence.wrapping_add(1);
        if usize::from(self.header.count) < N {
            // The ring has not wrapped, so the new record extends the logical
            // stream and the incremental CRC remains valid.
            self.header.records_crc = crc32_record(self.header.records_crc, &record);
            self.header.count += 1;
            self.header.head = ((head + 1) % N) as u16;
        } else {
            // A full ring overwrote its oldest record; recompute over the new
            // chronological order (at most N records).
            self.header.head = ((head + 1) % N) as u16;
            self.header.records_crc = self.compute_records_crc();
        }
        self.refresh_header_checksum();
        Ok(sequence)
    }

    /// Freezes the recorder with `reason`, preserving all existing records.
    ///
    /// Returns `true` if this call froze the recorder; subsequent calls keep
    /// the first freeze reason and return `false`.
    pub fn freeze(&mut self, reason: BlackBoxFreezeReason) -> bool {
        if self.header.frozen != 0 {
            return false;
        }
        self.header.frozen = 1;
        self.header.freeze_reason = reason.as_u8();
        // Recompute the active-record CRC so a freeze triggered by an
        // asynchronous fault leaves a self-consistent header even if it
        // interrupted a push. In the normal case this produces the same CRC.
        if self.header.magic == BLACKBOX_MAGIC
            && usize::from(self.header.capacity) == N
            && N > 0
            && usize::from(self.header.head) < N
            && usize::from(self.header.count) <= N
        {
            self.header.records_crc = self.compute_records_crc();
        }
        self.refresh_header_checksum();
        true
    }

    /// Returns whether the recorder is frozen.
    pub const fn is_frozen(&self) -> bool {
        self.header.frozen != 0
    }

    /// Returns the freeze reason, or [`BlackBoxFreezeReason::None`] if not
    /// frozen.
    pub const fn freeze_reason(&self) -> BlackBoxFreezeReason {
        BlackBoxFreezeReason::from_u8(self.header.freeze_reason)
    }

    /// Returns the number of valid records currently stored.
    pub const fn len(&self) -> usize {
        self.header.count as usize
    }

    /// Returns whether no records are stored.
    pub const fn is_empty(&self) -> bool {
        self.header.count == 0
    }

    /// Returns the ring capacity `N`.
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Returns the next write index in the physical ring.
    pub const fn head(&self) -> usize {
        self.header.head as usize
    }

    /// Returns the next sequence number that will be assigned.
    pub const fn next_sequence(&self) -> u32 {
        self.header.next_sequence
    }

    /// Returns the recorded control settings stored in the header.
    pub const fn settings(&self) -> ControlSettings {
        self.header.settings
    }

    /// Returns the header CRC-32 checksum.
    pub const fn checksum(&self) -> u32 {
        self.header.checksum
    }

    /// Returns the raw incremental CRC state of the active records.
    pub const fn records_crc(&self) -> u32 {
        self.header.records_crc
    }

    /// Returns the record at chronological index `index` (0 is oldest).
    pub fn get(&self, index: usize) -> Option<&BlackBoxRecord> {
        let count = usize::from(self.header.count);
        if index >= count || N == 0 {
            return None;
        }
        let start = if count == N {
            usize::from(self.header.head)
        } else {
            0
        };
        Some(&self.records[(start + index) % N])
    }

    /// Validates magic, version, geometry, and both CRC-32 checksums.
    pub fn verify(&self) -> Result<(), BlackBoxError> {
        if self.header.magic != BLACKBOX_MAGIC {
            return Err(BlackBoxError::InvalidMagic);
        }
        if self.header.version != BLACKBOX_VERSION {
            return Err(BlackBoxError::UnsupportedVersion);
        }
        if self.header.record_size != size_of::<BlackBoxRecord>() as u16
            || usize::from(self.header.capacity) != N
            || N == 0
            || usize::from(self.header.head) >= N
            || usize::from(self.header.count) > N
            || self.header.frozen > 1
        {
            return Err(BlackBoxError::InvalidGeometry);
        }
        if self.compute_records_crc() != self.header.records_crc {
            return Err(BlackBoxError::CorruptRecords);
        }
        if self.compute_header_checksum() != self.header.checksum {
            return Err(BlackBoxError::CorruptHeader);
        }
        Ok(())
    }

    /// Returns the static RAM size of this recorder instance in bytes.
    pub fn memory_bytes(&self) -> usize {
        size_of::<Self>()
    }

    /// Returns the static RAM size of one record in bytes.
    pub const fn record_bytes(&self) -> usize {
        size_of::<BlackBoxRecord>()
    }

    /// Returns the static RAM size of the header in bytes.
    pub const fn header_bytes(&self) -> usize {
        size_of::<BlackBoxHeader>()
    }

    /// Returns the worst-case serialized bytes CRC-checked by a push that
    /// overwrites the oldest record in a full ring.
    pub const fn worst_case_push_crc_bytes(&self) -> usize {
        HEADER_CRC_BYTES + N * RECORD_CRC_BYTES
    }

    /// Returns the serialized bytes CRC-checked by a push that appends to a
    /// not-yet-full ring.
    pub const fn append_push_crc_bytes(&self) -> usize {
        HEADER_CRC_BYTES + RECORD_CRC_BYTES
    }

    /// Writes a stable, line-oriented text dump of the header, settings, and
    /// all active records in chronological order.
    ///
    /// The output starts with `BLACKBOX v2`, ends with `BLACKBOX END`, and is
    /// intended for the shell `blackbox` command and the host replay tool.
    pub fn write_dump<W: fmt::Write>(&self, writer: &mut W) -> fmt::Result {
        writeln!(writer, "BLACKBOX v{}", self.header.version)?;
        writeln!(
            writer,
            "header magic=0x{:08X} version={} record_size={} capacity={} count={} head={} next_sequence={} frozen={} freeze_reason={} checksum=0x{:08X} records_crc=0x{:08X} memory_bytes={} header_bytes={} record_bytes={}",
            self.header.magic,
            self.header.version,
            self.header.record_size,
            self.header.capacity,
            self.header.count,
            self.header.head,
            self.header.next_sequence,
            self.header.frozen,
            self.freeze_reason().name(),
            self.header.checksum,
            self.header.records_crc,
            self.memory_bytes(),
            self.header_bytes(),
            self.record_bytes()
        )?;
        writeln!(
            writer,
            "settings target_mm={} gain={} damping={} balance={} max_command={} timeout={}",
            self.header.settings.target_distance_mm,
            self.header.settings.gain,
            self.header.settings.damping_gain,
            self.header.settings.balance_gain,
            self.header.settings.max_command,
            self.header.settings.command_timeout_ticks
        )?;
        for index in 0..self.len() {
            let Some(record) = self.get(index) else {
                continue;
            };
            let safe = record.safe_state().map_or("None", SafeStateReason::name);
            let pre_safe = record
                .pre_safe_state()
                .map_or("None", SafeStateReason::name);
            match record.pre_last_command_tick() {
                Some(tick) => writeln!(
                    writer,
                    "record index={} seq={} tick={} lp={} ld={} lv={} rp={} rd={} rv={} dist={} flags=0x{:04X} arm={} cmd={},{} out={},{} safe={} pre_armed={} pre_safe={} pre_last_cmd={}",
                    index,
                    record.sequence,
                    record.tick,
                    record.left_position,
                    record.left_delta,
                    record.left_velocity,
                    record.right_position,
                    record.right_delta,
                    record.right_velocity,
                    record.distance_mm,
                    record.flags,
                    u8::from(record.arm_requested()),
                    record.command_left,
                    record.command_right,
                    record.output_left,
                    record.output_right,
                    safe,
                    u8::from(record.pre_armed()),
                    pre_safe,
                    tick
                )?,
                None => writeln!(
                    writer,
                    "record index={} seq={} tick={} lp={} ld={} lv={} rp={} rd={} rv={} dist={} flags=0x{:04X} arm={} cmd={},{} out={},{} safe={} pre_armed={} pre_safe={} pre_last_cmd=None",
                    index,
                    record.sequence,
                    record.tick,
                    record.left_position,
                    record.left_delta,
                    record.left_velocity,
                    record.right_position,
                    record.right_delta,
                    record.right_velocity,
                    record.distance_mm,
                    record.flags,
                    u8::from(record.arm_requested()),
                    record.command_left,
                    record.command_right,
                    record.output_left,
                    record.output_right,
                    safe,
                    u8::from(record.pre_armed()),
                    pre_safe
                )?,
            }
        }
        writeln!(writer, "BLACKBOX END")
    }

    fn compute_records_crc(&self) -> u32 {
        let mut crc = crc32_init();
        let count = usize::from(self.header.count);
        for index in 0..count {
            if let Some(record) = self.get(index) {
                crc = crc32_record(crc, record);
            }
        }
        crc
    }

    fn compute_header_checksum(&self) -> u32 {
        let mut crc = crc32_init();
        let header = &self.header;
        crc = crc32_u32(crc, header.magic);
        crc = crc32_u16(crc, header.version);
        crc = crc32_u16(crc, header.record_size);
        crc = crc32_u16(crc, header.capacity);
        crc = crc32_u8(crc, header.frozen);
        crc = crc32_u8(crc, header.freeze_reason);
        crc = crc32_u16(crc, header.head);
        crc = crc32_u16(crc, header.count);
        crc = crc32_u32(crc, header.next_sequence);
        crc = crc32_u32(crc, header.records_crc);
        crc = crc32_u32(crc, header.settings.target_distance_mm as u32);
        crc = crc32_u32(crc, header.settings.gain as u32);
        crc = crc32_u32(crc, header.settings.damping_gain as u32);
        crc = crc32_u32(crc, header.settings.balance_gain as u32);
        crc = crc32_u16(crc, header.settings.max_command as u16);
        crc = crc32_u32(crc, header.settings.command_timeout_ticks);
        crc32_finish(crc)
    }

    fn refresh_header_checksum(&mut self) {
        self.header.checksum = self.compute_header_checksum();
    }
}

impl<const N: usize> Default for BlackBox<N> {
    fn default() -> Self {
        Self::new(ControlSettings::default_settings())
    }
}

const CRC32_POLY: u32 = 0xEDB8_8320;

const fn crc32_init() -> u32 {
    0xFFFF_FFFF
}

const fn crc32_finish(state: u32) -> u32 {
    state ^ 0xFFFF_FFFF
}

const fn crc32_update(mut state: u32, bytes: &[u8]) -> u32 {
    let mut index = 0;
    while index < bytes.len() {
        state ^= bytes[index] as u32;
        let mut bit = 0;
        while bit < 8 {
            if state & 1 != 0 {
                state = (state >> 1) ^ CRC32_POLY;
            } else {
                state >>= 1;
            }
            bit += 1;
        }
        index += 1;
    }
    state
}

const fn crc32_u8(state: u32, value: u8) -> u32 {
    crc32_update(state, &[value])
}

const fn crc32_u16(state: u32, value: u16) -> u32 {
    crc32_update(state, &value.to_le_bytes())
}

const fn crc32_u32(state: u32, value: u32) -> u32 {
    crc32_update(state, &value.to_le_bytes())
}

const fn crc32_i32(state: u32, value: i32) -> u32 {
    crc32_u32(state, value as u32)
}

const fn crc32_i16(state: u32, value: i16) -> u32 {
    crc32_u16(state, value as u16)
}

fn crc32_record(mut crc: u32, record: &BlackBoxRecord) -> u32 {
    crc = crc32_u32(crc, record.sequence);
    crc = crc32_u32(crc, record.tick);
    crc = crc32_i32(crc, record.left_position);
    crc = crc32_i32(crc, record.left_delta);
    crc = crc32_i32(crc, record.left_velocity);
    crc = crc32_i32(crc, record.right_position);
    crc = crc32_i32(crc, record.right_delta);
    crc = crc32_i32(crc, record.right_velocity);
    crc = crc32_i32(crc, record.distance_mm);
    crc = crc32_u16(crc, record.flags);
    crc = crc32_i16(crc, record.command_left);
    crc = crc32_i16(crc, record.command_right);
    crc = crc32_i16(crc, record.output_left);
    crc = crc32_i16(crc, record.output_right);
    crc = crc32_u8(crc, record.safe_state);
    crc = crc32_u32(crc, record.pre_last_command_tick);
    crc = crc32_u8(crc, record.pre_safe_state);
    crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motor::EncoderSample;

    fn record(tick: u32, value: i32) -> BlackBoxRecord {
        BlackBoxRecord {
            sequence: 0,
            tick,
            left_position: value,
            left_delta: value + 1,
            left_velocity: value + 2,
            right_position: value + 3,
            right_delta: value + 4,
            right_velocity: value + 5,
            distance_mm: value + 6,
            flags: RECORD_FLAG_DISTANCE_VALID,
            command_left: value as i16,
            command_right: (value + 1) as i16,
            output_left: value as i16,
            output_right: (value + 1) as i16,
            safe_state: NO_SAFE_STATE,
            pre_safe_state: NO_SAFE_STATE,
            pre_last_command_tick: 0,
        }
    }

    #[test]
    fn ring_buffer_preserves_chronological_order_and_wraps() {
        let mut blackbox = BlackBox::<4>::new(ControlSettings::default_settings());
        assert!(blackbox.is_empty());
        assert_eq!(blackbox.capacity(), 4);
        assert!(blackbox.verify().is_ok());
        for i in 0..3 {
            assert_eq!(blackbox.push(record(i, i as i32)), Ok(i));
        }
        assert_eq!(blackbox.len(), 3);
        assert_eq!(blackbox.get(0).unwrap().tick, 0);
        assert_eq!(blackbox.get(2).unwrap().tick, 2);
        assert!(blackbox.get(3).is_none());
        for i in 3..7 {
            assert_eq!(blackbox.push(record(i, i as i32)), Ok(i));
        }
        assert_eq!(blackbox.len(), 4);
        assert_eq!(blackbox.head(), 3);
        assert_eq!(blackbox.get(0).unwrap().sequence, 3);
        assert_eq!(blackbox.get(0).unwrap().tick, 3);
        assert_eq!(blackbox.get(3).unwrap().sequence, 6);
        assert_eq!(blackbox.get(3).unwrap().tick, 6);
        assert_eq!(blackbox.next_sequence(), 7);
        assert!(blackbox.verify().is_ok());
    }

    #[test]
    fn checksum_detects_corruption_in_records_header_and_geometry() {
        let mut blackbox = BlackBox::<4>::new(ControlSettings::default_settings());
        for i in 0..3 {
            blackbox.push(record(i, i as i32)).unwrap();
        }
        let original_gain = blackbox.header.settings.gain;
        blackbox.records[1].distance_mm ^= 1;
        assert_eq!(blackbox.verify(), Err(BlackBoxError::CorruptRecords));
        blackbox.records[1].distance_mm ^= 1;
        assert!(blackbox.verify().is_ok());
        blackbox.header.settings.gain ^= 1;
        assert_eq!(blackbox.verify(), Err(BlackBoxError::CorruptHeader));
        blackbox.header.settings.gain = original_gain;
        assert!(blackbox.verify().is_ok());
        blackbox.header.magic = 0;
        assert_eq!(blackbox.verify(), Err(BlackBoxError::InvalidMagic));
        blackbox.header.magic = BLACKBOX_MAGIC;
        blackbox.header.version = 99;
        assert_eq!(blackbox.verify(), Err(BlackBoxError::UnsupportedVersion));
        blackbox.header.version = BLACKBOX_VERSION;
        blackbox.header.head = 99;
        assert_eq!(blackbox.verify(), Err(BlackBoxError::InvalidGeometry));
    }

    #[test]
    fn freeze_latches_first_failure_and_rejects_further_records() {
        let mut blackbox = BlackBox::<4>::new(ControlSettings::default_settings());
        blackbox.push(record(1, 10)).unwrap();
        blackbox.push(record(2, 20)).unwrap();
        assert!(!blackbox.is_frozen());
        assert_eq!(blackbox.freeze_reason(), BlackBoxFreezeReason::None);
        assert!(blackbox.freeze(BlackBoxFreezeReason::SensorFailure));
        assert!(blackbox.is_frozen());
        assert_eq!(
            blackbox.freeze_reason(),
            BlackBoxFreezeReason::SensorFailure
        );
        assert!(!blackbox.freeze(BlackBoxFreezeReason::Fault));
        assert_eq!(
            blackbox.freeze_reason(),
            BlackBoxFreezeReason::SensorFailure
        );
        assert_eq!(blackbox.push(record(3, 30)), Err(BlackBoxError::Frozen));
        assert_eq!(blackbox.len(), 2);
        assert_eq!(blackbox.get(1).unwrap().tick, 2);
        assert!(blackbox.verify().is_ok());
        assert_eq!(
            BlackBoxFreezeReason::from_safe_state(SafeStateReason::Boot),
            None
        );
        assert_eq!(
            BlackBoxFreezeReason::from_safe_state(SafeStateReason::Reset),
            None
        );
        assert_eq!(
            BlackBoxFreezeReason::from_safe_state(SafeStateReason::Fault),
            Some(BlackBoxFreezeReason::Fault)
        );
        assert_eq!(
            BlackBoxFreezeReason::from_safe_state(SafeStateReason::EmergencyStop),
            Some(BlackBoxFreezeReason::EmergencyStop)
        );
        assert_eq!(
            BlackBoxFreezeReason::from_safe_state(SafeStateReason::Panic),
            Some(BlackBoxFreezeReason::Panic)
        );
        assert_eq!(
            BlackBoxFreezeReason::from_safe_state(SafeStateReason::WatchdogExpiry),
            Some(BlackBoxFreezeReason::WatchdogExpiry)
        );
        assert_eq!(
            BlackBoxFreezeReason::from_safe_state(SafeStateReason::CommandTimeout),
            Some(BlackBoxFreezeReason::CommandTimeout)
        );
        for reason in [
            BlackBoxFreezeReason::None,
            BlackBoxFreezeReason::EmergencyStop,
            BlackBoxFreezeReason::Fault,
            BlackBoxFreezeReason::Panic,
            BlackBoxFreezeReason::WatchdogExpiry,
            BlackBoxFreezeReason::Reset,
            BlackBoxFreezeReason::CommandTimeout,
            BlackBoxFreezeReason::SensorFailure,
            BlackBoxFreezeReason::Crash,
            BlackBoxFreezeReason::Manual,
        ] {
            assert_eq!(BlackBoxFreezeReason::from_u8(reason.as_u8()), reason);
            assert_eq!(BlackBoxFreezeReason::from_name(reason.name()), Some(reason));
        }
        assert_eq!(BlackBoxFreezeReason::from_name("bogus"), None);
        assert_eq!(
            BlackBoxFreezeReason::from_u8(0xFE),
            BlackBoxFreezeReason::Crash
        );
    }

    #[test]
    fn init_preserves_valid_buffer_across_reset_and_clears_corruption() {
        let settings = ControlSettings::default_settings();
        let mut persistent = BlackBox::<4>::uninit();
        // Simulate first boot: random/uninitialized magic is cleared.
        persistent.header.magic = 0x1234_5678;
        persistent.init(settings);
        assert!(persistent.verify().is_ok());
        persistent.push(record(5, 50)).unwrap();
        persistent.push(record(6, 60)).unwrap();
        persistent.freeze(BlackBoxFreezeReason::Crash);
        let checksum = persistent.checksum();

        // Simulate a reset without clearing `.uninit`: init keeps the records.
        persistent.init(settings);
        assert_eq!(persistent.len(), 2);
        assert!(persistent.is_frozen());
        assert_eq!(persistent.freeze_reason(), BlackBoxFreezeReason::Crash);
        assert_eq!(persistent.checksum(), checksum);
        assert_eq!(persistent.get(0).unwrap().tick, 5);
        assert!(persistent.verify().is_ok());

        // Corrupt data is rejected and reinitialized.
        persistent.records[0].tick ^= 0xFF;
        persistent.init(settings);
        assert!(persistent.is_empty());
        assert!(!persistent.is_frozen());
        assert!(persistent.verify().is_ok());
    }

    #[test]
    fn record_converts_to_and_from_controller_inputs_and_decision() {
        let inputs = RobotInputs {
            tick: 15,
            left_encoder: EncoderSample {
                position_counts: 100,
                delta_counts: 25,
                velocity_counts_per_tick: 12,
            },
            right_encoder: EncoderSample {
                position_counts: 90,
                delta_counts: 20,
                velocity_counts_per_tick: 10,
            },
            distance: DistanceReading::valid(650),
            emergency_stop: false,
            fault: false,
        };
        let decision = ControlDecision {
            command: MotorOutput::new(150, 170),
            output: MotorOutput::new(150, 170),
            safe_state: None,
        };
        let mut record = BlackBoxRecord::from_decision(&inputs, &decision);
        let pre_state = SafeStateSnapshot {
            reason: None,
            armed: true,
            last_command_tick: Some(5),
        };
        record.set_pre_step_state(pre_state);
        assert_eq!(record.pre_step_state(), pre_state);
        assert!(record.pre_armed());
        assert_eq!(record.pre_safe_state(), None);
        assert_eq!(record.pre_last_command_tick(), Some(5));
        assert_eq!(record.tick, 15);
        assert_eq!(record.command(), MotorOutput::new(150, 170));
        assert_eq!(record.output(), MotorOutput::new(150, 170));
        assert_eq!(record.safe_state(), None);
        assert!(record.distance_valid());
        assert!(!record.emergency_stop());
        assert!(!record.fault_requested());
        assert!(!record.sensor_fault());
        assert_eq!(record.to_inputs(), inputs);

        let mut faulted = inputs;
        faulted.distance = DistanceReading::fault();
        faulted.emergency_stop = true;
        faulted.fault = true;
        let decision = ControlDecision {
            command: MotorOutput::ZERO,
            output: MotorOutput::ZERO,
            safe_state: Some(SafeStateReason::Fault),
        };
        let mut record = BlackBoxRecord::from_decision(&faulted, &decision);
        record.set_pre_step_state(SafeStateSnapshot {
            reason: Some(SafeStateReason::Boot),
            armed: false,
            last_command_tick: None,
        });
        assert_eq!(record.pre_safe_state(), Some(SafeStateReason::Boot));
        assert!(!record.pre_armed());
        assert_eq!(record.pre_last_command_tick(), None);
        assert!(record.sensor_fault());
        assert!(record.emergency_stop());
        assert!(record.fault_requested());
        assert!(!record.distance_valid());
        assert_eq!(record.safe_state(), Some(SafeStateReason::Fault));
        assert_eq!(record.to_inputs(), faulted);
    }

    #[test]
    fn dump_is_stable_and_complete() {
        let mut blackbox = BlackBox::<4>::new(ControlSettings::default_settings());
        let mut first = record(7, 11);
        first.set_arm_requested(true);
        first.set_pre_step_state(SafeStateSnapshot {
            reason: None,
            armed: true,
            last_command_tick: Some(0),
        });
        blackbox.push(first).unwrap();
        let mut second = record(9, 22);
        second.set_pre_step_state(SafeStateSnapshot {
            reason: Some(SafeStateReason::CommandTimeout),
            armed: false,
            last_command_tick: None,
        });
        blackbox.push(second).unwrap();
        blackbox.freeze(BlackBoxFreezeReason::SensorFailure);
        let mut dump = std::string::String::new();
        blackbox.write_dump(&mut dump).unwrap();
        assert!(dump.starts_with("BLACKBOX v2\n"));
        assert!(dump.ends_with("BLACKBOX END\n"));
        assert!(dump.contains("count=2"));
        assert!(dump.contains("freeze_reason=SensorFailure"));
        assert!(dump.contains(
            "settings target_mm=500 gain=2 damping=1 balance=1 max_command=1000 timeout=25"
        ));
        assert!(dump.contains("record index=0 seq=0 tick=7"));
        assert!(dump.contains("arm=1"));
        assert!(dump.contains("pre_armed=1 pre_safe=None pre_last_cmd=0"));
        assert!(dump.contains("record index=1 seq=1 tick=9"));
        assert!(dump.contains("arm=0"));
        assert!(dump.contains("safe=None"));
        assert!(dump.contains("pre_armed=0 pre_safe=CommandTimeout pre_last_cmd=None"));
    }

    #[test]
    fn recorder_ram_and_cpu_cost_are_bounded_and_reported() {
        let blackbox = BlackBox::<64>::new(ControlSettings::default_settings());
        assert_eq!(blackbox.record_bytes(), RECORD_RAM_BYTES);
        assert_eq!(RECORD_RAM_BYTES, 52);
        assert_eq!(RECORD_CRC_BYTES, 52);
        assert_eq!(HEADER_CRC_BYTES, 46);
        assert_eq!(HEADER_RAM_BYTES, 52);
        assert_eq!(blackbox.header_bytes(), HEADER_RAM_BYTES);
        assert_eq!(blackbox.header_bytes(), size_of::<BlackBoxHeader>());
        assert_eq!(blackbox.record_bytes(), size_of::<BlackBoxRecord>());
        assert_eq!(blackbox.memory_bytes(), 3380);
        assert_eq!(blackbox.memory_bytes(), size_of::<BlackBox<64>>());
        assert_eq!(blackbox.append_push_crc_bytes(), 46 + 52);
        assert_eq!(blackbox.worst_case_push_crc_bytes(), 46 + 64 * 52);
        assert_eq!(blackbox.memory_bytes(), 52 + 64 * 52);
        // Empty-record CRC state is the CRC-32 initial value.
        assert_eq!(blackbox.records_crc(), crc32_init());
    }

    #[test]
    fn clear_unfreezes_and_restarts_recording_after_a_failure() {
        let settings = ControlSettings::default_settings();
        let mut blackbox = BlackBox::<4>::new(settings);
        blackbox.push(record(1, 10)).unwrap();
        assert!(blackbox.freeze(BlackBoxFreezeReason::SensorFailure));
        assert_eq!(blackbox.push(record(2, 20)), Err(BlackBoxError::Frozen));
        assert!(blackbox.is_frozen());

        blackbox.clear(settings);
        assert!(blackbox.is_empty());
        assert!(!blackbox.is_frozen());
        assert_eq!(blackbox.freeze_reason(), BlackBoxFreezeReason::None);
        assert_eq!(blackbox.next_sequence(), 0);
        assert!(blackbox.verify().is_ok());
        assert_eq!(blackbox.push(record(3, 30)), Ok(0));
        assert_eq!(blackbox.len(), 1);
        assert_eq!(blackbox.get(0).unwrap().tick, 3);
        assert!(blackbox.verify().is_ok());
    }

    #[test]
    fn pre_step_safety_state_is_covered_by_record_checksum() {
        let mut blackbox = BlackBox::<4>::new(ControlSettings::default_settings());
        let mut first = record(1, 10);
        first.set_pre_step_state(SafeStateSnapshot {
            reason: None,
            armed: true,
            last_command_tick: Some(7),
        });
        blackbox.push(first).unwrap();
        assert!(blackbox.verify().is_ok());
        let original_tick = blackbox.records[0].pre_last_command_tick;
        blackbox.records[0].pre_last_command_tick ^= 1;
        assert_eq!(blackbox.verify(), Err(BlackBoxError::CorruptRecords));
        blackbox.records[0].pre_last_command_tick = original_tick;
        let original_safe = blackbox.records[0].pre_safe_state;
        blackbox.records[0].pre_safe_state = SafeStateReason::Fault.as_u8();
        assert_eq!(blackbox.verify(), Err(BlackBoxError::CorruptRecords));
        blackbox.records[0].pre_safe_state = original_safe;
        blackbox.records[0].flags ^= RECORD_FLAG_PRE_ARMED;
        assert_eq!(blackbox.verify(), Err(BlackBoxError::CorruptRecords));
    }
}
