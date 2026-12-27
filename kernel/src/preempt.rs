//! Hardware-independent scheduling state for preemptive tasks.
//!
//! [`PreemptScheduler`] wraps [`Schedule`] with a saved stack pointer per task
//! and tracks the currently running task. Architecture code saves/restores the
//! register context and calls into this type to choose the next task. There is
//! no `unsafe` here and no hardware dependency.

use crate::diag::{ErrorCode, KernelError, DIAGNOSTICS};
use crate::scheduler::{RegisterError, Schedule};
use crate::stack::{StackBounds, StackCheckError};
use crate::task::{TaskAction, TaskId, TaskState};
use crate::time::Tick;

/// Scheduling state, saved stack pointers, and stack bounds for up to `N`
/// preemptive tasks.
pub struct PreemptScheduler<const N: usize> {
    schedule: Schedule<N>,
    saved_sp: [u32; N],
    bounds: [Option<StackBounds>; N],
    current: Option<TaskId>,
}

impl<const N: usize> PreemptScheduler<N> {
    /// Creates an empty preemptive scheduler.
    pub const fn new() -> Self {
        Self {
            schedule: Schedule::new(),
            saved_sp: [0; N],
            bounds: [None; N],
            current: None,
        }
    }

    /// Registers a task with the initial stack pointer produced by
    /// [`crate::context::write_initial_frame`] and the bounds of its stack.
    pub fn register(
        &mut self,
        initial_sp: u32,
        bounds: StackBounds,
    ) -> Result<TaskId, RegisterError> {
        let id = self.schedule.register()?;
        self.saved_sp[id.index()] = initial_sp;
        self.bounds[id.index()] = Some(bounds);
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

    /// Selects the first `Ready` task and returns its ID and initial stack
    /// pointer.
    pub fn start(&mut self) -> Option<(TaskId, u32)> {
        let id = self.schedule.pick_next()?;
        self.current = Some(id);
        Some((id, self.saved_sp[id.index()]))
    }

    /// Saves the current task's stack pointer, applies `action` to it, and
    /// selects the next `Ready` task in round-robin order.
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

        let Some(next) = self.schedule.pick_next() else {
            self.current = None;
            return None;
        };
        self.current = Some(next);
        Some((next, self.saved_sp[next.index()]))
    }

    /// Selects a ready task when switching away from an idle context.
    ///
    /// No task action is applied: idle is not a registered task. Expired
    /// sleepers are woken using `now` before selection. Returns `None` if no
    /// task is ready, in which case `current` stays `None`.
    pub fn switch_from_idle(&mut self, now: Tick) -> Option<(TaskId, u32)> {
        self.schedule.wake_expired(now);

        let Some(next) = self.schedule.pick_next() else {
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
            .register(0x2000_1000, bounds(0x2000_0000))
            .unwrap();
        let second = scheduler
            .register(0x2000_2000, bounds(0x2000_0000))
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
        assert!(scheduler.register(0x1000, bounds(0)).is_ok());
        assert_eq!(
            scheduler.register(0x2000, bounds(0)),
            Err(RegisterError::Full)
        );
    }

    #[test]
    fn register_records_stack_bounds() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let first_bounds = StackBounds::new(0x2000_0000, 0x2000_1000).unwrap();
        let second_bounds = StackBounds::new(0x2000_2000, 0x2000_3000).unwrap();
        let first = scheduler.register(0x2000_0F00, first_bounds).unwrap();
        let second = scheduler.register(0x2000_2F00, second_bounds).unwrap();
        assert_eq!(scheduler.bounds(first), Some(first_bounds));
        assert_eq!(scheduler.bounds(second), Some(second_bounds));
        assert_eq!(scheduler.bounds(TaskId::from_index(2)), None);
    }

    #[test]
    fn check_stack_detects_corrupted_canary_and_out_of_bounds_sp() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let bounds = StackBounds::new(0x2000_0000, 0x2000_1000).unwrap();
        let task = scheduler.register(0x2000_0F00, bounds).unwrap();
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
        let first = scheduler.register(0x1000, bounds(0)).unwrap();
        let second = scheduler.register(0x2000, bounds(0)).unwrap();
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
        let first = scheduler.register(0x1000, bounds(0)).unwrap();
        let second = scheduler.register(0x2000, bounds(0)).unwrap();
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
}
