//! Browser-friendly wasm exports for the NANO-RX simulated robot demo.
//!
//! The controller, safety supervision, black box, and replay logic all come
//! from the existing `kernel` crate. This crate only wires the fixed-size state
//! to plain exported functions and adds the browser demo's obstacle and fault
//! buttons. It contains no wasm-bindgen and no framework code.

#![no_std]

use core::panic::PanicInfo;

use kernel::blackbox::{BlackBox, BlackBoxFreezeReason, BlackBoxRecord};
use kernel::robot::{
    ControlDecision, ControlSettings, MotorOutput, RobotController, RobotInputs,
    SimulatedTwoWheelRobot,
};
use kernel::safety::SafeStateReason;

const MAX_RECORDS: usize = 64;
const RECORD_FIELDS: usize = 20;
const STATE_LEN: usize = 32;
const RECORD_BUFFER_LEN: usize = MAX_RECORDS * RECORD_FIELDS;
const REPLAY_LEN: usize = 16;

const INITIAL_DISTANCE_MM: i32 = 800;
const BLOCKED_DISTANCE_MM: i32 = 180;
const CONTROL_PERIOD_TICKS: u32 = 5;

const STATE_RUNNING: usize = 0;
const STATE_FROZEN: usize = 1;
const STATE_FREEZE_REASON: usize = 2;
const STATE_SAFE_STATE: usize = 3;
const STATE_ARMED: usize = 4;
const STATE_TICK: usize = 5;
const STATE_LEFT_POSITION: usize = 6;
const STATE_LEFT_VELOCITY: usize = 7;
const STATE_RIGHT_POSITION: usize = 8;
const STATE_RIGHT_VELOCITY: usize = 9;
const STATE_DISTANCE_MM: usize = 10;
const STATE_DISTANCE_VALID: usize = 11;
const STATE_COMMAND_LEFT: usize = 12;
const STATE_COMMAND_RIGHT: usize = 13;
const STATE_OUTPUT_LEFT: usize = 14;
const STATE_OUTPUT_RIGHT: usize = 15;
const STATE_RECORD_COUNT: usize = 16;
const STATE_BLOCK_PATH: usize = 17;
const STATE_SENSOR_BROKEN: usize = 18;
const STATE_TARGET_MM: usize = 19;
const STATE_GAIN: usize = 20;
const STATE_DAMPING: usize = 21;
const STATE_BALANCE: usize = 22;
const STATE_MAX_COMMAND: usize = 23;
const STATE_TIMEOUT: usize = 24;
const STATE_NEXT_SEQUENCE: usize = 25;

struct Demo {
    initialized: bool,
    robot: SimulatedTwoWheelRobot,
    controller: RobotController,
    blackbox: BlackBox<MAX_RECORDS>,
    settings: ControlSettings,
    tick: u32,
    running: bool,
    arm_next: bool,
    emergency_pending: bool,
    fault_pending: bool,
    block_path: bool,
    sensor_broken: bool,
    last_decision: ControlDecision,
}

impl Demo {
    const fn new() -> Self {
        let settings = ControlSettings::default_settings();
        Self {
            initialized: false,
            robot: SimulatedTwoWheelRobot::new(INITIAL_DISTANCE_MM),
            controller: RobotController::new(settings),
            blackbox: BlackBox::<MAX_RECORDS>::uninit(),
            settings,
            tick: 0,
            running: false,
            arm_next: false,
            emergency_pending: false,
            fault_pending: false,
            block_path: false,
            sensor_broken: false,
            last_decision: ControlDecision {
                command: MotorOutput::ZERO,
                output: MotorOutput::ZERO,
                safe_state: Some(SafeStateReason::Boot),
            },
        }
    }

    fn reset(&mut self) {
        self.settings = ControlSettings::default_settings();
        self.robot = SimulatedTwoWheelRobot::new(INITIAL_DISTANCE_MM);
        self.controller = RobotController::new(self.settings);
        self.blackbox.clear(self.settings);
        self.tick = 0;
        self.running = false;
        self.arm_next = false;
        self.emergency_pending = false;
        self.fault_pending = false;
        self.block_path = false;
        self.sensor_broken = false;
        self.last_decision = ControlDecision {
            command: MotorOutput::ZERO,
            output: MotorOutput::ZERO,
            safe_state: Some(SafeStateReason::Boot),
        };
        self.initialized = true;
    }

    fn ensure_initialized(&mut self) {
        if !self.initialized {
            self.reset();
        }
    }

    fn step_once(&mut self) {
        let arm_requested = self.arm_next;
        if arm_requested {
            let _ = self.controller.arm(self.tick);
        }

        let sensors = self.robot.sensors();
        let mut inputs = RobotInputs::from_sensors(self.tick, sensors);
        inputs.emergency_stop = self.emergency_pending;
        inputs.fault = self.fault_pending;
        let sensor_fault = !inputs.distance.valid;
        let pre_state = self.controller.safety_snapshot();
        let decision = self.controller.step(&inputs);

        let mut record = BlackBoxRecord::from_decision(&inputs, &decision);
        record.set_arm_requested(arm_requested);
        record.set_pre_step_state(pre_state);

        let freeze_reason = match decision.safe_state {
            Some(SafeStateReason::Fault) if sensor_fault => {
                Some(BlackBoxFreezeReason::SensorFailure)
            }
            Some(reason) => BlackBoxFreezeReason::from_safe_state(reason),
            None => None,
        };
        if !self.blackbox.is_frozen() {
            let _ = self.blackbox.push(record);
            if let Some(reason) = freeze_reason {
                let _ = self.blackbox.freeze(reason);
            }
        }

        self.emergency_pending = false;
        self.fault_pending = false;
        self.arm_next = false;
        self.last_decision = decision;
        self.robot.apply_outputs(decision.output);
        self.robot.step();
        if freeze_reason.is_some() {
            self.robot.stop_motors();
            self.running = false;
        }
        self.tick = self.tick.wrapping_add(CONTROL_PERIOD_TICKS);
    }
}

static mut DEMO: Demo = Demo::new();
static mut STATE: [i32; STATE_LEN] = [0; STATE_LEN];
static mut RECORDS: [i32; RECORD_BUFFER_LEN] = [0; RECORD_BUFFER_LEN];
static mut REPLAY: [i32; REPLAY_LEN] = [0; REPLAY_LEN];

fn demo() -> &'static mut Demo {
    // SAFETY: wasm runs this demo on a single thread, and no exported function
    // holds a reference across a call back into JavaScript.
    unsafe { &mut *core::ptr::addr_of_mut!(DEMO) }
}

fn state_buffer() -> &'static mut [i32; STATE_LEN] {
    // SAFETY: the wasm module is single-threaded; JavaScript only reads the
    // buffer after an export has finished filling it.
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

fn records_buffer() -> &'static mut [i32; RECORD_BUFFER_LEN] {
    // SAFETY: as above; the buffer is filled synchronously before returning.
    unsafe { &mut *core::ptr::addr_of_mut!(RECORDS) }
}

fn replay_buffer() -> &'static mut [i32; REPLAY_LEN] {
    // SAFETY: as above; the buffer is filled synchronously before returning.
    unsafe { &mut *core::ptr::addr_of_mut!(REPLAY) }
}

fn fill_state(d: &Demo) {
    let state = state_buffer();
    let sensors = d.robot.sensors();
    let safe_state = d
        .controller
        .safe_state()
        .map_or(255i32, |reason| i32::from(reason.as_u8()));
    state.fill(0);
    state[STATE_RUNNING] = i32::from(d.running);
    state[STATE_FROZEN] = i32::from(d.blackbox.is_frozen());
    state[STATE_FREEZE_REASON] = i32::from(d.blackbox.freeze_reason().as_u8());
    state[STATE_SAFE_STATE] = safe_state;
    state[STATE_ARMED] = i32::from(d.controller.is_armed());
    state[STATE_TICK] = d.tick as i32;
    state[STATE_LEFT_POSITION] = sensors.left_encoder.position_counts;
    state[STATE_LEFT_VELOCITY] = sensors.left_encoder.velocity_counts_per_tick;
    state[STATE_RIGHT_POSITION] = sensors.right_encoder.position_counts;
    state[STATE_RIGHT_VELOCITY] = sensors.right_encoder.velocity_counts_per_tick;
    state[STATE_DISTANCE_MM] = sensors.distance.distance_mm;
    state[STATE_DISTANCE_VALID] = i32::from(sensors.distance.valid);
    state[STATE_COMMAND_LEFT] = i32::from(d.last_decision.command.left);
    state[STATE_COMMAND_RIGHT] = i32::from(d.last_decision.command.right);
    state[STATE_OUTPUT_LEFT] = i32::from(d.last_decision.output.left);
    state[STATE_OUTPUT_RIGHT] = i32::from(d.last_decision.output.right);
    state[STATE_RECORD_COUNT] = d.blackbox.len() as i32;
    state[STATE_BLOCK_PATH] = i32::from(d.block_path);
    state[STATE_SENSOR_BROKEN] = i32::from(d.sensor_broken);
    state[STATE_TARGET_MM] = d.settings.target_distance_mm;
    state[STATE_GAIN] = d.settings.gain;
    state[STATE_DAMPING] = d.settings.damping_gain;
    state[STATE_BALANCE] = d.settings.balance_gain;
    state[STATE_MAX_COMMAND] = i32::from(d.settings.max_command);
    state[STATE_TIMEOUT] = d.settings.command_timeout_ticks as i32;
    state[STATE_NEXT_SEQUENCE] = d.blackbox.next_sequence() as i32;
}

fn fill_records(d: &Demo) {
    let records = records_buffer();
    records.fill(0);
    let count = d.blackbox.len().min(MAX_RECORDS);
    for index in 0..count {
        let Some(record) = d.blackbox.get(index) else {
            continue;
        };
        let base = index * RECORD_FIELDS;
        records[base] = record.sequence as i32;
        records[base + 1] = record.tick as i32;
        records[base + 2] = record.left_position;
        records[base + 3] = record.left_delta;
        records[base + 4] = record.left_velocity;
        records[base + 5] = record.right_position;
        records[base + 6] = record.right_delta;
        records[base + 7] = record.right_velocity;
        records[base + 8] = record.distance_mm;
        records[base + 9] = i32::from(record.flags);
        records[base + 10] = i32::from(record.command_left);
        records[base + 11] = i32::from(record.command_right);
        records[base + 12] = i32::from(record.output_left);
        records[base + 13] = i32::from(record.output_right);
        records[base + 14] = i32::from(record.safe_state);
        records[base + 15] = i32::from(record.pre_safe_state);
        records[base + 16] = i32::from(record.pre_armed());
        records[base + 17] = record.pre_last_command_tick().map_or(-1, |tick| tick as i32);
        records[base + 18] = i32::from(record.arm_requested());
        records[base + 19] = i32::from(record.distance_valid());
    }
}

#[no_mangle]
pub extern "C" fn reset() {
    let d = demo();
    d.reset();
    fill_state(d);
}

#[no_mangle]
pub extern "C" fn start() {
    let d = demo();
    d.ensure_initialized();
    if d.blackbox.is_frozen() {
        return;
    }
    d.running = true;
    d.arm_next = true;
}

#[no_mangle]
pub extern "C" fn emergency_stop() {
    let d = demo();
    d.ensure_initialized();
    if d.blackbox.is_frozen() {
        return;
    }
    d.emergency_pending = true;
    d.running = false;
    d.step_once();
}

#[no_mangle]
pub extern "C" fn break_sensor() {
    let d = demo();
    d.ensure_initialized();
    if d.blackbox.is_frozen() {
        return;
    }
    d.sensor_broken = true;
    d.robot.inject_sensor_fault();
    d.running = false;
    d.step_once();
}

#[no_mangle]
pub extern "C" fn block_path() {
    let d = demo();
    d.ensure_initialized();
    if d.blackbox.is_frozen() {
        return;
    }
    // Only move the robot close to the wall. The controller decides what to do
    // on its next step, exactly as it would with any other sensor reading.
    d.robot.set_distance_mm(BLOCKED_DISTANCE_MM);
}

#[no_mangle]
pub extern "C" fn step() {
    let d = demo();
    d.ensure_initialized();
    if !d.running || d.blackbox.is_frozen() {
        return;
    }
    d.step_once();
}

#[no_mangle]
pub extern "C" fn state_ptr() -> *const i32 {
    let d = demo();
    d.ensure_initialized();
    fill_state(d);
    core::ptr::addr_of!(STATE) as *const i32
}

#[no_mangle]
pub extern "C" fn state_len() -> i32 {
    STATE_LEN as i32
}

#[no_mangle]
pub extern "C" fn records_ptr() -> *const i32 {
    let d = demo();
    d.ensure_initialized();
    fill_records(d);
    core::ptr::addr_of!(RECORDS) as *const i32
}

#[no_mangle]
pub extern "C" fn records_len() -> i32 {
    let d = demo();
    d.ensure_initialized();
    d.blackbox.len() as i32
}

#[no_mangle]
pub extern "C" fn replay_ptr() -> *const i32 {
    core::ptr::addr_of!(REPLAY) as *const i32
}

#[no_mangle]
pub extern "C" fn replay_len() -> i32 {
    REPLAY_LEN as i32
}

#[no_mangle]
pub extern "C" fn replay_what_if(setting: i32, value: i32) -> i32 {
    let d = demo();
    d.ensure_initialized();
    let mut settings = d.settings;
    match setting {
        0 => settings.gain = value,
        1 => settings.damping_gain = value,
        2 => settings.balance_gain = value,
        3 => settings.target_distance_mm = value,
        4 => settings.max_command = value.clamp(0, i32::from(kernel::robot::ROBOT_MAX_COMMAND)) as i16,
        5 => settings.command_timeout_ticks = value.max(0) as u32,
        _ => {}
    }
    let mut records = [BlackBoxRecord::zero(); MAX_RECORDS];
    let count = d.blackbox.len().min(MAX_RECORDS);
    for (index, slot) in records.iter_mut().enumerate().take(count) {
        if let Some(record) = d.blackbox.get(index) {
            *slot = *record;
        }
    }
    let report = kernel::replay::replay_records(&records[..count], settings);
    let replay = replay_buffer();
    replay.fill(0);
    replay[0] = report.total as i32;
    replay[1] = report.matched as i32;
    match report.first_difference {
        Some(difference) => {
            replay[2] = difference.index as i32;
            replay[3] = difference.sequence as i32;
            replay[4] = difference.tick as i32;
            replay[5] = i32::from(difference.recorded.command.left);
            replay[6] = i32::from(difference.recorded.command.right);
            replay[7] = i32::from(difference.recorded.output.left);
            replay[8] = i32::from(difference.recorded.output.right);
            replay[9] = difference
                .recorded
                .safe_state
                .map_or(255, |reason| i32::from(reason.as_u8()));
            replay[10] = i32::from(difference.replayed.command.left);
            replay[11] = i32::from(difference.replayed.command.right);
            replay[12] = i32::from(difference.replayed.output.left);
            replay[13] = i32::from(difference.replayed.output.right);
            replay[14] = difference
                .replayed
                .safe_state
                .map_or(255, |reason| i32::from(reason.as_u8()));
            difference.index as i32
        }
        None => {
            replay[2] = -1;
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn replay_baseline() -> i32 {
    let d = demo();
    d.ensure_initialized();
    let mut records = [BlackBoxRecord::zero(); MAX_RECORDS];
    let count = d.blackbox.len().min(MAX_RECORDS);
    for (index, slot) in records.iter_mut().enumerate().take(count) {
        if let Some(record) = d.blackbox.get(index) {
            *slot = *record;
        }
    }
    let report = kernel::replay::replay_records(&records[..count], d.settings);
    let replay = replay_buffer();
    replay.fill(0);
    replay[0] = report.total as i32;
    replay[1] = report.matched as i32;
    replay[2] = -1;
    if let Some(difference) = report.first_difference {
        replay[2] = difference.index as i32;
        replay[3] = difference.sequence as i32;
        replay[4] = difference.tick as i32;
        difference.index as i32
    } else {
        -1
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}
