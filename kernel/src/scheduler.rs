//! Deterministic round-robin scheduler state and task storage.
//!
//! The scheduler owns the statically sized task table. It has no knowledge of
//! hardware, clocks, or interrupts: the executor passes in a time snapshot and
//! applies the actions returned by tasks.

use crate::diag::{ErrorCode, KernelError};
use crate::task::{Task, TaskAction, TaskContext, TaskId, TaskState};
use crate::time::{deadline_after, has_reached, Tick};

/// Error returned when a task cannot be registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegisterError {
    /// All `N` task slots are occupied.
    Full,
}

pub(crate) struct TaskSlot<'a> {
    task: Option<&'a mut dyn Task>,
    state: TaskState,
    deadline: Tick,
    notified: bool,
}

impl<'a> TaskSlot<'a> {
    const fn empty() -> Self {
        Self {
            task: None,
            state: TaskState::Completed,
            deadline: 0,
            notified: false,
        }
    }

    fn is_occupied(&self) -> bool {
        self.task.is_some()
    }
}

pub(crate) struct Scheduler<'a, const N: usize> {
    slots: [TaskSlot<'a>; N],
    cursor: usize,
}

impl<'a, const N: usize> Scheduler<'a, N> {
    pub(crate) const fn new() -> Self {
        Self {
            slots: [const { TaskSlot::empty() }; N],
            cursor: 0,
        }
    }

    /// Registers `task` in the first free slot.
    ///
    /// The returned ID is the slot index. If all slots are occupied, no state
    /// is changed and [`RegisterError::Full`] is returned.
    pub(crate) fn register(&mut self, task: &'a mut dyn Task) -> Result<TaskId, RegisterError> {
        let Some(index) = self.slots.iter().position(|slot| !slot.is_occupied()) else {
            return Err(RegisterError::Full);
        };

        self.slots[index] = TaskSlot {
            task: Some(task),
            state: TaskState::Ready,
            deadline: 0,
            notified: false,
        };
        Ok(TaskId::from_index(index))
    }

    pub(crate) fn state(&self, id: TaskId) -> Option<TaskState> {
        let slot = self.slots.get(id.index())?;
        slot.is_occupied().then_some(slot.state)
    }

    pub(crate) fn has_tasks(&self) -> bool {
        self.slots.iter().any(TaskSlot::is_occupied)
    }

    pub(crate) fn has_active(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| slot.is_occupied() && slot.state != TaskState::Completed)
    }

    /// Number of occupied task slots, including completed tasks.
    pub(crate) fn task_count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_occupied()).count()
    }

    /// Number of registered tasks with a pending notification flag.
    pub(crate) fn pending_notifications(&self) -> u32 {
        self.slots
            .iter()
            .filter(|slot| slot.is_occupied() && slot.notified)
            .count() as u32
    }

    /// Applies a notification to a registered, unfinished task.
    ///
    /// - `Waiting` becomes `Ready` with a pending notification.
    /// - `Sleeping` wakes and records a pending notification.
    /// - `Ready`/`Running` records a pending notification.
    /// - `Completed` and unregistered IDs are rejected.
    pub(crate) fn notify(&mut self, id: TaskId) -> bool {
        let Some(slot) = self.slots.get_mut(id.index()) else {
            return false;
        };
        if !slot.is_occupied() {
            return false;
        }

        match slot.state {
            TaskState::Waiting | TaskState::Sleeping => {
                slot.notified = true;
                slot.state = TaskState::Ready;
            }
            TaskState::Ready | TaskState::Running => slot.notified = true,
            TaskState::Completed => return false,
        }
        true
    }

    /// Returns the earliest deadline among sleeping tasks, if any.
    ///
    /// Deadlines are compared relative to `now` with wraparound-safe signed
    /// differences. Every armed deadline is at most [`MAX_SLEEP_TICKS`] away,
    /// so a deadline just after the `u32` wrap sorts before one later in the
    /// same future window.
    ///
    /// [`MAX_SLEEP_TICKS`]: crate::time::MAX_SLEEP_TICKS
    pub(crate) fn next_deadline(&self, now: Tick) -> Option<Tick> {
        let mut earliest: Option<Tick> = None;
        for slot in &self.slots {
            if !slot.is_occupied() || slot.state != TaskState::Sleeping {
                continue;
            }
            earliest = Some(match earliest {
                None => slot.deadline,
                Some(current) => {
                    let candidate_delta = slot.deadline.wrapping_sub(now) as i32;
                    let current_delta = current.wrapping_sub(now) as i32;
                    if candidate_delta < current_delta {
                        slot.deadline
                    } else {
                        current
                    }
                }
            });
        }
        earliest
    }

    /// Moves every sleeping task whose deadline has been reached to `Ready`.
    pub(crate) fn wake_expired(&mut self, now: Tick) {
        for slot in &mut self.slots {
            if slot.is_occupied()
                && slot.state == TaskState::Sleeping
                && has_reached(now, slot.deadline)
            {
                slot.state = TaskState::Ready;
            }
        }
    }

    /// Selects the next `Ready` task in round-robin order and marks it
    /// `Running`.
    pub(crate) fn pick_next(&mut self) -> Option<TaskId> {
        if N == 0 {
            return None;
        }

        for offset in 0..N {
            let index = (self.cursor + offset) % N;
            let slot = &mut self.slots[index];
            if slot.is_occupied() && slot.state == TaskState::Ready {
                slot.state = TaskState::Running;
                self.cursor = (index + 1) % N;
                return Some(TaskId::from_index(index));
            }
        }
        None
    }

    /// Polls the task selected by [`Self::pick_next`].
    ///
    /// The task runs outside any critical section; the caller must have marked
    /// it `Running` first. Returns `None` if `id` does not refer to a task that
    /// is currently `Running`, so an internal executor error cannot silently
    /// masquerade as a task action.
    pub(crate) fn poll(&mut self, id: TaskId, now: Tick) -> Option<TaskAction> {
        let slot = self.slots.get_mut(id.index())?;
        if !slot.is_occupied() || slot.state != TaskState::Running {
            return None;
        }
        let task = slot.task.as_mut()?;
        let mut ctx = TaskContext::new(now, &mut slot.notified);
        Some(task.poll(&mut ctx))
    }

    /// Applies the action returned by a task that was `Running`.
    ///
    /// Returns a structured error instead of silently ignoring an unknown task
    /// ID or an action for a task that is not `Running`.
    pub(crate) fn apply(
        &mut self,
        id: TaskId,
        action: TaskAction,
        now: Tick,
    ) -> Result<(), KernelError> {
        let Some(slot) = self.slots.get_mut(id.index()) else {
            return Err(KernelError::new(
                ErrorCode::SchedulerInvalidSlot,
                id.index() as u32,
            ));
        };
        if !slot.is_occupied() || slot.state != TaskState::Running {
            return Err(KernelError::new(
                ErrorCode::SchedulerInvalidState,
                id.index() as u32,
            ));
        }

        match action {
            TaskAction::Yield => {
                slot.state = TaskState::Ready;
            }
            TaskAction::Sleep { ticks } => {
                if ticks == 0 {
                    // A zero-tick sleep is a yield: the task stays runnable.
                    slot.state = TaskState::Ready;
                } else {
                    // A pending notification is deliberately preserved. It
                    // does not veto sleeping, and it is still available when
                    // the task next runs (or wakes it early if it arrives
                    // after this point).
                    slot.deadline = deadline_after(now, ticks);
                    slot.state = TaskState::Sleeping;
                }
            }
            TaskAction::WaitNotification => {
                if slot.notified {
                    // The wait is satisfied immediately; consume the pending
                    // notification so a later wait can block normally.
                    slot.notified = false;
                    slot.state = TaskState::Ready;
                } else {
                    slot.state = TaskState::Waiting;
                }
            }
            TaskAction::Complete => {
                slot.state = TaskState::Completed;
                slot.notified = false;
                slot.deadline = 0;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::MAX_SLEEP_TICKS;

    struct YieldTask;

    impl Task for YieldTask {
        fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
            TaskAction::Yield
        }
    }

    struct FixedActionTask {
        action: TaskAction,
    }

    impl Task for FixedActionTask {
        fn poll(&mut self, _ctx: &mut TaskContext<'_>) -> TaskAction {
            self.action
        }
    }

    fn poll_and_apply<const N: usize>(scheduler: &mut Scheduler<'_, N>, id: TaskId, now: Tick) {
        let returned = scheduler.poll(id, now).expect("task must be running");
        scheduler
            .apply(id, returned, now)
            .expect("apply must succeed");
    }

    #[test]
    fn selected_task_is_running_until_action_is_applied() {
        let mut task = YieldTask;
        let mut scheduler = Scheduler::<1>::new();
        let id = scheduler.register(&mut task).unwrap();

        assert_eq!(scheduler.state(id), Some(TaskState::Ready));
        assert_eq!(scheduler.pick_next(), Some(id));
        assert_eq!(scheduler.state(id), Some(TaskState::Running));

        let action = scheduler.poll(id, 0).unwrap();
        scheduler.apply(id, action, 0).unwrap();
        assert_eq!(scheduler.state(id), Some(TaskState::Ready));
    }

    #[test]
    fn running_task_is_not_selected_twice() {
        let mut task = YieldTask;
        let mut scheduler = Scheduler::<1>::new();
        let id = scheduler.register(&mut task).unwrap();

        assert_eq!(scheduler.pick_next(), Some(id));
        assert_eq!(scheduler.pick_next(), None);
        assert_eq!(scheduler.state(id), Some(TaskState::Running));
    }

    #[test]
    fn registration_reports_capacity_exhaustion() {
        let mut first = YieldTask;
        let mut second = YieldTask;
        let mut scheduler = Scheduler::<2>::new();
        let first_id = scheduler.register(&mut first).unwrap();
        let second_id = scheduler.register(&mut second).unwrap();
        assert_eq!(first_id.index(), 0);
        assert_eq!(second_id.index(), 1);

        let mut third = YieldTask;
        assert_eq!(scheduler.register(&mut third), Err(RegisterError::Full));
    }

    #[test]
    fn apply_rejects_unknown_slot_and_non_running_task() {
        let mut task = YieldTask;
        let mut scheduler = Scheduler::<1>::new();
        let id = scheduler.register(&mut task).unwrap();

        assert_eq!(
            scheduler.apply(id, TaskAction::Yield, 0),
            Err(KernelError::new(ErrorCode::SchedulerInvalidState, 0))
        );
        assert_eq!(scheduler.state(id), Some(TaskState::Ready));

        assert_eq!(
            scheduler.apply(TaskId::from_index(5), TaskAction::Yield, 0),
            Err(KernelError::new(ErrorCode::SchedulerInvalidSlot, 5))
        );
    }

    #[test]
    fn poll_rejects_task_that_is_not_running() {
        let mut task = YieldTask;
        let mut scheduler = Scheduler::<1>::new();
        let id = scheduler.register(&mut task).unwrap();

        assert_eq!(scheduler.poll(id, 0), None);
        assert_eq!(scheduler.poll(TaskId::from_index(3), 0), None);
    }

    #[test]
    fn zero_tick_sleep_is_a_yield() {
        let mut task = FixedActionTask {
            action: TaskAction::Sleep { ticks: 0 },
        };
        let mut scheduler = Scheduler::<1>::new();
        let id = scheduler.register(&mut task).unwrap();
        assert_eq!(scheduler.pick_next(), Some(id));
        poll_and_apply(&mut scheduler, id, 10);

        assert_eq!(scheduler.state(id), Some(TaskState::Ready));
        assert_eq!(scheduler.next_deadline(10), None);
    }

    #[test]
    fn pending_notification_is_preserved_when_task_sleeps() {
        let mut task = FixedActionTask {
            action: TaskAction::Sleep { ticks: 10 },
        };
        let mut scheduler = Scheduler::<1>::new();
        let id = scheduler.register(&mut task).unwrap();

        assert!(scheduler.notify(id));
        assert_eq!(scheduler.pending_notifications(), 1);
        assert_eq!(scheduler.pick_next(), Some(id));
        poll_and_apply(&mut scheduler, id, 100);

        assert_eq!(scheduler.state(id), Some(TaskState::Sleeping));
        assert_eq!(scheduler.pending_notifications(), 1);
        assert_eq!(scheduler.next_deadline(100), Some(110));

        // The preserved notification wakes the sleeping task early.
        assert!(scheduler.notify(id));
        assert_eq!(scheduler.state(id), Some(TaskState::Ready));
        assert_eq!(scheduler.pending_notifications(), 1);
        assert_eq!(scheduler.next_deadline(100), None);
    }

    #[test]
    fn oversized_sleep_is_clamped_and_keeps_deadline_order() {
        let mut long = FixedActionTask {
            action: TaskAction::Sleep { ticks: u32::MAX },
        };
        let mut short = FixedActionTask {
            action: TaskAction::Sleep { ticks: 5 },
        };
        let mut scheduler = Scheduler::<2>::new();
        let long_id = scheduler.register(&mut long).unwrap();
        let short_id = scheduler.register(&mut short).unwrap();
        let start = 100;

        assert_eq!(scheduler.pick_next(), Some(long_id));
        poll_and_apply(&mut scheduler, long_id, start);
        assert_eq!(scheduler.pick_next(), Some(short_id));
        poll_and_apply(&mut scheduler, short_id, start);

        assert_eq!(scheduler.state(long_id), Some(TaskState::Sleeping));
        assert_eq!(scheduler.next_deadline(start), Some(start + 5));

        scheduler.wake_expired(start + 5);
        assert_eq!(scheduler.state(short_id), Some(TaskState::Ready));
        assert_eq!(scheduler.state(long_id), Some(TaskState::Sleeping));

        let expected_long_deadline = start.wrapping_add(MAX_SLEEP_TICKS);
        assert_eq!(
            scheduler.next_deadline(start + 5),
            Some(expected_long_deadline)
        );
        scheduler.wake_expired(expected_long_deadline - 1);
        assert_eq!(scheduler.state(long_id), Some(TaskState::Sleeping));
        scheduler.wake_expired(expected_long_deadline);
        assert_eq!(scheduler.state(long_id), Some(TaskState::Ready));
    }
}
