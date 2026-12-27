//! Shared simulated clock and platform for host-side runtime tests.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kernel::{Clock, Platform, Tick};

/// Deterministic simulated monotonic clock.
///
/// Cloning a `SimClock` yields another handle to the same counter, so a test
/// can move a handle into the simulated interrupt callback while keeping one
/// for assertions.
#[derive(Clone)]
pub struct SimClock {
    now: Rc<Cell<Tick>>,
}

impl SimClock {
    pub fn new(now: Tick) -> Self {
        Self {
            now: Rc::new(Cell::new(now)),
        }
    }

    pub fn advance(&self, ticks: u32) {
        self.now.set(self.now.get().wrapping_add(ticks));
    }

    pub fn set(&self, now: Tick) {
        self.now.set(now);
    }

    pub fn now(&self) -> Tick {
        self.now.get()
    }
}

impl Default for SimClock {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Clock for SimClock {
    fn now(&self) -> Tick {
        self.now.get()
    }
}

/// Simulated platform that counts critical sections and idle waits.
///
/// `on_wait` is invoked each time the executor enters `WFI`. A test can use it
/// to advance a simulated clock or post an interrupt-style notification, which
/// is how the idle path makes progress without real hardware.
type WaitCallback = Box<dyn FnMut(Option<Tick>)>;

#[derive(Default)]
pub struct TestPlatform {
    waits: Cell<u32>,
    critical_sections: Cell<u32>,
    wait_deadlines: RefCell<Vec<Option<Tick>>>,
    on_wait: RefCell<Option<WaitCallback>>,
}

impl TestPlatform {
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs a simulated interrupt source run on each idle wait. The
    /// callback receives the next timer deadline passed by the executor.
    pub fn set_on_wait(&self, callback: impl FnMut(Option<Tick>) + 'static) {
        *self.on_wait.borrow_mut() = Some(Box::new(callback));
    }

    pub fn wait_count(&self) -> u32 {
        self.waits.get()
    }

    pub fn critical_section_count(&self) -> u32 {
        self.critical_sections.get()
    }

    /// Returns the deadline argument of every idle wait, in call order.
    pub fn wait_deadlines(&self) -> Vec<Option<Tick>> {
        self.wait_deadlines.borrow().clone()
    }
}

impl Platform for TestPlatform {
    fn critical_section<R, F: FnOnce() -> R>(&self, f: F) -> R {
        self.critical_sections
            .set(self.critical_sections.get().wrapping_add(1));
        // Host tests are single-threaded and deterministic, so masking is a
        // no-op apart from the count.
        f()
    }

    fn wait_for_interrupt(&self, next_deadline: Option<Tick>) {
        self.waits.set(self.waits.get().wrapping_add(1));
        self.wait_deadlines.borrow_mut().push(next_deadline);
        if let Some(callback) = self.on_wait.borrow_mut().as_mut() {
            callback(next_deadline);
        }
    }
}
