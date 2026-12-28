#![no_std]
#![no_main]

//! Deterministic two-wheeled robot regression image for QEMU MPS2 AN386.
//!
//! Runs the shared `kernel::robot` simulated motor, encoder, distance-sensor,
//! controller, and safe-state logic for a closed-loop scenario, verifies the
//! target produces the same fixed output checksum as the host test, and then
//! injects a sensor fault to verify the robot enters the safe state with its
//! motor outputs off. Prints `QEMU-ROBOT RESULT: PASS` and exits 0 on success.

use core::fmt::Write;

use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::robot::{
    ControlSettings, MotorOutput, RobotController, RobotInputs, SimulatedTwoWheelRobot,
    ROBOT_DEFAULT_TARGET_DISTANCE_MM,
};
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

const INITIAL_DISTANCE_MM: i32 = 800;
const STEPS: u32 = 30;
const EXPECTED_CHECKSUM: u32 = 0x3A67_8A06;
const EXPECTED_DISTANCE_MM: i32 = 505;
const EXPECTED_POSITION: i32 = 295;

fn fail(stage: u32) -> ! {
    with_console(|console| {
        let _ = writeln!(console, "QEMU-ROBOT RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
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

    let mut robot = SimulatedTwoWheelRobot::new(INITIAL_DISTANCE_MM);
    let settings = ControlSettings::default_settings();
    let mut controller = RobotController::new(settings);

    // Boot-safe: outputs remain off until explicitly armed.
    let boot_sensors = robot.sensors();
    let boot = controller.step(&RobotInputs::from_sensors(0, boot_sensors));
    if !boot.output.is_zero() || boot.safe_state != Some(SafeStateReason::Boot) {
        fail(1);
    }
    if !controller.arm(0) {
        fail(2);
    }

    let mut checksum = 0u32;
    let mut tick = 0u32;
    let mut any_nonzero_output = false;
    for _ in 0..STEPS {
        let sensors = robot.sensors();
        let inputs = RobotInputs::from_sensors(tick, sensors);
        let decision = controller.step(&inputs);
        if decision.safe_state.is_some() || decision.command != decision.output {
            fail(3);
        }
        if !decision.output.is_zero() {
            any_nonzero_output = true;
        }
        checksum = checksum
            .wrapping_mul(31)
            .wrapping_add(decision.output.left as u16 as u32)
            .wrapping_add(u32::from(decision.output.right as u16));
        robot.apply_outputs(decision.output);
        robot.step();
        tick += 5;
    }
    let final_sensors = robot.sensors();
    let checksum_ok = checksum == EXPECTED_CHECKSUM;
    let distance_ok = final_sensors.distance.distance_mm == EXPECTED_DISTANCE_MM
        && (final_sensors.distance.distance_mm - ROBOT_DEFAULT_TARGET_DISTANCE_MM).abs() <= 15;
    let position_ok = final_sensors.left_encoder.position_counts == EXPECTED_POSITION;
    let outputs_ok = any_nonzero_output && robot.motor_outputs() != MotorOutput::ZERO;

    // Inject a distance-sensor fault: the controller must latch Fault and the
    // simulated motor drivers must be commanded off.
    robot.inject_sensor_fault();
    let faulted_sensors = robot.sensors();
    let fault_decision = controller.step(&RobotInputs::from_sensors(tick, faulted_sensors));
    let fault_ok = fault_decision.output.is_zero()
        && fault_decision.safe_state == Some(SafeStateReason::Fault);
    robot.apply_outputs(fault_decision.output);
    let motors_off_ok = robot.motor_outputs().is_zero();

    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let errors_ok = snapshot.error_count == 0;
    let pass = checksum_ok
        && distance_ok
        && position_ok
        && outputs_ok
        && fault_ok
        && motors_off_ok
        && selftests_ok
        && errors_ok;

    with_console(|console| {
        let _ = writeln!(
            console,
            "Robot scenario : steps={} checksum=0x{:08X} expected=0x{:08X} distance={} position={}",
            STEPS,
            checksum,
            EXPECTED_CHECKSUM,
            final_sensors.distance.distance_mm,
            final_sensors.left_encoder.position_counts
        );
        let _ = writeln!(
            console,
            "Robot checks   : checksum={} distance={} position={} outputs={} fault={} motors_off={} selftests={} errors={}",
            checksum_ok,
            distance_ok,
            position_ok,
            outputs_ok,
            fault_ok,
            motors_off_ok,
            selftests_ok,
            errors_ok
        );
        if pass {
            let _ = writeln!(console, "QEMU-ROBOT RESULT: PASS");
        } else {
            let _ = writeln!(console, "QEMU-ROBOT RESULT: FAIL");
        }
    });
    if pass {
        semihosting::exit(0);
    }
    semihosting::exit(1)
}
