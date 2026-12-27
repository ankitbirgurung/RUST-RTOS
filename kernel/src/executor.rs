//! Minimal cooperative executor (compatibility path).
//!
//! The preemptive scheduler in [`crate::preempt`] is the main scheduling API.
//! This executor remains supported and unchanged: it owns a fixed-capacity
//! [`Scheduler`] and drives registered
//! tasks one poll at a time in round-robin order. Task code always runs in
//! thread context with interrupts enabled. Interrupt handlers communicate
//! through an [`IrqSignal`] mailbox, which the executor drains while
//! scheduling; no task code runs in an interrupt handler.
//!
//! Every scheduling pass updates the kernel-wide [`DIAGNOSTICS`] counters so
//! runtime diagnostics can report scheduler, idle, timer, and notification
//! activity without accessing scheduler internals.

use crate::diag::{ErrorCode, KernelError, DIAGNOSTICS};
use crate::notification::IrqSignal;
use crate::platform::Platform;
use crate::scheduler::Scheduler;
use crate::task::{Task, TaskId, TaskState};
use crate::time::Clock;

pub use crate::scheduler::RegisterError;

/// Result of one executor scheduling pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepOutcome {
    /// The task with this ID was polled once.
    Ran(TaskId),
    /// No tasks are registered.
    NoTasks,
    /// At least one task is registered and all of them are completed.
    AllComplete,
    /// An internal scheduler invariant failed. The error has been recorded in
    /// [`DIAGNOSTICS`]; this cannot happen through the public task API and
    /// indicates a kernel bug.
    KernelError(KernelError),
}

/// Cooperative executor with capacity for `N` statically borrowed tasks.
///
/// `N` is a compile-time capacity. Registration returns
/// [`RegisterError::Full`] instead of growing or allocating. The executor
/// stores `&mut dyn Task` references; it never allocates task objects or
/// stacks.
pub struct Executor<'a, const N: usize> {
    scheduler: Scheduler<'a, N>,
}

impl<'a, const N: usize> Executor<'a, N> {
    /// Creates an empty executor with capacity for `N` tasks.
    pub const fn new() -> Self {
        Self {
            scheduler: Scheduler::new(),
        }
    }

    /// Registers a statically borrowed task.
    ///
    /// Registration order determines task IDs. If all `N` slots are occupied,
    /// the executor is unchanged and [`RegisterError::Full`] is returned.
    pub fn register(&mut self, task: &'a mut dyn Task) -> Result<TaskId, RegisterError> {
        let result = self.scheduler.register(task);
        if result.is_ok() {
            self.refresh_diagnostics();
        }
        result
    }

    /// Returns the state of a registered task, or `None` for an empty or
    /// out-of-range slot.
    pub fn task_state(&self, id: TaskId) -> Option<TaskState> {
        self.scheduler.state(id)
    }

    /// Delivers a notification from thread context.
    ///
    /// This is a convenience for code that is not an interrupt handler. ISRs
    /// must use [`IrqSignal::notify`] instead, so task state is only modified
    /// by the executor. Returns `true` if the notification was accepted.
    pub fn notify<P: Platform>(&mut self, platform: &P, id: TaskId) -> bool {
        let accepted = platform.critical_section(|| self.scheduler.notify(id));
        if accepted {
            DIAGNOSTICS.record_notification();
        }
        self.refresh_diagnostics();
        accepted
    }

    /// Runs one scheduling pass, entering interrupt-driven idle if no task is
    /// ready.
    ///
    /// The pass performs the following steps:
    ///
    /// 1. Under a critical section, drain ISR signals, expire sleep deadlines,
    ///    and select the next ready task in round-robin order.
    /// 2. If no task is ready but active tasks remain, wait for an interrupt
    ///    with interrupts masked, then recheck from step 1. A pending
    ///    interrupt wakes `WFI` even while masked, so no wake-up can be lost
    ///    between the readiness check and entering idle.
    /// 3. Poll the selected task once **outside** the critical section and
    ///    apply its action under a short critical section.
    ///
    /// Returns [`StepOutcome::NoTasks`] for an empty executor or
    /// [`StepOutcome::AllComplete`] when no unfinished task remains. Otherwise
    /// it returns [`StepOutcome::Ran`] after one task poll.
    pub fn step<P: Platform, C: Clock>(
        &mut self,
        platform: &P,
        clock: &C,
        signals: &IrqSignal<N>,
    ) -> StepOutcome {
        loop {
            let mut selected: Option<TaskId> = None;
            let mut terminal: Option<StepOutcome> = None;

            platform.critical_section(|| {
                // On the target, interrupts are masked here, so an ISR cannot
                // set a pending bit or the wake flag between these operations.
                // On the host, `has_wake` catches a signal that races in.
                signals.clear_wake();
                for index in 0..N {
                    let id = TaskId::from_index(index);
                    if signals.take(id) && self.scheduler.notify(id) {
                        DIAGNOSTICS.record_notification();
                    }
                }

                let now = clock.now();
                DIAGNOSTICS.set_timer_ticks(now);
                self.scheduler.wake_expired(now);

                if let Some(id) = self.scheduler.pick_next() {
                    selected = Some(id);
                    return;
                }

                if !self.scheduler.has_tasks() {
                    terminal = Some(StepOutcome::NoTasks);
                    return;
                }
                if !self.scheduler.has_active() {
                    terminal = Some(StepOutcome::AllComplete);
                    return;
                }

                if signals.has_wake() {
                    // A wake-up arrived after the drain (for example, from a
                    // simulated interrupt on the host): recheck without WFI.
                    return;
                }

                // No task is ready. Determine the next timer deadline (the
                // periodic SysTick wakes at least once per tick) and enter
                // WFI. WFI wakes on any pending interrupt even with PRIMASK
                // set, so a race before this instruction cannot put the core
                // to sleep past a wake-up.
                let next_deadline = self.scheduler.next_deadline(now);
                DIAGNOSTICS.set_current_task(None);
                DIAGNOSTICS.record_idle_wait();
                platform.wait_for_interrupt(next_deadline);
            });

            if let Some(id) = selected {
                self.refresh_diagnostics();
                DIAGNOSTICS.record_step();
                DIAGNOSTICS.record_poll();
                DIAGNOSTICS.set_current_task(Some(id));
                DIAGNOSTICS.set_last_task(Some(id));

                let poll_now = clock.now();
                // Task code runs with interrupts enabled, outside the critical
                // section, and only in thread context.
                let Some(action) = self.scheduler.poll(id, poll_now) else {
                    let error =
                        KernelError::new(ErrorCode::SchedulerInvalidState, id.index() as u32);
                    DIAGNOSTICS.record_error(error);
                    DIAGNOSTICS.set_current_task(None);
                    return StepOutcome::KernelError(error);
                };

                let mut apply_result = Ok(());
                platform.critical_section(|| {
                    apply_result = self.scheduler.apply(id, action, clock.now());
                    self.refresh_diagnostics();
                });
                DIAGNOSTICS.set_current_task(None);
                if let Err(error) = apply_result {
                    DIAGNOSTICS.record_error(error);
                    return StepOutcome::KernelError(error);
                }
                return StepOutcome::Ran(id);
            }

            if let Some(outcome) = terminal {
                return outcome;
            }

            // WFI returned (or a wake raced in): recheck readiness.
        }
    }

    /// Runs tasks until the executor is empty or every registered task has
    /// completed.
    ///
    /// The firmware calls this once from `main`; it never returns
    /// while any task is active. A scheduler invariant failure also returns so
    /// the caller can report it.
    pub fn run<P: Platform, C: Clock>(&mut self, platform: &P, clock: &C, signals: &IrqSignal<N>) {
        loop {
            match self.step(platform, clock, signals) {
                StepOutcome::Ran(_) => {}
                StepOutcome::NoTasks | StepOutcome::AllComplete | StepOutcome::KernelError(_) => {
                    return;
                }
            }
        }
    }

    /// Copies the current scheduler state into the diagnostics block.
    fn refresh_diagnostics(&self) {
        DIAGNOSTICS.set_task_count(self.scheduler.task_count() as u32);
        DIAGNOSTICS.set_pending_notifications(self.scheduler.pending_notifications());
        for index in 0..N {
            let id = TaskId::from_index(index);
            DIAGNOSTICS.set_task_state(index, self.scheduler.state(id));
        }
    }
}

impl<const N: usize> Default for Executor<'_, N> {
    fn default() -> Self {
        Self::new()
    }
}
