//! Shared boot support for the QEMU MPS2 AN386 firmware.
//!
//! UART0 is initialized, fatal-report hooks are installed, the NANO-RX boot
//! identification is printed, and the kernel and platform self-tests are
//! assembled into one report.

use core::fmt::Write;
use core::panic::PanicInfo;

use cortex_m::peripheral::NVIC;
use cortex_m_arch::fault::{self, FaultInfo, StackOverflowInfo, WatchdogTimeoutInfo};
use kernel::diag::{write_boot_banner, BootIdentity, AUTHOR, KERNEL_VERSION, RELEASE_YEAR};
#[cfg(feature = "selftests")]
use kernel::selftest::{self, SelfTestCase, SelfTestReport};
use mps2_an386::semihosting;
use mps2_an386::uart::Uart0;
use mps2_an386::{ARCHITECTURE_NAME, PLATFORM_NAME};

fn report_fault(info: &FaultInfo) {
    let mut console = Uart0::new();
    let _ = info.write_to(&mut console);
}

fn report_stack_overflow(info: &StackOverflowInfo) {
    let mut console = Uart0::new();
    let _ = info.write_to(&mut console);
}

fn report_watchdog_timeout(info: &WatchdogTimeoutInfo) {
    let mut console = Uart0::new();
    let _ = info.write_to(&mut console);
}

fn report_panic(info: &PanicInfo<'_>) {
    let mut console = Uart0::new();
    let _ = fault::write_panic_report(info, &mut console);
}

/// Initializes UART0, sets every MPS2 external interrupt priority explicitly,
/// and installs the fatal-report hooks shared by all images.
fn init_console(nvic: &mut NVIC) -> Uart0 {
    let console = Uart0::new();
    console.init();
    mps2_an386::configure_interrupt_priorities(nvic);

    fault::set_fault_reporter(report_fault);
    fault::set_stack_overflow_reporter(report_stack_overflow);
    fault::set_watchdog_timeout_reporter(report_watchdog_timeout);
    fault::set_panic_reporter(report_panic);
    fault::set_fatal_exit(semihosting::exit);
    console
}

/// Initializes UART0, installs fatal-report hooks, prints the full NANO-RX boot
/// identification, and returns the console handle.
///
/// Must be called once at the start of `main`, after `cortex_m_arch::boot::init`.
/// Installing the hooks before anything else ensures that a panic during boot
/// still prints `[PANIC]` and exits QEMU with a nonzero status. This is used by
/// the regression images; the product image uses [`prepare_product`] for a
/// compact banner.
pub fn prepare(nvic: &mut NVIC) -> Uart0 {
    let console = init_console(nvic);

    let identity = BootIdentity::new(ARCHITECTURE_NAME, PLATFORM_NAME);
    let mut output = Uart0::new();
    let _ = write_boot_banner(&identity, &mut output);
    console
}

/// Product fatal exit: reset the system so a crash reboots the robot.
fn product_fatal_reset(_code: u32) -> ! {
    cortex_m_arch::boot::system_reset()
}

/// Initializes UART0 and fatal-report hooks for the product image and prints a
/// compact two-line boot identification.
///
/// Unlike the regression images, a fatal fault or panic in the product image
/// requests a full system reset so the robot reboots into the safe state and
/// the persistent black box can be dumped. Must be called once at the start of
/// `main`, after `cortex_m_arch::boot::init`.
pub fn prepare_product(nvic: &mut NVIC) -> Uart0 {
    let console = init_console(nvic);
    fault::set_fatal_exit(product_fatal_reset);
    let mut output = Uart0::new();
    let _ = writeln!(
        output,
        "NANO-RX {} ({}) - {}",
        KERNEL_VERSION, RELEASE_YEAR, AUTHOR
    );
    let _ = writeln!(output, "Platform: {}", PLATFORM_NAME);
    console
}

/// Returns the kernel self-test cases followed by the MPS2 platform cases.
#[cfg(feature = "selftests")]
pub fn selftest_cases() -> impl Iterator<Item = SelfTestCase> {
    selftest::KERNEL_CASES
        .iter()
        .copied()
        .chain(mps2_an386::selftest::CASES.iter().copied())
}

/// Runs every kernel and platform self-test and prints the report.
#[cfg(feature = "selftests")]
pub fn run_selftests<W: Write + ?Sized>(console: &mut W) -> SelfTestReport {
    selftest::run(selftest_cases(), console)
}

/// Discards self-test progress output while still storing the summary in
/// `DIAGNOSTICS`.
#[cfg(feature = "selftests")]
struct SilentConsole;

#[cfg(feature = "selftests")]
impl Write for SilentConsole {
    fn write_str(&mut self, _s: &str) -> core::fmt::Result {
        Ok(())
    }
}

/// Runs every kernel and platform self-test without printing each case.
///
/// The report is still recorded in `DIAGNOSTICS`; the caller prints a single
/// summary line. The product image uses this to keep boot output short.
#[cfg(feature = "selftests")]
pub fn run_selftests_quiet() -> SelfTestReport {
    let mut sink = SilentConsole;
    selftest::run(selftest_cases(), &mut sink)
}

/// Reports that required boot self-tests did not pass and exits QEMU with a
/// nonzero status. A failed boot never enters the scheduler.
#[cfg(feature = "selftests")]
pub fn fail_boot(console: &mut Uart0) -> ! {
    let _ = writeln!(
        console,
        "BOOT FAILED: required self-tests did not pass; scheduler not started"
    );
    semihosting::exit(1)
}
