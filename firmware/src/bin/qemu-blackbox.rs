#![no_std]
#![no_main]

//! Persistent robot black-box and replay regression image for QEMU MPS2 AN386.
//!
//! First boot records a closed-loop robot run into a `.uninit` black box,
//! injects a distance-sensor fault, freezes the recorder with `SensorFailure`,
//! verifies its checksums, and requests a system reset. Second boot restores
//! the same buffer through `BlackBox::init`, verifies that the records and
//! frozen reason survived, checks that replaying the recorded inputs with the
//! recorded settings reproduces every command/output/safe-state decision, and
//! checks that a changed control gain reports a first differing decision.
//! It prints `QEMU-BLACKBOX RESULT: PASS` and exits 0 on success.

use core::fmt::Write;

use cortex_m_rt::{entry, exception};
use kernel::blackbox::{BlackBox, BlackBoxFreezeReason, BlackBoxRecord, RECORD_FLAG_ARM_REQUEST};
use kernel::diag::DIAGNOSTICS;
use kernel::replay::replay_records;
use kernel::robot::{ControlSettings, RobotController, RobotInputs, SimulatedTwoWheelRobot};
use kernel::safety::SafeStateReason;
use kernel::selftest::KERNEL_CASES;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::uart::with_console;

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = cortex_m_arch::preempt::on_tick(now);
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    mps2_an386::selftest::timer0_isr();
}

const CAPACITY: usize = 16;
const STEPS: usize = 8;

#[link_section = ".uninit"]
static mut BLACKBOX: BlackBox<CAPACITY> = BlackBox::uninit();
/// Persistent stage marker: 0 = first boot, 1 = after reset.
#[link_section = ".uninit"]
static mut STAGE: u32 = 0;

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-BLACKBOX RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

fn read_stage() -> u32 {
    // SAFETY: `STAGE` is a 4-byte-aligned static in `.uninit`; volatile access
    // reads the value left by the previous boot.
    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(STAGE)) }
}

fn write_stage(value: u32) {
    // SAFETY: as above; volatile write preserves the marker across reset.
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(STAGE), value) }
}

fn blackbox() -> &'static mut BlackBox<CAPACITY> {
    // SAFETY: this single-threaded test image accesses the static black box
    // only from `main`; no scheduler is started and no interrupt touches it.
    unsafe { &mut *core::ptr::addr_of_mut!(BLACKBOX) }
}

fn first_boot() -> ! {
    let settings = ControlSettings::default_settings();
    let blackbox = blackbox();
    blackbox.init(settings);
    if !blackbox.is_empty() || blackbox.is_frozen() || blackbox.verify().is_err() {
        fail(1);
    }

    let mut robot = SimulatedTwoWheelRobot::new(800);
    let mut controller = RobotController::new(settings);
    let mut tick = 0u32;
    for index in 0..STEPS {
        let arm = index == 0;
        if arm && !controller.arm(tick) {
            fail(2);
        }
        let inputs = RobotInputs::from_sensors(tick, robot.sensors());
        let pre_state = controller.safety_snapshot();
        let decision = controller.step(&inputs);
        let mut record = BlackBoxRecord::from_decision(&inputs, &decision);
        record.set_arm_requested(arm);
        record.set_pre_step_state(pre_state);
        if blackbox.push(record).is_err() {
            fail(3);
        }
        robot.apply_outputs(decision.output);
        robot.step();
        tick += 5;
    }

    // Inject a distance-sensor fault: the controller must latch Fault, the
    // output must be zero, and the recorder must freeze with SensorFailure.
    robot.inject_sensor_fault();
    let inputs = RobotInputs::from_sensors(tick, robot.sensors());
    let pre_state = controller.safety_snapshot();
    let decision = controller.step(&inputs);
    if decision.safe_state != Some(SafeStateReason::Fault) || !decision.output.is_zero() {
        fail(4);
    }
    let mut record = BlackBoxRecord::from_decision(&inputs, &decision);
    record.set_pre_step_state(pre_state);
    if blackbox.push(record).is_err() {
        fail(5);
    }
    if !blackbox.freeze(BlackBoxFreezeReason::SensorFailure) {
        fail(6);
    }
    let expected_len = STEPS + 1;
    if blackbox.len() != expected_len
        || !blackbox.is_frozen()
        || blackbox.freeze_reason() != BlackBoxFreezeReason::SensorFailure
        || blackbox.verify().is_err()
    {
        fail(7);
    }
    if blackbox.push(BlackBoxRecord::zero()) != Err(kernel::blackbox::BlackBoxError::Frozen) {
        fail(8);
    }
    write_stage(1);
    with_console(|console| {
        let _ = writeln!(
            console,
            "Black-box boot  : recorded={} frozen={} reason={} checksum=0x{:08X}",
            blackbox.len(),
            blackbox.is_frozen(),
            blackbox.freeze_reason().name(),
            blackbox.checksum()
        );
    });
    cortex_m_arch::boot::system_reset()
}

fn second_boot() -> ! {
    let settings = ControlSettings::default_settings();
    let blackbox = blackbox();
    let before_len = blackbox.len();
    let before_checksum = blackbox.checksum();
    // A valid persistent box must be preserved, not reinitialized.
    blackbox.init(settings);
    let expected_len = STEPS + 1;
    let preserved_ok = blackbox.len() == expected_len
        && blackbox.len() == before_len
        && blackbox.checksum() == before_checksum
        && blackbox.is_frozen()
        && blackbox.freeze_reason() == BlackBoxFreezeReason::SensorFailure
        && blackbox.verify().is_ok()
        && blackbox.settings() == settings;

    let mut records = [BlackBoxRecord::zero(); CAPACITY];
    let mut count = 0usize;
    for index in 0..blackbox.len() {
        if let Some(record) = blackbox.get(index) {
            records[count] = *record;
            count += 1;
        }
    }
    let records_ok = count == expected_len
        && records[0].flags & RECORD_FLAG_ARM_REQUEST != 0
        && records[0].pre_armed()
        && records[0].pre_safe_state().is_none()
        && records[0].pre_last_command_tick() == Some(0)
        && records[1].flags & RECORD_FLAG_ARM_REQUEST == 0
        && records[1].pre_armed()
        && records[1].pre_last_command_tick() == Some(0)
        && records[count - 1].safe_state() == Some(SafeStateReason::Fault)
        && records[count - 1].output().is_zero();

    let report = replay_records(&records[..count], settings);
    let replay_ok =
        report.total == expected_len && report.matched == expected_len && report.outputs_match();

    let mut changed = settings;
    changed.gain += 1;
    let what_if = replay_records(&records[..count], changed);
    let what_if_ok = !what_if.outputs_match()
        && what_if.matched == 0
        && what_if
            .first_difference
            .is_some_and(|difference| difference.index == 0);

    // Exercise the same dump formatting used by the shell command.
    let mut dump = CountingWriter::new();
    let dump_ok = blackbox.write_dump(&mut dump).is_ok()
        && dump.started
        && dump.ended
        && dump.records == expected_len
        && dump.settings
        && dump.frozen;

    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let errors_ok = snapshot.error_count == 0;
    let pass = preserved_ok
        && records_ok
        && replay_ok
        && what_if_ok
        && dump_ok
        && selftests_ok
        && errors_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Black-box reset : records={} preserved={} frozen={} reason={}",
            count,
            preserved_ok,
            blackbox.is_frozen(),
            blackbox.freeze_reason().name()
        );
        let _ = writeln!(
            console,
            "Black-box replay: records={} matched={} outputs_match={} what_if_diff={} dump={}",
            report.total,
            report.matched,
            report.outputs_match(),
            what_if
                .first_difference
                .map_or(usize::MAX, |difference| difference.index),
            dump_ok
        );
        let _ = writeln!(
            console,
            "Black-box checks: preserved={} records={} replay={} what_if={} dump={} selftests={} errors={}",
            preserved_ok, records_ok, replay_ok, what_if_ok, dump_ok, selftests_ok, errors_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-BLACKBOX RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-BLACKBOX RESULT: FAIL");
        }
    });
    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}

struct CountingWriter {
    started: bool,
    ended: bool,
    records: usize,
    settings: bool,
    frozen: bool,
    line_start: bool,
    line: [u8; 256],
    line_len: usize,
}

impl CountingWriter {
    fn new() -> Self {
        Self {
            started: false,
            ended: false,
            records: 0,
            settings: false,
            frozen: false,
            line_start: true,
            line: [0; 256],
            line_len: 0,
        }
    }

    fn observe_line(&mut self) {
        let line = &self.line[..self.line_len];
        if line.starts_with(b"BLACKBOX v") {
            self.started = true;
        }
        if line == b"BLACKBOX END" {
            self.ended = true;
        }
        if line.starts_with(b"record ") {
            self.records += 1;
        }
        if line.starts_with(b"settings ") {
            self.settings = true;
        }
        if line.starts_with(b"header ") && line.windows(8).any(|w| w == b"frozen=1") {
            self.frozen = true;
        }
        self.line_len = 0;
    }
}

impl Write for CountingWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for byte in s.bytes() {
            if byte == b'\n' {
                self.observe_line();
                self.line_start = true;
            } else {
                if self.line_start {
                    self.line_start = false;
                    self.line_len = 0;
                }
                if self.line_len < self.line.len() {
                    self.line[self.line_len] = byte;
                    self.line_len += 1;
                }
            }
        }
        Ok(())
    }
}

#[entry]
fn main() -> ! {
    let mut core = cortex_m_arch::boot::init();
    let mut console = qemu_m3::boot::prepare(&mut core.NVIC);

    timer::init(&mut core.SYST);
    let report = qemu_m3::boot::run_selftests(&mut console);
    if !report.ready() {
        qemu_m3::boot::fail_boot(&mut console);
    }
    let _ = writeln!(
        console,
        "Boot stage     : all required self-tests passed ({} kernel + {} platform)",
        KERNEL_CASES.len(),
        PLATFORM_CASES.len()
    );
    DIAGNOSTICS.reset_runtime_counters();
    timer::init(&mut core.SYST);
    core::hint::black_box(&mps2_an386::__INTERRUPTS);

    match read_stage() {
        0 => first_boot(),
        1 => second_boot(),
        _ => fail(99),
    }
}
