#![no_std]
#![no_main]

//! Robot motor-control demo for QEMU MPS2 AN386.
//!
//! One preemptive control task runs a fixed-rate (5-tick) closed-loop position
//! controller against a simulated motor/encoder plant. At a chosen control
//! iteration the task pends the urgent Timer1 interrupt from inside a
//! kernel-aware `BASEPRI` critical section, simulating an emergency-stop
//! button. The urgent handler only stops/clears Timer1, records the observed
//! `BASEPRI`, and sets an atomic latched-stop flag; it calls no kernel code.
//! The control task observes the latch, latches its controller into the
//! emergency-stop state, commands zero output for the rest of the run, and
//! verifies that the plant coasts to a stop. It prints `ROBOT-MOTOR RESULT:
//! PASS` and exits 0 only if the fixed-rate timing, closed-loop progress,
//! urgent-context execution, latched stop, zero output, and boot self-tests
//! all pass.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::peripheral::NVIC;
use cortex_m::register::basepri;
use cortex_m_arch::interrupt as arch_interrupt;
use cortex_m_arch::interrupt::BASEPRI_THRESHOLD;
use cortex_m_arch::preempt;
use cortex_m_rt::{entry, exception};
use kernel::diag::DIAGNOSTICS;
use kernel::motor::{FixedRateLoop, MotorController, SimulatedEncoder};
use kernel::selftest::KERNEL_CASES;
use mps2_an386::interrupt;
use mps2_an386::selftest::CASES as PLATFORM_CASES;
use mps2_an386::semihosting;
use mps2_an386::timer;
use mps2_an386::timer0;
use mps2_an386::timer1;
use mps2_an386::uart::with_console;
use mps2_an386::Interrupt;

const CONTROL_PERIOD_TICKS: u32 = 5;
const TOTAL_STEPS: u32 = 14;
const ESTOP_STEP: u32 = 6;
const TARGET_COUNTS: i32 = 300;
const GAIN: i32 = 2;
const WATCHDOG_TICKS: u32 = 300;

#[repr(align(512))]
struct AlignedStack([u32; 1024]);

static mut STACK_CONTROL: AlignedStack = AlignedStack([0; 1024]);

static SCENARIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
/// Latched by the urgent emergency-stop interrupt; cleared only by reset.
static ESTOP_LATCHED: AtomicBool = AtomicBool::new(false);
static ESTOP_COUNT: AtomicU32 = AtomicU32::new(0);
static ESTOP_BASE_PRIORITY: AtomicU32 = AtomicU32::new(0);

#[exception]
fn SysTick() {
    let now = timer::on_systick();
    let _ = preempt::on_tick(now);
    if SCENARIO_ACTIVE.load(Ordering::Relaxed)
        && now >= WATCHDOG_TICKS
        && !FINISHED.load(Ordering::Relaxed)
    {
        fail_timeout();
    }
}

#[cortex_m_rt::interrupt]
fn TIMER0() {
    // Boot self-tests exercise the Timer0/NVIC path before the scenario starts.
    mps2_an386::selftest::timer0_isr();
}

#[cortex_m_rt::interrupt]
fn TIMER1() {
    timer1::stop_and_clear();
    if !SCENARIO_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    // Urgent emergency-stop handler: only platform timer clear, a core
    // register read, and static atomics. It deliberately calls no kernel code
    // and does not touch scheduler state.
    ESTOP_BASE_PRIORITY.store(u32::from(basepri::read()), Ordering::SeqCst);
    ESTOP_COUNT.fetch_add(1, Ordering::SeqCst);
    ESTOP_LATCHED.store(true, Ordering::SeqCst);
}

fn fail_timeout() -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(console, "ROBOT-MOTOR RESULT: FAIL (watchdog timeout)");
    });
    semihosting::exit(1)
}

fn fail(stage: u32) -> ! {
    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(console, "ROBOT-MOTOR RESULT: FAIL (stage {})", stage);
    });
    semihosting::exit(1)
}

extern "C" fn control_task(_arg: u32) -> ! {
    SCENARIO_ACTIVE.store(true, Ordering::SeqCst);
    let mut plant = SimulatedEncoder::new(0);
    let mut controller = MotorController::new(TARGET_COUNTS, GAIN);
    let Ok(mut loop_) = FixedRateLoop::new(CONTROL_PERIOD_TICKS) else {
        fail(1);
    };
    loop_.start(preempt::now());

    let mut iterations = 0u32;
    let mut prev_start = preempt::now();
    let mut min_interval = u32::MAX;
    let mut max_interval = 0u32;
    let mut pre_estop_position = 0i32;
    let mut pre_estop_error = 0i32;
    let mut pre_estop_command = 0i16;
    let mut estop_seen = false;
    let mut post_estop_steps = 0u32;
    let mut all_post_estop_commands_zero = true;
    let mut urgent_ran_inside_cs = false;

    while iterations < TOTAL_STEPS {
        let start_tick = preempt::now();
        if iterations > 0 {
            let delta = start_tick.wrapping_sub(prev_start);
            min_interval = min_interval.min(delta);
            max_interval = max_interval.max(delta);
        }
        prev_start = start_tick;

        if ESTOP_LATCHED.load(Ordering::Acquire) && !controller.is_emergency_stopped() {
            controller.emergency_stop();
            estop_seen = true;
        }
        let sample = plant.sample();
        let command = controller.update(sample);
        if controller.is_emergency_stopped() {
            post_estop_steps = post_estop_steps.saturating_add(1);
            if command != 0 {
                all_post_estop_commands_zero = false;
            }
        } else if iterations == ESTOP_STEP {
            pre_estop_position = sample.position_counts;
            pre_estop_error = TARGET_COUNTS.saturating_sub(sample.position_counts);
            pre_estop_command = command;
        }
        let _ = plant.step(command);

        if iterations == ESTOP_STEP {
            // Simulate the emergency-stop button arriving while kernel-aware
            // interrupts are masked. Urgent Timer1 must still run inside this
            // BASEPRI section and latch the stop without calling kernel code.
            arch_interrupt::critical_section(|| {
                NVIC::pend(Interrupt::Timer1);
                let mut spins = 0u32;
                while ESTOP_COUNT.load(Ordering::SeqCst) == 0 && spins < 1_000_000 {
                    spins += 1;
                    cortex_m::asm::nop();
                }
                urgent_ran_inside_cs = ESTOP_COUNT.load(Ordering::SeqCst) == 1
                    && ESTOP_LATCHED.load(Ordering::SeqCst)
                    && basepri::read() == BASEPRI_THRESHOLD;
            });
        }

        let wait = loop_.wait_ticks(preempt::now());
        iterations += 1;
        if iterations < TOTAL_STEPS {
            if wait == 0 {
                if preempt::yield_now().is_err() {
                    fail(2);
                }
            } else if preempt::sleep(wait).is_err() {
                fail(3);
            }
        }
    }

    let final_sample = plant.sample();
    let final_error = TARGET_COUNTS.saturating_sub(final_sample.position_counts);
    let snapshot = DIAGNOSTICS.snapshot();
    let selftests_ok = snapshot.selftest_failed == 0
        && snapshot.selftest_skipped == 0
        && snapshot.selftest_passed as usize == KERNEL_CASES.len() + PLATFORM_CASES.len();
    let errors_ok = snapshot.error_count == 0;
    let estop_count = ESTOP_COUNT.load(Ordering::SeqCst);
    let estop_base_priority = ESTOP_BASE_PRIORITY.load(Ordering::SeqCst);
    let estop_ok = ESTOP_LATCHED.load(Ordering::SeqCst)
        && controller.is_emergency_stopped()
        && estop_seen
        && estop_count == 1
        && urgent_ran_inside_cs
        && estop_base_priority == u32::from(BASEPRI_THRESHOLD);
    let output_ok = all_post_estop_commands_zero
        && post_estop_steps >= 5
        && controller.output() == 0
        && final_sample.velocity_counts_per_tick == 0;
    let progress_ok = pre_estop_position > 0
        && pre_estop_position < TARGET_COUNTS
        && pre_estop_error < TARGET_COUNTS
        && pre_estop_command > 0;
    let loop_ok = loop_.iterations() == TOTAL_STEPS
        && loop_.missed_deadlines() == 0
        && min_interval >= CONTROL_PERIOD_TICKS
        && max_interval <= CONTROL_PERIOD_TICKS + 2;
    let pass = selftests_ok && errors_ok && estop_ok && output_ok && progress_ok && loop_ok;

    SCENARIO_ACTIVE.store(false, Ordering::SeqCst);
    FINISHED.store(true, Ordering::SeqCst);
    with_console(|console| {
        let _ = writeln!(
            console,
            "Robot motor    : target={} pre_estop_pos={} pre_estop_error={} final_pos={} final_error={} period={} ticks",
            TARGET_COUNTS,
            pre_estop_position,
            pre_estop_error,
            final_sample.position_counts,
            final_error,
            CONTROL_PERIOD_TICKS
        );
        let _ = writeln!(
            console,
            "Robot loop     : steps={} intervals={}..={} missed={}",
            iterations,
            min_interval,
            max_interval,
            loop_.missed_deadlines()
        );
        let _ = writeln!(
            console,
            "Robot estop    : latched={} count={} urgent_inside_cs={} basepri=0x{:02X} post_steps={} output_zero={} velocity={}",
            ESTOP_LATCHED.load(Ordering::SeqCst),
            estop_count,
            urgent_ran_inside_cs,
            estop_base_priority,
            post_estop_steps,
            all_post_estop_commands_zero,
            final_sample.velocity_counts_per_tick
        );
        let _ = writeln!(
            console,
            "Robot checks   : loop={} progress={} estop={} output={} errors={} selftests={}",
            loop_ok, progress_ok, estop_ok, output_ok, errors_ok, selftests_ok
        );
        if pass {
            let _ = writeln!(console, "ROBOT-MOTOR RESULT: PASS");
        } else {
            let _ = writeln!(console, "ROBOT-MOTOR RESULT: FAIL");
        }
    });

    if pass {
        semihosting::exit(0);
    }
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

    timer0::stop_and_clear();
    timer1::stop_and_clear();
    NVIC::unpend(Interrupt::Timer0);
    NVIC::unpend(Interrupt::Timer1);
    // SAFETY: the platform self-test masked Timer0 and no earlier code enabled
    // Timer1; this demo owns Timer1 and pends it synchronously from its control
    // task while the urgent handler stops/clears the timer.
    unsafe {
        NVIC::unmask(Interrupt::Timer1);
    }

    let _ = writeln!(console, "Boot stage     : starting robot motor demo");

    // SAFETY: `main` runs once; `STACK_CONTROL` is a static stack borrowed
    // exactly once here and moved into `preempt::spawn`, which owns it for
    // `'static`.
    let stack_control: &'static mut [u32] =
        unsafe { &mut (*core::ptr::addr_of_mut!(STACK_CONTROL)).0 };
    if preempt::spawn(stack_control, control_task, 0, preempt::DEFAULT_PRIORITY).is_err() {
        fail(4);
    }

    preempt::start()
}
