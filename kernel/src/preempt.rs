//! Hardware-independent scheduling state for preemptive tasks.
//!
//! [`PreemptScheduler`] wraps [`Schedule`] with a saved stack pointer, stack
//! bounds, and a fixed priority per task, and tracks the currently running
//! task. The highest-priority `Ready` task runs first; equal priorities rotate
//! round-robin. The built-in idle context is selected only when no task is
//! ready, so idle is below every task priority including
//! [`LOWEST_PRIORITY`]. Architecture code saves/restores the register context
//! and calls into this type to choose the next task. There is no `unsafe` here
//! and no hardware dependency.

use crate::diag::{ErrorCode, KernelError, DIAGNOSTICS};
use crate::scheduler::{RegisterError, Schedule};
use crate::stack::{StackBounds, StackCheckError};
use crate::task::{TaskAction, TaskId, TaskState};
use crate::time::Tick;

/// Fixed preemptive task priority. A larger numeric value is a higher
/// priority.
pub type Priority = u8;

/// Lowest task priority. A task at this priority still runs before idle.
pub const LOWEST_PRIORITY: Priority = 0;

/// Priority used when a caller does not request a specific priority.
pub const DEFAULT_PRIORITY: Priority = LOWEST_PRIORITY;

/// Scheduling state, saved stack pointers, stack bounds, and fixed priorities
/// for up to `N` preemptive tasks.
pub struct PreemptScheduler<const N: usize> {
    schedule: Schedule<N>,
    saved_sp: [u32; N],
    bounds: [Option<StackBounds>; N],
    priority: [Priority; N],
    current: Option<TaskId>,
}

impl<const N: usize> PreemptScheduler<N> {
    /// Creates an empty preemptive scheduler.
    pub const fn new() -> Self {
        Self {
            schedule: Schedule::new(),
            saved_sp: [0; N],
            bounds: [None; N],
            priority: [DEFAULT_PRIORITY; N],
            current: None,
        }
    }

    /// Registers a task with the initial stack pointer produced by
    /// [`crate::context::write_initial_frame`], the bounds of its stack, and
    /// its fixed priority.
    pub fn register(
        &mut self,
        initial_sp: u32,
        bounds: StackBounds,
        priority: Priority,
    ) -> Result<TaskId, RegisterError> {
        let id = self.schedule.register()?;
        self.saved_sp[id.index()] = initial_sp;
        self.bounds[id.index()] = Some(bounds);
        self.priority[id.index()] = priority;
        Ok(id)
    }

    /// Returns the currently running task, if any.
    pub fn current(&self) -> Option<TaskId> {
        self.current
    }

    /// Returns a task's lifecycle state.
    pub fn state(&self, id: TaskId) -> Option<TaskState> {
        self.schedule.state(id)
    }

    /// Returns the saved stack pointer for a registered task.
    pub fn saved_sp(&self, id: TaskId) -> Option<u32> {
        self.schedule.state(id).map(|_| self.saved_sp[id.index()])
    }

    /// Returns the recorded stack bounds for a registered task.
    pub fn bounds(&self, id: TaskId) -> Option<StackBounds> {
        self.schedule
            .state(id)
            .and_then(|_| self.bounds[id.index()])
    }

    /// Returns the fixed priority of a registered task.
    pub fn priority(&self, id: TaskId) -> Option<Priority> {
        self.schedule.state(id).map(|_| self.priority[id.index()])
    }

    fn pick_next(&mut self) -> Option<TaskId> {
        let priority = &self.priority;
        self.schedule
            .pick_next_with_priority(|index| priority[index])
    }

    /// Checks a registered task's saved stack pointer and canary value against
    /// its recorded stack bounds.
    ///
    /// Returns `None` if `id` is not registered. The architecture reads the
    /// canary from the stack and calls this on every context switch; this
    /// detects overflow only after the stack has already been corrupted.
    pub fn check_stack(
        &self,
        id: TaskId,
        sp: u32,
        canary: u32,
    ) -> Option<Result<(), StackCheckError>> {
        self.bounds(id).map(|bounds| bounds.check(sp, canary))
    }

    /// Selects the highest-priority `Ready` task and returns its ID and
    /// initial stack pointer. Equal priorities are considered in round-robin
    /// order.
    pub fn start(&mut self) -> Option<(TaskId, u32)> {
        let id = self.pick_next()?;
        self.current = Some(id);
        Some((id, self.saved_sp[id.index()]))
    }

    /// Saves the current task's stack pointer, applies `action` to it, and
    /// selects the highest-priority `Ready` task, round-robin among equal
    /// priorities.
    ///
    /// Returns the next task's ID and saved stack pointer. If no task is
    /// ready, `None` is returned and `current` becomes `None` so the caller can
    /// run an idle context until a sleeping task wakes.
    pub fn switch(
        &mut self,
        current_sp: u32,
        action: TaskAction,
        now: Tick,
    ) -> Option<(TaskId, u32)> {
        if let Some(id) = self.current {
            self.saved_sp[id.index()] = current_sp;
            if let Err(error) = self.schedule.apply(id, action, now) {
                DIAGNOSTICS.record_error(error);
            }
        }
        self.schedule.wake_expired(now);

        let Some(next) = self.pick_next() else {
            self.current = None;
            return None;
        };
        self.current = Some(next);
        Some((next, self.saved_sp[next.index()]))
    }

    /// Selects a ready task when switching away from an idle context.
    ///
    /// No task action is applied: idle is not a registered task. Expired
    /// sleepers are woken using `now` before selection; the highest-priority
    /// ready task wins, round-robin among equal priorities. Returns `None` if
    /// no task is ready, in which case `current` stays `None`.
    pub fn switch_from_idle(&mut self, now: Tick) -> Option<(TaskId, u32)> {
        self.schedule.wake_expired(now);

        let Some(next) = self.pick_next() else {
            self.current = None;
            return None;
        };
        self.current = Some(next);
        Some((next, self.saved_sp[next.index()]))
    }

    /// Records a scheduler invariant error in diagnostics.
    pub fn record_error(&self, code: ErrorCode, detail: u32) {
        DIAGNOSTICS.record_error(KernelError::new(code, detail));
    }
}

impl<const N: usize> Default for PreemptScheduler<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stack::STACK_CANARY;

    fn bounds(low: u32) -> StackBounds {
        StackBounds::new(low, low + 0x4000).unwrap()
    }

    #[test]
    fn start_and_switch_rotate_tasks_and_track_stack_pointers() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let first = scheduler
            .register(0x2000_1000, bounds(0x2000_0000), DEFAULT_PRIORITY)
            .unwrap();
        let second = scheduler
            .register(0x2000_2000, bounds(0x2000_0000), DEFAULT_PRIORITY)
            .unwrap();

        let (id, sp) = scheduler.start().unwrap();
        assert_eq!(id, first);
        assert_eq!(sp, 0x2000_1000);
        assert_eq!(scheduler.current(), Some(first));
        assert_eq!(scheduler.state(first), Some(TaskState::Running));

        let (id, sp) = scheduler
            .switch(0x2000_0F00, TaskAction::Yield, 10)
            .unwrap();
        assert_eq!(id, second);
        assert_eq!(sp, 0x2000_2000);
        assert_eq!(scheduler.saved_sp(first), Some(0x2000_0F00));
        assert_eq!(scheduler.state(first), Some(TaskState::Ready));
        assert_eq!(scheduler.state(second), Some(TaskState::Running));

        let (id, sp) = scheduler
            .switch(0x2000_1F00, TaskAction::Yield, 11)
            .unwrap();
        assert_eq!(id, first);
        assert_eq!(sp, 0x2000_0F00);
        assert_eq!(scheduler.saved_sp(second), Some(0x2000_1F00));
    }

    #[test]
    fn capacity_and_empty_start_are_reported() {
        let mut scheduler = PreemptScheduler::<1>::new();
        assert_eq!(scheduler.start(), None);
        assert!(scheduler
            .register(0x1000, bounds(0), DEFAULT_PRIORITY)
            .is_ok());
        assert_eq!(
            scheduler.register(0x2000, bounds(0), DEFAULT_PRIORITY),
            Err(RegisterError::Full)
        );
    }

    #[test]
    fn register_records_stack_bounds() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let first_bounds = StackBounds::new(0x2000_0000, 0x2000_1000).unwrap();
        let second_bounds = StackBounds::new(0x2000_2000, 0x2000_3000).unwrap();
        let first = scheduler.register(0x2000_0F00, first_bounds, 7).unwrap();
        let second = scheduler.register(0x2000_2F00, second_bounds, 3).unwrap();
        assert_eq!(scheduler.bounds(first), Some(first_bounds));
        assert_eq!(scheduler.bounds(second), Some(second_bounds));
        assert_eq!(scheduler.bounds(TaskId::from_index(2)), None);
        assert_eq!(scheduler.priority(first), Some(7));
        assert_eq!(scheduler.priority(second), Some(3));
        assert_eq!(scheduler.priority(TaskId::from_index(2)), None);
    }

    #[test]
    fn check_stack_detects_corrupted_canary_and_out_of_bounds_sp() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let bounds = StackBounds::new(0x2000_0000, 0x2000_1000).unwrap();
        let task = scheduler
            .register(0x2000_0F00, bounds, DEFAULT_PRIORITY)
            .unwrap();
        let unregistered = TaskId::from_index(1);

        assert_eq!(
            scheduler.check_stack(task, 0x2000_0E00, STACK_CANARY),
            Some(Ok(()))
        );
        assert_eq!(
            scheduler.check_stack(task, 0x2000_0E00, STACK_CANARY ^ 1),
            Some(Err(StackCheckError::CanaryCorrupted))
        );
        assert_eq!(
            scheduler.check_stack(task, 0x2000_0000, STACK_CANARY),
            Some(Err(StackCheckError::StackPointerOutOfBounds))
        );
        assert_eq!(
            scheduler.check_stack(task, 0x2000_1000, STACK_CANARY),
            Some(Err(StackCheckError::StackPointerOutOfBounds))
        );
        assert_eq!(
            scheduler.check_stack(unregistered, 0x2000_0E00, STACK_CANARY),
            None
        );
    }

    #[test]
    fn sleep_actions_expire_with_deadlines() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let first = scheduler
            .register(0x1000, bounds(0), DEFAULT_PRIORITY)
            .unwrap();
        let second = scheduler
            .register(0x2000, bounds(0), DEFAULT_PRIORITY)
            .unwrap();
        assert_eq!(scheduler.start().unwrap().0, first);
        let (id, _) = scheduler
            .switch(0x0F00, TaskAction::Sleep { ticks: 5 }, 10)
            .unwrap();
        assert_eq!(id, second);
        assert_eq!(scheduler.state(first), Some(TaskState::Sleeping));

        let (id, sp) = scheduler.switch(0x1F00, TaskAction::Yield, 12).unwrap();
        assert_eq!(id, second);
        assert_eq!(sp, 0x1F00);

        let (id, sp) = scheduler.switch(0x1E00, TaskAction::Yield, 15).unwrap();
        assert_eq!(id, first);
        assert_eq!(sp, 0x0F00);
        assert_eq!(scheduler.state(first), Some(TaskState::Running));
    }

    #[test]
    fn all_sleeping_selects_idle_and_wakes_at_real_tick() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let first = scheduler
            .register(0x1000, bounds(0), DEFAULT_PRIORITY)
            .unwrap();
        let second = scheduler
            .register(0x2000, bounds(0), DEFAULT_PRIORITY)
            .unwrap();
        assert_eq!(scheduler.start().unwrap().0, first);

        let (id, _) = scheduler
            .switch(0x0F00, TaskAction::Sleep { ticks: 5 }, 10)
            .unwrap();
        assert_eq!(id, second);

        assert_eq!(
            scheduler.switch(0x1F00, TaskAction::Sleep { ticks: 3 }, 10),
            None
        );
        assert_eq!(scheduler.current(), None);
        assert_eq!(scheduler.state(first), Some(TaskState::Sleeping));
        assert_eq!(scheduler.state(second), Some(TaskState::Sleeping));

        assert_eq!(scheduler.switch_from_idle(12), None);
        assert_eq!(scheduler.current(), None);
        assert_eq!(scheduler.switch_from_idle(13), Some((second, 0x1F00)));
        assert_eq!(scheduler.current(), Some(second));
        assert_eq!(scheduler.state(second), Some(TaskState::Running));

        assert_eq!(scheduler.switch_from_idle(15), Some((first, 0x0F00)));
        assert_eq!(scheduler.current(), Some(first));
    }

    #[test]
    fn highest_priority_ready_task_runs_first_and_preempts_lower_on_wake() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let low = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let high = scheduler.register(0x2000, bounds(0), 2).unwrap();
        let mid = scheduler.register(0x3000, bounds(0), 1).unwrap();

        // High was registered after low but starts first.
        assert_eq!(scheduler.start(), Some((high, 0x2000)));

        // High sleeps, so the highest ready priority (mid) runs next.
        assert_eq!(
            scheduler
                .switch(0x1F00, TaskAction::Sleep { ticks: 5 }, 10)
                .unwrap()
                .0,
            mid
        );
        // Mid sleeps too, so the lowest-priority task finally runs.
        assert_eq!(
            scheduler
                .switch(0x2F00, TaskAction::Sleep { ticks: 5 }, 10)
                .unwrap()
                .0,
            low
        );
        // Low remains the only ready task on yield.
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 12).unwrap().0,
            low
        );
        // At tick 15 both sleepers wake; high priority preempts low.
        let (id, sp) = scheduler.switch(0x0E00, TaskAction::Yield, 15).unwrap();
        assert_eq!(id, high);
        assert_eq!(sp, 0x1F00);
        assert_eq!(scheduler.state(low), Some(TaskState::Ready));
        assert_eq!(scheduler.state(mid), Some(TaskState::Ready));
        assert_eq!(scheduler.state(high), Some(TaskState::Running));
    }

    #[test]
    fn equal_priorities_rotate_round_robin() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let first = scheduler.register(0x1000, bounds(0), 1).unwrap();
        let second = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let low = scheduler
            .register(0x3000, bounds(0), LOWEST_PRIORITY)
            .unwrap();

        assert_eq!(scheduler.start().unwrap().0, first);
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 1).unwrap().0,
            second
        );
        assert_eq!(
            scheduler.switch(0x1F00, TaskAction::Yield, 1).unwrap().0,
            first
        );
        // While first sleeps, second runs; low still waits while second is ready.
        assert_eq!(
            scheduler
                .switch(0x0E00, TaskAction::Sleep { ticks: 5 }, 2)
                .unwrap()
                .0,
            second
        );
        assert_eq!(
            scheduler
                .switch(0x1E00, TaskAction::Sleep { ticks: 5 }, 2)
                .unwrap()
                .0,
            low
        );
    }

    #[test]
    fn priority_zero_task_runs_before_idle_and_idle_wakes_highest_priority() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let low = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let high = scheduler.register(0x2000, bounds(0), 1).unwrap();

        assert_eq!(scheduler.start().unwrap().0, high);
        assert_eq!(
            scheduler
                .switch(0x1F00, TaskAction::Sleep { ticks: 5 }, 10)
                .unwrap()
                .0,
            low
        );
        // Even priority 0 runs while ready; idle is selected only when every
        // task is sleeping.
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 11).unwrap().0,
            low
        );
        assert_eq!(
            scheduler.switch(0x0E00, TaskAction::Sleep { ticks: 5 }, 12),
            None
        );
        assert_eq!(scheduler.switch_from_idle(14), None);
        assert_eq!(scheduler.switch_from_idle(15), Some((high, 0x1F00)));
        // Low wakes at 17 and runs when high sleeps again.
        assert_eq!(
            scheduler
                .switch(0x1E00, TaskAction::Sleep { ticks: 5 }, 17)
                .unwrap()
                .0,
            low
        );
    }
}
