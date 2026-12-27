//! Platform self-tests for QEMU MPS2 AN386.
//!
//! These tests exercise the real Cortex-M4 core registers, the linker memory
//! layout, UART0, SysTick, and a real CMSDK Timer0 interrupt delivered through
//! the NVIC. They are intended to run only on the QEMU MPS2 platform.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::asm;
use cortex_m::interrupt;
use cortex_m::peripheral::{NVIC, SCB};
use cortex_m::register::{msp, primask};
use kernel::diag::ErrorCode;
use kernel::selftest::{SelfTestCase, SelfTestId, TestOutcome};

use crate::timer::{self, SYSTICK_RELOAD};
use crate::uart::Uart0;
use crate::{timer0, Interrupt, FLASH_BASE, FLASH_SIZE, RAM_BASE, STACK_TOP};

/// Platform self-test cases, run in this order after the kernel cases.
pub const CASES: &[SelfTestCase] = &[
    SelfTestCase::new(SelfTestId::new("arch.vtor_stack_fpu"), arch_vtor_stack_fpu),
    SelfTestCase::new(
        SelfTestId::new("arch.critical_section"),
        arch_critical_section,
    ),
    SelfTestCase::new(SelfTestId::new("memory.layout"), memory_layout),
    SelfTestCase::new(SelfTestId::new("platform.uart"), platform_uart),
    SelfTestCase::new(SelfTestId::new("timer.systick"), timer_systick),
    SelfTestCase::new(
        SelfTestId::new("interrupt.timer0_nvic"),
        interrupt_timer0_nvic,
    ),
];

extern "C" {
    static __vector_table: u32;
    static _stack_start: u32;
    // These names match the symbols defined by cortex-m-rt's link.x.
    static __sidata: u32;
    static __sdata: u32;
    static __edata: u32;
    static __sbss: u32;
    static __ebss: u32;
}

fn symbol_address(symbol: *const u32) -> u32 {
    symbol as usize as u32
}

fn in_range(value: u32, base: u32, size: u32) -> bool {
    value >= base && value < base + size
}

fn arch_vtor_stack_fpu() -> TestOutcome {
    // SAFETY: SCB is a fixed core peripheral; only status/configuration
    // registers are read here.
    let scb = unsafe { &*SCB::PTR };
    let vector_table = symbol_address(core::ptr::addr_of!(__vector_table));
    let vtor = scb.vtor.read();

    if vtor != vector_table || vtor % 128 != 0 || !in_range(vtor, FLASH_BASE, FLASH_SIZE) {
        return TestOutcome::fail(ErrorCode::ArchitectureVtor, vtor);
    }

    let msp = msp::read();
    if msp <= RAM_BASE || msp > STACK_TOP {
        return TestOutcome::fail(ErrorCode::ArchitectureStackPointer, msp);
    }

    // cortex-m-rt enables full access to CP10/CP11 (FPU) before calling main.
    let cpacr = scb.cpacr.read();
    const FULL_ACCESS: u32 = 0xF << 20;
    if cpacr & FULL_ACCESS != FULL_ACCESS {
        return TestOutcome::fail(ErrorCode::ArchitectureFpu, cpacr);
    }

    TestOutcome::Passed
}

fn arch_critical_section() -> TestOutcome {
    if primask::read_raw() & 1 != 0 {
        return TestOutcome::fail(ErrorCode::ArchitectureCriticalSection, 0);
    }

    let (outer_masked, nested_masked, still_masked) = interrupt::free(|_| {
        let outer = primask::read_raw() & 1;
        let nested = interrupt::free(|_| primask::read_raw() & 1);
        let after_nested = primask::read_raw() & 1;
        (outer, nested, after_nested)
    });
    if (outer_masked, nested_masked, still_masked) != (1, 1, 1) {
        return TestOutcome::fail(ErrorCode::ArchitectureCriticalSection, 1);
    }
    if primask::read_raw() & 1 != 0 {
        return TestOutcome::fail(ErrorCode::ArchitectureCriticalSection, 2);
    }

    // A critical section entered while interrupts are already masked must
    // restore the masked state, not blindly enable interrupts.
    interrupt::disable();
    let masked_inside = interrupt::free(|_| primask::read_raw() & 1);
    let masked_after = primask::read_raw() & 1;
    // SAFETY: this test masked interrupts itself immediately above and
    // restores the unmasked state that existed on entry to the test.
    unsafe {
        interrupt::enable();
    }
    if (masked_inside, masked_after) != (1, 1) {
        return TestOutcome::fail(ErrorCode::ArchitectureCriticalSection, 3);
    }
    if primask::read_raw() & 1 != 0 {
        return TestOutcome::fail(ErrorCode::ArchitectureCriticalSection, 4);
    }

    TestOutcome::Passed
}

fn memory_layout() -> TestOutcome {
    let stack_start = symbol_address(core::ptr::addr_of!(_stack_start));
    let sidata = symbol_address(core::ptr::addr_of!(__sidata));
    let sdata = symbol_address(core::ptr::addr_of!(__sdata));
    let edata = symbol_address(core::ptr::addr_of!(__edata));
    let sbss = symbol_address(core::ptr::addr_of!(__sbss));
    let ebss = symbol_address(core::ptr::addr_of!(__ebss));

    if stack_start != STACK_TOP || stack_start & 0x7 != 0 {
        return TestOutcome::fail(ErrorCode::MemoryLayout, stack_start);
    }
    if !in_range(sidata, FLASH_BASE, FLASH_SIZE) {
        return TestOutcome::fail(ErrorCode::MemoryLayout, sidata);
    }
    for (stage, address) in [sdata, edata, sbss, ebss].into_iter().enumerate() {
        if address < RAM_BASE || address > stack_start {
            return TestOutcome::fail(ErrorCode::MemoryLayout, (stage as u32) << 24 | address);
        }
    }
    if !(sdata <= edata && edata <= sbss && sbss <= ebss && ebss <= stack_start) {
        return TestOutcome::fail(ErrorCode::MemoryLayout, 1);
    }
    // Keep at least 1 KiB of stack room beyond the static data.
    if stack_start - ebss < 1024 {
        return TestOutcome::fail(ErrorCode::MemoryLayout, stack_start - ebss);
    }

    // The first vector table entry is the initial MSP, masked to 8-byte
    // alignment by cortex-m-rt's link.x. Read it through a volatile access
    // instead of comparing the address of the `__vector_table` linker symbol
    // with zero: LLVM assumes external globals are non-null, so a direct
    // `&__vector_table != FLASH_BASE (0)` comparison is folded to `true` and
    // would make this test fail at compile time.
    // SAFETY: FLASH_BASE is the mapped ZBT SSRAM1 region where QEMU loads the
    // vector table; the first two words are readable.
    let initial_sp = unsafe { core::ptr::read_volatile(FLASH_BASE as *const u32) };
    if initial_sp != stack_start & !0x7 {
        return TestOutcome::fail(ErrorCode::MemoryLayout, initial_sp);
    }
    let reset_vector = unsafe { core::ptr::read_volatile((FLASH_BASE + 4) as *const u32) };
    if reset_vector & 1 != 1 || !in_range(reset_vector, FLASH_BASE, FLASH_SIZE) {
        return TestOutcome::fail(ErrorCode::MemoryLayout, reset_vector);
    }

    // VTOR must still point at the vector table at the base of the code
    // region. `vtor` is a hardware read, so this comparison is evaluated at
    // run time.
    // SAFETY: SCB is a fixed core peripheral; VTOR is read-only here.
    let vtor = unsafe { &*SCB::PTR }.vtor.read();
    if vtor != FLASH_BASE {
        return TestOutcome::fail(ErrorCode::MemoryLayout, vtor);
    }

    TestOutcome::Passed
}

fn platform_uart() -> TestOutcome {
    let uart = Uart0::new();
    let ctrl = uart.ctrl();
    // TX_EN | RX_EN
    if ctrl & 0x3 != 0x3 {
        return TestOutcome::fail(ErrorCode::PlatformConsole, ctrl);
    }
    let bauddiv = uart.bauddiv();
    if bauddiv < 16 {
        return TestOutcome::fail(ErrorCode::PlatformPeripheral, bauddiv);
    }
    TestOutcome::Passed
}

fn timer_systick() -> TestOutcome {
    let csr = timer::csr();
    let required = timer::SYST_CSR_ENABLE | timer::SYST_CSR_TICKINT | timer::SYST_CSR_CLKSOURCE;
    if csr & required != required {
        return TestOutcome::fail(ErrorCode::TimerNotRunning, csr);
    }
    let reload = timer::reload_value();
    if reload != SYSTICK_RELOAD {
        return TestOutcome::fail(ErrorCode::TimerReloadMismatch, reload);
    }

    // Wait for the real SysTick interrupt to advance kernel time by 3 ticks.
    let start = timer::now();
    let mut spins = 0u32;
    while timer::now().wrapping_sub(start) < 3 {
        if spins >= 5_000_000 {
            return TestOutcome::fail(
                ErrorCode::TimerTickTimeout,
                timer::now().wrapping_sub(start),
            );
        }
        spins += 1;
        asm::nop();
    }
    TestOutcome::Passed
}

static TIMER0_IRQ_SEEN: AtomicBool = AtomicBool::new(false);
static TIMER0_IRQ_COUNT: AtomicU32 = AtomicU32::new(0);

/// Timer0 interrupt handler body, called by the firmware's `TIMER0` vector.
///
/// Stops the timer, clears the latched interrupt, and records delivery. It
/// performs no scheduling and touches no task objects.
pub fn timer0_isr() {
    timer0::stop_and_clear();
    TIMER0_IRQ_SEEN.store(true, Ordering::SeqCst);
    TIMER0_IRQ_COUNT.fetch_add(1, Ordering::SeqCst);
}

fn interrupt_timer0_nvic() -> TestOutcome {
    TIMER0_IRQ_SEEN.store(false, Ordering::SeqCst);
    TIMER0_IRQ_COUNT.store(0, Ordering::SeqCst);
    timer0::stop_and_clear();

    // SAFETY: this test owns Timer0 and enables only its NVIC line (IRQ 8).
    // The line is masked again before the test returns.
    unsafe {
        NVIC::unmask(Interrupt::Timer0);
    }
    NVIC::unpend(Interrupt::Timer0);

    // Phase 1: with PRIMASK set, start Timer0 and wait for the peripheral to
    // latch its interrupt. The NVIC must keep the interrupt pending, and the
    // ISR must not run until PRIMASK is restored.
    let masked_result = interrupt::free(|_| {
        timer0::init_periodic(2_500); // 100 us at 25 MHz
        let mut spins = 0u32;
        while !timer0::int_status() {
            if spins >= 5_000_000 {
                return Err(0u32);
            }
            spins += 1;
            asm::nop();
        }
        if TIMER0_IRQ_SEEN.load(Ordering::SeqCst) {
            return Err(1u32);
        }
        Ok(())
    });
    if let Err(stage) = masked_result {
        timer0::stop_and_clear();
        NVIC::mask(Interrupt::Timer0);
        return TestOutcome::fail(ErrorCode::InterruptNotDelivered, stage);
    }

    // Phase 2: restoring PRIMASK lets the pending interrupt enter the handler.
    let mut spins = 0u32;
    while !TIMER0_IRQ_SEEN.load(Ordering::SeqCst) {
        if spins >= 5_000_000 {
            timer0::stop_and_clear();
            NVIC::mask(Interrupt::Timer0);
            return TestOutcome::fail(ErrorCode::InterruptNotDelivered, 2);
        }
        spins += 1;
        asm::nop();
    }

    let count = TIMER0_IRQ_COUNT.load(Ordering::SeqCst);
    let latched = timer0::int_status();
    NVIC::mask(Interrupt::Timer0);
    if count != 1 {
        return TestOutcome::fail(ErrorCode::InterruptNotDelivered, 3);
    }
    if latched {
        return TestOutcome::fail(ErrorCode::InterruptSourceStuck, 0);
    }
    TestOutcome::Passed
}
