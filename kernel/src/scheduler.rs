//! Deterministic round-robin scheduling logic and cooperative task storage.
//!
//! [`Schedule`] owns the hardware-independent scheduling state: task states,
//! sleep deadlines, notification flags, and the round-robin cursor. It has no
//! knowledge of tasks, hardware, clocks, or interrupts: the caller supplies a
//! time snapshot and applies task actions. A preemptive scheduler can reuse
//! [`Schedule`] directly with its own task control blocks.
//!
//! [`Scheduler`] is the cooperative storage wrapper that pairs a [`Schedule`]
//! with statically borrowed `&mut dyn Task` references.

use crate::diag::{ErrorCode, KernelError};
use crate::task::{Task, TaskAction, TaskContext, TaskId, TaskState};
use crate::time::{deadline_after, has_reached, Tick};

/// Error returned when a task cannot be registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegisterError {
    /// All `N` task slots are occupied.
    Full,
}

#[derive(Clone, Copy)]
struct ScheduleSlot {
    state: TaskState,
    deadline: Tick,
    timed_wait: bool,
    notified: bool,
    occupied: bool,
}

impl ScheduleSlot {
    const fn empty() -> Self {
        // Unoccupied slots never expose their state; using the zero-valued
        // `Ready` discriminant keeps all-empty scheduler state in `.bss`.
        Self {
            state: TaskState::Ready,
            deadline: 0,
            timed_wait: false,
            notified: false,
            occupied: false,
        }
    }
}

/// Pure scheduling state for up to `N` tasks.
///
/// Tracks occupancy, lifecycle state, sleep deadlines, pending notification
/// flags, and the round-robin cursor. It does not store tasks or touch
/// hardware, so both the cooperative [`Scheduler`] and a future preemptive
/// scheduler can share the same rules.
pub struct Schedule<const N: usize> {
    slots: [ScheduleSlot; N],
    cursor: usize,
}

impl<const N: usize> Schedule<N> {
    /// Creates an empty schedule with capacity for `N` tasks.
    pub const fn new() -> Self {
        Self {
            slots: [ScheduleSlot::empty(); N],
            cursor: 0,
        }
    }

    /// Reserves the first free slot and marks it `Ready`.
    ///
    /// The returned ID is the slot index. If all slots are occupied, no state
    /// is changed and [`RegisterError::Full`] is returned. Slots are never
    /// reclaimed, including completed slots.
    pub fn register(&mut self) -> Result<TaskId, RegisterError> {
        let Some(index) = self.slots.iter().position(|slot| !slot.occupied) else {
            return Err(RegisterError::Full);
        };

        self.slots[index] = ScheduleSlot {
            state: TaskState::Ready,
            deadline: 0,
            timed_wait: false,
            notified: false,
            occupied: true,
        };
        Ok(TaskId::from_index(index))
    }

    /// Releases an occupied slot so a later [`Self::register`] can reuse it.
    ///
    /// Used by the preemptive scheduler after an exiting task has switched
    /// away. The cooperative executor never calls this, so its completed slots
    /// remain occupied. Returns `false` for an empty or out-of-range slot.
    pub(crate) fn free(&mut self, id: TaskId) -> bool {
        let Some(slot) = self.slots.get_mut(id.index()) else {
            return false;
        };
        if !slot.occupied {
            return false;
        }
        *slot = ScheduleSlot::empty();
        true
    }

    /// Returns the state of a registered task, or `None` for an empty or
    /// out-of-range slot.
    pub fn state(&self, id: TaskId) -> Option<TaskState> {
        let slot = self.slots.get(id.index())?;
        slot.occupied.then_some(slot.state)
    }

    /// Returns whether any slot is occupied, including completed tasks.
    pub fn has_tasks(&self) -> bool {
        self.slots.iter().any(|slot| slot.occupied)
    }

    /// Returns whether any occupied slot has not completed.
    pub fn has_active(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| slot.occupied && slot.state != TaskState::Completed)
    }

    /// Number of occupied task slots, including completed tasks.
    pub fn task_count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.occupied).count()
    }

    /// Number of registered tasks with a pending notification flag.
    pub fn pending_notifications(&self) -> u32 {
        self.slots
            .iter()
            .filter(|slot| slot.occupied && slot.notified)
            .count() as u32
    }

    /// Applies a notification to a registered, unfinished task.
    ///
    /// - `Waiting` becomes `Ready` with a pending notification.
    /// - `Sleeping` wakes and records a pending notification.
    /// - `Ready`/`Running` records a pending notification.
    /// - `Completed` and unregistered IDs are rejected.
    pub fn notify(&mut self, id: TaskId) -> bool {
        let Some(slot) = self.slots.get_mut(id.index()) else {
            return false;
        };
        if !slot.occupied {
            return false;
        }

        match slot.state {
            TaskState::Waiting | TaskState::Sleeping => {
                slot.notified = true;
                slot.state = TaskState::Ready;
                slot.timed_wait = false;
            }
            TaskState::Ready | TaskState::Running => slot.notified = true,
            TaskState::Completed => return false,
        }
        true
    }

    /// Returns the earliest deadline among sleeping and timed-waiting tasks,
    /// if any.
    ///
    /// Deadlines are compared relative to `now` with wraparound-safe signed
    /// differences. Every armed deadline is at most [`MAX_SLEEP_TICKS`] away,
    /// so a deadline just after the `u32` wrap sorts before one later in the
    /// same future window.
    ///
    /// [`MAX_SLEEP_TICKS`]: crate::time::MAX_SLEEP_TICKS
    pub fn next_deadline(&self, now: Tick) -> Option<Tick> {
        let mut earliest: Option<Tick> = None;
        for slot in &self.slots {
            let armed = slot.state == TaskState::Sleeping
                || (slot.state == TaskState::Waiting && slot.timed_wait);
            if !slot.occupied || !armed {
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

    /// Moves every sleeping task and every timed-waiting task whose deadline
    /// has been reached to `Ready`.
    ///
    /// A timed wait that expires still has its resource waiter bit set until
    /// the blocking primitive resumes and cleans it up; waiter selection only
    /// considers tasks that are still `Waiting`, so an expired task cannot be
    /// handed a resource after its timeout.
    pub fn wake_expired(&mut self, now: Tick) {
        for slot in &mut self.slots {
            if !slot.occupied {
                continue;
            }
            if slot.state == TaskState::Sleeping && has_reached(now, slot.deadline) {
                slot.state = TaskState::Ready;
            } else if slot.state == TaskState::Waiting
                && slot.timed_wait
                && has_reached(now, slot.deadline)
            {
                slot.state = TaskState::Ready;
                slot.timed_wait = false;
            }
        }
    }

    /// Selects the next `Ready` task in round-robin order and marks it
    /// `Running`.
    pub fn pick_next(&mut self) -> Option<TaskId> {
        if N == 0 {
            return None;
        }

        for offset in 0..N {
            let index = (self.cursor + offset) % N;
            let slot = &mut self.slots[index];
            if slot.occupied && slot.state == TaskState::Ready {
                slot.state = TaskState::Running;
                self.cursor = (index + 1) % N;
                return Some(TaskId::from_index(index));
            }
        }
        None
    }

    /// Selects the highest-priority `Ready` task and marks it `Running`.
    ///
    /// `priority_of` returns the priority of a slot index; a larger value is a
    /// higher priority. Ties are broken in round-robin order starting from the
    /// current cursor. This is used only by the preemptive scheduler; the
    /// cooperative [`Schedule::pick_next`] selection is unchanged.
    pub(crate) fn pick_next_with_priority(
        &mut self,
        priority_of: impl Fn(usize) -> u8,
    ) -> Option<TaskId> {
        if N == 0 {
            return None;
        }

        let mut highest: Option<u8> = None;
        for (index, slot) in self.slots.iter().enumerate() {
            if slot.occupied && slot.state == TaskState::Ready {
                let priority = priority_of(index);
                if highest.is_none_or(|current| priority > current) {
                    highest = Some(priority);
                }
            }
        }
        let highest = highest?;

        for offset in 0..N {
            let index = (self.cursor + offset) % N;
            let slot = &mut self.slots[index];
            if slot.occupied && slot.state == TaskState::Ready && priority_of(index) == highest {
                slot.state = TaskState::Running;
                self.cursor = (index + 1) % N;
                return Some(TaskId::from_index(index));
            }
        }
        None
    }

    /// Applies the action returned by a task that was `Running`.
    ///
    /// Returns a structured error instead of silently ignoring an unknown task
    /// ID or an action for a task that is not `Running`.
    pub fn apply(&mut self, id: TaskId, action: TaskAction, now: Tick) -> Result<(), KernelError> {
        let Some(slot) = self.slots.get_mut(id.index()) else {
            return Err(KernelError::new(
                ErrorCode::SchedulerInvalidSlot,
                id.index() as u32,
            ));
        };
        if !slot.occupied || slot.state != TaskState::Running {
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
                    slot.timed_wait = false;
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
                slot.timed_wait = false;
            }
        }
        Ok(())
    }

    /// Blocks a currently `Running` task by moving it to `Waiting`.
    ///
    /// Used by preemptive blocking primitives (mutexes and queues) after they
    /// have recorded the task on the resource's wait list. Returns `false` if
    /// the slot is invalid, unoccupied, or not `Running`.
    pub(crate) fn block_task(&mut self, id: TaskId) -> bool {
        let Some(slot) = self.slots.get_mut(id.index()) else {
            return false;
        };
        if slot.occupied && slot.state == TaskState::Running {
            slot.state = TaskState::Waiting;
            slot.deadline = 0;
            slot.timed_wait = false;
            true
        } else {
            false
        }
    }

    /// Blocks a currently `Running` task until `deadline`.
    ///
    /// The task is still `Waiting` on its resource wait list, but
    /// [`Self::wake_expired`] will make it `Ready` once `deadline` is reached
    /// so the blocking primitive can remove the waiter and return a timeout.
    /// Returns `false` if the slot is invalid, unoccupied, or not `Running`.
    pub(crate) fn block_task_until(&mut self, id: TaskId, deadline: Tick) -> bool {
        let Some(slot) = self.slots.get_mut(id.index()) else {
            return false;
        };
        if slot.occupied && slot.state == TaskState::Running {
            slot.state = TaskState::Waiting;
            slot.deadline = deadline;
            slot.timed_wait = true;
            true
        } else {
            false
        }
    }

    /// Makes a `Waiting` task `Ready` without setting its notification flag.
    ///
    /// Used when a mutex handoff, queue operation, or event signal wakes a
    /// blocked task. Any armed wait deadline is cleared because the resource
    /// wake won. Returns `false` if the slot is invalid, unoccupied, or not
    /// `Waiting`.
    pub(crate) fn wake_blocked(&mut self, id: TaskId) -> bool {
        let Some(slot) = self.slots.get_mut(id.index()) else {
            return false;
        };
        if slot.occupied && slot.state == TaskState::Waiting {
            slot.state = TaskState::Ready;
            slot.deadline = 0;
            slot.timed_wait = false;
            true
        } else {
            false
        }
    }

    /// Returns the notification flag of a task that is currently `Running`.
    pub(crate) fn running_notified_mut(&mut self, id: TaskId) -> Option<&mut bool> {
        let slot = self.slots.get_mut(id.index())?;
        if !slot.occupied || slot.state != TaskState::Running {
            return None;
        }
        Some(&mut slot.notified)
    }
}

impl<const N: usize> Default for Schedule<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Cooperative scheduler: a [`Schedule`] paired with borrowed task objects.
pub(crate) struct Scheduler<'a, const N: usize> {
    schedule: Schedule<N>,
    tasks: [Option<&'a mut dyn Task>; N],
}

impl<'a, const N: usize> Scheduler<'a, N> {
    pub(crate) const fn new() -> Self {
        Self {
            schedule: Schedule::new(),
            tasks: [const { None }; N],
        }
    }

    /// Registers `task` in the first free slot.
    ///
    /// The returned ID is the slot index. If all slots are occupied, no state
    /// is changed and [`RegisterError::Full`] is returned.
    pub(crate) fn register(&mut self, task: &'a mut dyn Task) -> Result<TaskId, RegisterError> {
        let id = self.schedule.register()?;
        self.tasks[id.index()] = Some(task);
        Ok(id)
    }

    pub(crate) fn state(&self, id: TaskId) -> Option<TaskState> {
        self.schedule.state(id)
    }

    pub(crate) fn has_tasks(&self) -> bool {
        self.schedule.has_tasks()
    }

    pub(crate) fn has_active(&self) -> bool {
        self.schedule.has_active()
    }

    /// Number of occupied task slots, including completed tasks.
    pub(crate) fn task_count(&self) -> usize {
        self.schedule.task_count()
    }

    /// Number of registered tasks with a pending notification flag.
    pub(crate) fn pending_notifications(&self) -> u32 {
        self.schedule.pending_notifications()
    }

    /// Applies a notification to a registered, unfinished task.
    pub(crate) fn notify(&mut self, id: TaskId) -> bool {
        self.schedule.notify(id)
    }

    /// Returns the earliest deadline among sleeping tasks, if any.
    pub(crate) fn next_deadline(&self, now: Tick) -> Option<Tick> {
        self.schedule.next_deadline(now)
    }

    /// Moves every sleeping task whose deadline has been reached to `Ready`.
    pub(crate) fn wake_expired(&mut self, now: Tick) {
        self.schedule.wake_expired(now);
    }

    /// Selects the next `Ready` task in round-robin order and marks it
    /// `Running`.
    pub(crate) fn pick_next(&mut self) -> Option<TaskId> {
        self.schedule.pick_next()
    }

    /// Polls the task selected by [`Self::pick_next`].
    ///
    /// The task runs outside any critical section; the caller must have marked
    /// it `Running` first. Returns `None` if `id` does not refer to a task that
    /// is currently `Running`, so an internal executor error cannot silently
    /// masquerade as a task action.
    pub(crate) fn poll(&mut self, id: TaskId, now: Tick) -> Option<TaskAction> {
        let notified = self.schedule.running_notified_mut(id)?;
        let task = self.tasks.get_mut(id.index())?.as_mut()?;
        let mut ctx = TaskContext::new(now, notified);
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
        self.schedule.apply(id, action, now)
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
    fn schedule_runs_without_task_storage() {
        let mut schedule = Schedule::<2>::new();
        let first = schedule.register().unwrap();
        let second = schedule.register().unwrap();
        assert_eq!(first.index(), 0);
        assert_eq!(second.index(), 1);
        assert_eq!(schedule.register(), Err(RegisterError::Full));

        assert!(schedule.notify(second));
        assert_eq!(schedule.pending_notifications(), 1);
        assert_eq!(schedule.pick_next(), Some(first));
        assert_eq!(schedule.state(first), Some(TaskState::Running));
        schedule.apply(first, TaskAction::Yield, 10).unwrap();
        assert_eq!(schedule.state(first), Some(TaskState::Ready));

        assert_eq!(schedule.pick_next(), Some(second));
        schedule
            .apply(second, TaskAction::Sleep { ticks: 5 }, 10)
            .unwrap();
        assert_eq!(schedule.state(second), Some(TaskState::Sleeping));
        assert_eq!(schedule.next_deadline(10), Some(15));
        schedule.wake_expired(15);
        assert_eq!(schedule.state(second), Some(TaskState::Ready));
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
