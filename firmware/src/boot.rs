//! Shared boot support for the QEMU MPS2 AN386 firmware.
//!
//! UART0 is initialized, fatal-report hooks are installed, the NANO-RX boot
//! identification is printed, and the kernel and platform self-tests are
//! assembled into one report.

use core::fmt::Write;
use core::panic::PanicInfo;

use cortex_m_arch::fault::{self, FaultInfo, StackOverflowInfo};
use kernel::diag::{write_boot_banner, BootIdentity};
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

fn report_panic(info: &PanicInfo<'_>) {
    let mut console = Uart0::new();
    let _ = fault::write_panic_report(info, &mut console);
}

/// Initializes UART0, installs fatal-report hooks, prints the NANO-RX boot
/// identification, and returns the console handle.
///
/// Must be called once at the start of `main`, after `cortex_m_arch::boot::init`.
/// Installing the hooks before anything else ensures that a panic during boot
/// still prints `[PANIC]` and exits QEMU with a nonzero status.
pub fn prepare() -> Uart0 {
    let console = Uart0::new();
    console.init();

    fault::set_fault_reporter(report_fault);
    fault::set_stack_overflow_reporter(report_stack_overflow);
    fault::set_panic_reporter(report_panic);
    fault::set_fatal_exit(semihosting::exit);

    let identity = BootIdentity::new(ARCHITECTURE_NAME, PLATFORM_NAME);
    let mut output = Uart0::new();
    let _ = write_boot_banner(&identity, &mut output);
    console
}

/// Returns the kernel self-test cases followed by the MPS2 platform cases.
pub fn selftest_cases() -> impl Iterator<Item = SelfTestCase> {
    selftest::KERNEL_CASES
        .iter()
        .copied()
        .chain(mps2_an386::selftest::CASES.iter().copied())
}

/// Runs every kernel and platform self-test and prints the report.
pub fn run_selftests<W: Write + ?Sized>(console: &mut W) -> SelfTestReport {
    selftest::run(selftest_cases(), console)
}

/// Reports that required boot self-tests did not pass and exits QEMU with a
/// nonzero status. A failed boot never enters the scheduler.
pub fn fail_boot(console: &mut Uart0) -> ! {
    let _ = writeln!(
        console,
        "BOOT FAILED: required self-tests did not pass; scheduler not started"
    );
    semihosting::exit(1)
}
