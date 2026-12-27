//! Hardware-independent scheduling state for preemptive tasks.
//!
//! This is the main scheduling API of the kernel; the cooperative
//! [`Executor`](crate::Executor) is kept as a compatibility path.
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
use crate::event::{EventError, EventState, EventWaitMode, EventWaitOutcome, MAX_EVENT_WAITERS};
use crate::mutex::{
    ExecutionContext, LockOutcome, MutexError, MutexState, MutexWaitOutcome, UnlockOutcome,
    MAX_MUTEX_WAITERS, MAX_NESTED_MUTEXES,
};
use crate::queue::{MessageQueue, QueueError, ReceiveOutcome, SendOutcome, MAX_QUEUE_WAITERS};
use crate::scheduler::{RegisterError, Schedule};
use crate::stack::{stack_peak_words, StackBounds, StackCheckError};
use crate::task::{TaskAction, TaskId, TaskState};
use crate::time::{clamp_sleep_ticks, deadline_after, has_reached, Tick};
use crate::timer::{
    SoftwareTimer, TimerCallback, TimerError, TimerId, TimerInfo, TimerMode, TimerSlot,
    MAX_SOFTWARE_TIMERS, NO_TIMER_SLOT,
};

/// Fixed preemptive task priority. A larger numeric value is a higher
/// priority.
pub type Priority = u8;

/// Lowest task priority. A task at this priority still runs before idle.
pub const LOWEST_PRIORITY: Priority = 0;

/// Priority used when a caller does not request a specific priority.
pub const DEFAULT_PRIORITY: Priority = LOWEST_PRIORITY;

/// Read-only snapshot of one registered preemptive task.
///
/// Returned by [`PreemptScheduler::task_info`]. Stack usage is measured from
/// the fill pattern written at spawn (see [`stack_peak_words`]): the canary
/// word is excluded, and the count runs from the lowest touched word through
/// the top of the stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskInfo {
    /// Stable task identifier (registration slot).
    pub id: TaskId,
    /// Current lifecycle state.
    pub state: TaskState,
    /// Fixed base priority (larger values run first).
    pub priority: Priority,
    /// Effective priority after any mutex priority inheritance.
    pub effective_priority: Priority,
    /// Peak number of 32-bit words used above the canary.
    pub stack_used_words: u32,
    /// Total number of 32-bit words in the task's stack, including the canary.
    pub stack_total_words: u32,
    /// Kernel ticks attributed to this task since the scheduler started.
    pub cpu_ticks: u32,
}

impl TaskInfo {
    /// Peak stack use in bytes.
    pub const fn stack_used_bytes(self) -> u32 {
        self.stack_used_words * 4
    }

    /// Total stack size in bytes, including the canary word.
    pub const fn stack_total_bytes(self) -> u32 {
        self.stack_total_words * 4
    }
}

/// Error returned when the current task cannot exit cleanly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskExitError {
    /// There is no running task in a registered slot.
    InvalidTask,
    /// The task still owns a mutex; unlock it before exiting so waiters and
    /// priority inheritance are not left behind.
    HoldsMutex,
}

/// Returns the ticks elapsed from `last` to `now`, or `None` when `now` is
/// behind `last`.
///
/// The subtraction uses a signed 32-bit difference, matching the deadline
/// comparisons in [`crate::time`]. A normal `u32` wraparound yields the small
/// positive elapsed count, while a backwards jump (for example a stale CPU
/// baseline of 7 followed by a restarted timer tick of 1) returns `None`
/// instead of a huge wrapped delta. Callers that receive `None` must
/// re-baseline without adding CPU time.
pub const fn elapsed_ticks(last: Tick, now: Tick) -> Option<u32> {
    let elapsed = now.wrapping_sub(last);
    if (elapsed as i32) < 0 {
        None
    } else {
        Some(elapsed)
    }
}

/// Scheduling state, saved stack pointers, stack bounds, fixed base and
/// effective priorities, and mutex ownership for up to `N` preemptive tasks.
pub struct PreemptScheduler<const N: usize> {
    schedule: Schedule<N>,
    saved_sp: [u32; N],
    bounds: [Option<StackBounds>; N],
    stacks: [Option<&'static [u32]>; N],
    base_priority: [Priority; N],
    effective_priority: [Priority; N],
    held_mutexes: [[usize; MAX_NESTED_MUTEXES]; N],
    held_mutex_count: [u8; N],
    waiting_on_mutex: [usize; N],
    event_wait_mask: [u32; N],
    event_wait_mode: [EventWaitMode; N],
    event_wait_satisfied: [bool; N],
    cpu_ticks: [u32; N],
    timers: [TimerSlot; MAX_SOFTWARE_TIMERS],
    current: Option<TaskId>,
}

impl<const N: usize> PreemptScheduler<N> {
    /// Creates an empty preemptive scheduler.
    pub const fn new() -> Self {
        Self {
            schedule: Schedule::new(),
            saved_sp: [0; N],
            bounds: [None; N],
            stacks: [None; N],
            base_priority: [DEFAULT_PRIORITY; N],
            effective_priority: [DEFAULT_PRIORITY; N],
            held_mutexes: [[0; MAX_NESTED_MUTEXES]; N],
            held_mutex_count: [0; N],
            waiting_on_mutex: [0; N],
            event_wait_mask: [0; N],
            event_wait_mode: [EventWaitMode::Any; N],
            event_wait_satisfied: [false; N],
            cpu_ticks: [0; N],
            timers: [TimerSlot::empty(); MAX_SOFTWARE_TIMERS],
            current: None,
        }
    }

    /// Registers a task with the initial stack pointer produced by
    /// [`crate::context::write_initial_frame`], the bounds of its stack, and
    /// its fixed priority.
    ///
    /// This form does not retain a stack slice for peak-use scanning, so
    /// [`Self::task_info`] reports zero stack use. Architecture code that owns
    /// the static stack slice should call [`Self::register_with_stack`].
    pub fn register(
        &mut self,
        initial_sp: u32,
        bounds: StackBounds,
        priority: Priority,
    ) -> Result<TaskId, RegisterError> {
        self.register_internal(initial_sp, bounds, priority, None)
    }

    /// Registers a task and retains a read-only view of its stack for
    /// fill-pattern peak-use measurement.
    ///
    /// The slice must be the same `'static` stack whose bounds were passed.
    /// Retaining it only enables safe scanning in [`Self::task_info`]; the
    /// architecture continues to own the stack and its context.
    pub fn register_with_stack(
        &mut self,
        initial_sp: u32,
        bounds: StackBounds,
        priority: Priority,
        stack: &'static [u32],
    ) -> Result<TaskId, RegisterError> {
        self.register_internal(initial_sp, bounds, priority, Some(stack))
    }

    fn register_internal(
        &mut self,
        initial_sp: u32,
        bounds: StackBounds,
        priority: Priority,
        stack: Option<&'static [u32]>,
    ) -> Result<TaskId, RegisterError> {
        let id = self.schedule.register()?;
        self.saved_sp[id.index()] = initial_sp;
        self.bounds[id.index()] = Some(bounds);
        self.stacks[id.index()] = stack;
        self.base_priority[id.index()] = priority;
        self.effective_priority[id.index()] = priority;
        Ok(id)
    }

    /// Returns the currently running task, if any.
    pub fn current(&self) -> Option<TaskId> {
        self.current
    }

    /// Returns the number of occupied task slots, including completed tasks.
    pub fn task_count(&self) -> usize {
        self.schedule.task_count()
    }

    /// Returns a read-only snapshot of a registered task, or `None` if `id`
    /// does not refer to a registered task.
    ///
    /// This only reads scheduler state and the retained stack slice; it never
    /// changes task state, priorities, wait lists, or pending actions. Stack
    /// peak use is measured from the fill pattern at the time of the call, so
    /// repeated calls can only grow the reported high-water mark until a task
    /// happens to write the fill-pattern value into its deepest used word.
    pub fn task_info(&self, id: TaskId) -> Option<TaskInfo> {
        let state = self.schedule.state(id)?;
        let index = id.index();
        let bounds = self.bounds[index]?;
        let stack_total_words = (bounds.high() - bounds.low()) / 4;
        let stack_used_words = self.stacks[index].map_or(0, stack_peak_words);
        Some(TaskInfo {
            id,
            state,
            priority: self.base_priority[index],
            effective_priority: self.effective_priority[index],
            stack_used_words,
            stack_total_words,
            cpu_ticks: self.cpu_ticks[index],
        })
    }

    /// Adds `ticks` to the CPU time attributed to a registered task.
    ///
    /// Architecture code calls this with the elapsed tick count when a task
    /// stops running. Unknown task IDs are ignored, and the counter wraps after
    /// `u32::MAX` ticks like the kernel tick clock.
    pub fn account_cpu(&mut self, id: TaskId, ticks: u32) {
        if ticks == 0 || self.schedule.state(id).is_none() {
            return;
        }
        let index = id.index();
        if index < N {
            self.cpu_ticks[index] = self.cpu_ticks[index].wrapping_add(ticks);
        }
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

    /// Returns the fixed base priority of a registered task.
    pub fn priority(&self, id: TaskId) -> Option<Priority> {
        self.schedule
            .state(id)
            .map(|_| self.base_priority[id.index()])
    }

    /// Returns the effective priority of a registered task.
    ///
    /// This equals the base priority unless the task owns a mutex with a
    /// higher-priority waiter, in which case it is boosted by priority
    /// inheritance.
    pub fn effective_priority(&self, id: TaskId) -> Option<Priority> {
        self.schedule
            .state(id)
            .map(|_| self.effective_priority[id.index()])
    }

    /// Returns whether a registered task currently holds any mutex.
    pub fn holds_mutex(&self, id: TaskId) -> Option<bool> {
        self.held_mutex_count(id).map(|count| count > 0)
    }

    /// Returns how many distinct mutexes a registered task currently holds.
    pub fn held_mutex_count(&self, id: TaskId) -> Option<u32> {
        self.schedule
            .state(id)
            .map(|_| u32::from(self.held_mutex_count[id.index()]))
    }

    fn pick_next(&mut self) -> Option<TaskId> {
        let priority = &self.effective_priority;
        self.schedule
            .pick_next_with_priority(|index| priority[index])
    }

    fn mutex_key(mutex: &MutexState) -> usize {
        mutex as *const MutexState as usize
    }

    fn holds_mutex_key(&self, index: usize, key: usize) -> bool {
        if index >= N {
            return false;
        }
        let count = self.held_mutex_count[index] as usize;
        count <= MAX_NESTED_MUTEXES && self.held_mutexes[index][..count].contains(&key)
    }

    fn add_held_mutex(&mut self, index: usize, key: usize) -> bool {
        if index >= N || self.holds_mutex_key(index, key) {
            return false;
        }
        let count = self.held_mutex_count[index] as usize;
        if count >= MAX_NESTED_MUTEXES {
            return false;
        }
        self.held_mutexes[index][count] = key;
        self.held_mutex_count[index] = (count + 1) as u8;
        true
    }

    fn remove_held_mutex(&mut self, index: usize, key: usize) -> bool {
        if index >= N {
            return false;
        }
        let count = self.held_mutex_count[index] as usize;
        if count == 0 || count > MAX_NESTED_MUTEXES {
            return false;
        }
        let Some(position) = self.held_mutexes[index][..count]
            .iter()
            .position(|held| *held == key)
        else {
            return false;
        };
        for slot in position..count - 1 {
            self.held_mutexes[index][slot] = self.held_mutexes[index][slot + 1];
        }
        self.held_mutexes[index][count - 1] = 0;
        self.held_mutex_count[index] = (count - 1) as u8;
        true
    }

    fn clear_held_mutexes(&mut self, index: usize) {
        if index >= N {
            return;
        }
        self.held_mutexes[index] = [0; MAX_NESTED_MUTEXES];
        self.held_mutex_count[index] = 0;
        self.waiting_on_mutex[index] = 0;
    }

    /// Recomputes every task's effective priority from base priorities and
    /// the current wait-for graph.
    ///
    /// A task waiting on a mutex donates its effective priority to the task
    /// holding that mutex. Repeating until no priority changes propagates
    /// inheritance through nested ownership chains, so a high-priority waiter
    /// blocked behind several mutexes still reaches the outermost owner. The
    /// pass count is bounded by the number of task slots, which also makes a
    /// deadlock cycle converge instead of looping forever.
    fn recompute_priorities(&mut self) {
        for index in 0..N {
            self.effective_priority[index] = self.base_priority[index];
        }
        for _ in 0..N {
            let mut changed = false;
            for waiter_index in 0..N {
                if self.schedule.state(TaskId::from_index(waiter_index)) != Some(TaskState::Waiting)
                {
                    continue;
                }
                let key = self.waiting_on_mutex[waiter_index];
                if key == 0 {
                    continue;
                }
                let waiter_priority = self.effective_priority[waiter_index];
                for owner_index in 0..N {
                    if self
                        .schedule
                        .state(TaskId::from_index(owner_index))
                        .is_none()
                        || !self.holds_mutex_key(owner_index, key)
                    {
                        continue;
                    }
                    if owner_index != waiter_index
                        && waiter_priority > self.effective_priority[owner_index]
                    {
                        self.effective_priority[owner_index] = waiter_priority;
                        changed = true;
                    }
                    break;
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn pick_waiter(&self, waiters: u32) -> Option<TaskId> {
        let mut best: Option<(TaskId, Priority)> = None;
        let mut mask = waiters;
        while mask != 0 {
            let index = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            if index >= N {
                continue;
            }
            let id = TaskId::from_index(index);
            if self.schedule.state(id) != Some(TaskState::Waiting) {
                continue;
            }
            let priority = self.effective_priority[index];
            // Iteration is in ascending task-ID order, so strict `>` keeps
            // the lowest task ID for equal priorities.
            if best.is_none_or(|(_, current)| priority > current) {
                best = Some((id, priority));
            }
        }
        best.map(|(id, _)| id)
    }

    /// Attempts to lock `mutex` for the currently running task.
    ///
    /// Returns [`LockOutcome::Acquired`] when the mutex was free and is now
    /// owned by the caller, or [`LockOutcome::Blocked`] after moving the caller
    /// to `Waiting` and recording it as a waiter (boosting the owner's
    /// effective priority, including through nested ownership chains). A task
    /// may hold up to [`MAX_NESTED_MUTEXES`] distinct mutexes at once. The
    /// caller must switch out the blocked task and call
    /// [`Self::finish_mutex_wait`] when it resumes.
    pub fn lock_mutex(&mut self, mutex: &MutexState) -> Result<LockOutcome, MutexError> {
        self.lock_mutex_in(mutex, ExecutionContext::Thread)
    }

    /// Attempts to lock `mutex` in an explicit execution context.
    ///
    /// Urgent interrupt context always returns
    /// [`MutexError::UrgentContext`], and kernel-aware interrupt context
    /// returns [`MutexError::InterruptContext`], both without changing the
    /// mutex or scheduler. Locking a mutex the caller already owns returns
    /// [`MutexError::RecursiveLock`]; locking a new distinct mutex after
    /// reaching [`MAX_NESTED_MUTEXES`] returns [`MutexError::NestedLock`],
    /// without changing state.
    pub fn lock_mutex_in(
        &mut self,
        mutex: &MutexState,
        context: ExecutionContext,
    ) -> Result<LockOutcome, MutexError> {
        self.lock_mutex_until(mutex, context, None, 0)
    }

    /// Attempts to lock `mutex` for the currently running task, blocking until
    /// ownership is handed over or `deadline` is reached.
    ///
    /// A `None` deadline is an indefinite wait. With `Some(deadline)`, a free
    /// mutex is still acquired immediately; a held mutex blocks with the
    /// deadline armed, and a zero/expired timeout returns
    /// [`MutexError::Timeout`] without adding a waiter. On resume the caller
    /// must call [`Self::finish_mutex_wait`] with the same deadline to either
    /// confirm the handoff or remove the timed-out waiter.
    pub fn lock_mutex_until(
        &mut self,
        mutex: &MutexState,
        context: ExecutionContext,
        deadline: Option<Tick>,
        now: Tick,
    ) -> Result<LockOutcome, MutexError> {
        match context {
            ExecutionContext::Urgent => return Err(MutexError::UrgentContext),
            ExecutionContext::Interrupt => return Err(MutexError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        let current = self.current.ok_or(MutexError::InvalidTask)?;
        let index = current.index();
        if index >= N || self.schedule.state(current) != Some(TaskState::Running) {
            return Err(MutexError::InvalidTask);
        }
        let key = Self::mutex_key(mutex);
        if mutex.owner() == Some(current) || self.holds_mutex_key(index, key) {
            return Err(MutexError::RecursiveLock);
        }
        if self.held_mutex_count[index] as usize >= MAX_NESTED_MUTEXES {
            return Err(MutexError::NestedLock);
        }

        if mutex.owner().is_none() {
            mutex.set_owner(Some(current));
            if !self.add_held_mutex(index, key) {
                mutex.set_owner(None);
                return Err(MutexError::NestedLock);
            }
            self.waiting_on_mutex[index] = 0;
            self.recompute_priorities();
            return Ok(LockOutcome::Acquired);
        }
        if deadline.is_some_and(|deadline| has_reached(now, deadline)) {
            return Err(MutexError::Timeout);
        }

        if index >= MAX_MUTEX_WAITERS || !mutex.add_waiter(current) {
            return Err(MutexError::InvalidTask);
        }
        let blocked = match deadline {
            Some(deadline) => self.schedule.block_task_until(current, deadline),
            None => self.schedule.block_task(current),
        };
        if !blocked {
            mutex.remove_waiter(current);
            return Err(MutexError::InvalidTask);
        }
        self.waiting_on_mutex[index] = key;
        self.recompute_priorities();
        Ok(LockOutcome::Blocked)
    }

    /// Finishes a mutex lock that previously returned [`LockOutcome::Blocked`].
    ///
    /// If ownership was handed to the caller, returns
    /// [`MutexWaitOutcome::Acquired`]. Otherwise, if the optional deadline has
    /// expired, removes the caller from the mutex wait list, restores the
    /// owner's inherited priority, and returns [`MutexWaitOutcome::TimedOut`].
    /// A deadline that has not expired with the caller still on the wait list
    /// cannot be produced by the scheduler and is reported as
    /// [`MutexError::InvalidTask`].
    pub fn finish_mutex_wait(
        &mut self,
        mutex: &MutexState,
        context: ExecutionContext,
        deadline: Option<Tick>,
        now: Tick,
    ) -> Result<MutexWaitOutcome, MutexError> {
        match context {
            ExecutionContext::Urgent => return Err(MutexError::UrgentContext),
            ExecutionContext::Interrupt => return Err(MutexError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        let current = self.current.ok_or(MutexError::InvalidTask)?;
        let index = current.index();
        if index >= N || self.schedule.state(current) != Some(TaskState::Running) {
            return Err(MutexError::InvalidTask);
        }
        if mutex.owner() == Some(current) {
            self.waiting_on_mutex[index] = 0;
            return Ok(MutexWaitOutcome::Acquired);
        }
        if deadline.is_some_and(|deadline| has_reached(now, deadline)) {
            if mutex.remove_waiter(current) {
                self.waiting_on_mutex[index] = 0;
                self.recompute_priorities();
            }
            return Ok(MutexWaitOutcome::TimedOut);
        }
        Err(MutexError::InvalidTask)
    }

    /// Unlocks `mutex` held by the currently running task.
    ///
    /// Only the owner may unlock. If tasks are waiting, ownership is handed to
    /// the highest-priority waiter (lowest task ID on ties), which becomes
    /// `Ready`. The old owner's effective priority is recomputed from any
    /// other mutexes it still holds, so unlocking an inner mutex does not drop
    /// inheritance that belongs to an outer held mutex. The caller must switch
    /// to the handed-off task when [`UnlockOutcome::HandedOff`] is returned.
    pub fn unlock_mutex(&mut self, mutex: &MutexState) -> Result<UnlockOutcome, MutexError> {
        self.unlock_mutex_in(mutex, ExecutionContext::Thread)
    }

    /// Unlocks `mutex` in an explicit execution context.
    ///
    /// Urgent and kernel-aware interrupt contexts and non-owner unlocks return
    /// errors without changing state.
    pub fn unlock_mutex_in(
        &mut self,
        mutex: &MutexState,
        context: ExecutionContext,
    ) -> Result<UnlockOutcome, MutexError> {
        match context {
            ExecutionContext::Urgent => return Err(MutexError::UrgentContext),
            ExecutionContext::Interrupt => return Err(MutexError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        let current = self.current.ok_or(MutexError::InvalidTask)?;
        let index = current.index();
        if index >= N || self.schedule.state(current) != Some(TaskState::Running) {
            return Err(MutexError::InvalidTask);
        }
        if mutex.owner() != Some(current) {
            return Err(MutexError::NotOwner);
        }

        let key = Self::mutex_key(mutex);
        if !self.remove_held_mutex(index, key) {
            return Err(MutexError::NotOwner);
        }
        mutex.set_owner(None);
        self.waiting_on_mutex[index] = 0;

        let waiters = mutex.waiters();
        let Some(next) = self.pick_waiter(waiters) else {
            // Remove any stale waiter bits for unregistered/non-waiting slots.
            mutex.clear_waiters();
            self.recompute_priorities();
            return Ok(UnlockOutcome::Unlocked);
        };
        mutex.remove_waiter(next);
        mutex.set_owner(Some(next));
        let next_index = next.index();
        if !self.add_held_mutex(next_index, key) {
            // The waiter cannot hold another mutex; undo the handoff.
            mutex.set_owner(None);
            mutex.clear_waiters();
            self.recompute_priorities();
            return Ok(UnlockOutcome::Unlocked);
        }
        self.waiting_on_mutex[next_index] = 0;
        if !self.schedule.wake_blocked(next) {
            // The recorded waiter was not actually blocked; undo the handoff.
            mutex.set_owner(None);
            self.remove_held_mutex(next_index, key);
            mutex.clear_waiters();
            self.recompute_priorities();
            return Ok(UnlockOutcome::Unlocked);
        }
        self.recompute_priorities();
        Ok(UnlockOutcome::HandedOff(next))
    }

    fn wake_highest_from_mask(
        &mut self,
        mask: u32,
        remove: impl FnOnce(TaskId) -> bool,
    ) -> Option<TaskId> {
        let next = self.pick_waiter(mask)?;
        remove(next);
        if self.schedule.wake_blocked(next) {
            Some(next)
        } else {
            None
        }
    }

    fn validate_running(&self) -> Result<(TaskId, usize), QueueError> {
        let current = self.current.ok_or(QueueError::InvalidTask)?;
        let index = current.index();
        if index >= N || self.schedule.state(current) != Some(TaskState::Running) {
            return Err(QueueError::InvalidTask);
        }
        Ok((current, index))
    }

    /// Attempts a non-blocking send to `queue`.
    ///
    /// This is safe from thread or interrupt context: it never blocks and
    /// never changes task state except to wake a blocked receiver. Returns
    /// `Ok(true)` when a blocked receiver was woken (and should be scheduled)
    /// or `Err(QueueError::Full)` when the queue is full.
    pub fn queue_try_send<const CAP: usize>(
        &mut self,
        queue: &MessageQueue<CAP>,
        value: u32,
    ) -> Result<bool, QueueError> {
        if !queue.try_push(value) {
            return Err(QueueError::Full);
        }
        let woke_receiver = self
            .wake_highest_from_mask(queue.receive_waiters(), |id| {
                queue.remove_receive_waiter(id)
            })
            .is_some();
        Ok(woke_receiver)
    }

    /// Attempts to send `value` to `queue` for the currently running task.
    ///
    /// If the queue has space, the message is queued and any blocked receiver
    /// is woken. If the queue is full, the caller is moved to `Waiting` and
    /// recorded on the queue's send wait list; the caller must switch out and
    /// retry the send when it is woken. Urgent interrupt context returns
    /// [`QueueError::UrgentContext`], and kernel-aware interrupt context
    /// returns [`QueueError::InterruptContext`], without changing state.
    pub fn queue_send<const CAP: usize>(
        &mut self,
        queue: &MessageQueue<CAP>,
        value: u32,
        context: ExecutionContext,
    ) -> Result<SendOutcome, QueueError> {
        self.queue_send_until(queue, value, context, None, 0)
    }

    /// Attempts to send `value` to `queue`, blocking until space is available
    /// or `deadline` is reached.
    ///
    /// With `Some(deadline)`, a send that cannot complete before the deadline
    /// removes the caller's waiter bit and returns [`QueueError::Timeout`].
    /// A wake from a receiver removes the waiter bit and lets the retry enqueue
    /// the value; a timeout wake leaves the bit set until this call cleans it
    /// up, while waiter selection ignores tasks that are no longer `Waiting`.
    pub fn queue_send_until<const CAP: usize>(
        &mut self,
        queue: &MessageQueue<CAP>,
        value: u32,
        context: ExecutionContext,
        deadline: Option<Tick>,
        now: Tick,
    ) -> Result<SendOutcome, QueueError> {
        match context {
            ExecutionContext::Urgent => return Err(QueueError::UrgentContext),
            ExecutionContext::Interrupt => return Err(QueueError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        let (current, index) = self.validate_running()?;
        let expired = deadline.is_some_and(|deadline| has_reached(now, deadline));
        if expired && queue.is_send_waiter(current) {
            queue.remove_send_waiter(current);
            return Err(QueueError::Timeout);
        }
        if queue.try_push(value) {
            let woke_receiver = self
                .wake_highest_from_mask(queue.receive_waiters(), |id| {
                    queue.remove_receive_waiter(id)
                })
                .is_some();
            return Ok(SendOutcome::Sent { woke_receiver });
        }
        if expired {
            return Err(QueueError::Timeout);
        }
        if !queue.is_send_waiter(current)
            && (index >= MAX_QUEUE_WAITERS || !queue.add_send_waiter(current))
        {
            return Err(QueueError::InvalidTask);
        }
        let blocked = match deadline {
            Some(deadline) => self.schedule.block_task_until(current, deadline),
            None => self.schedule.block_task(current),
        };
        if !blocked {
            queue.remove_send_waiter(current);
            return Err(QueueError::InvalidTask);
        }
        Ok(SendOutcome::Blocked)
    }

    /// Attempts to receive a message from `queue` for the currently running
    /// task.
    ///
    /// If a message is available it is dequeued and any blocked sender is
    /// woken. If the queue is empty, the caller is moved to `Waiting` and
    /// recorded on the queue's receive wait list; the caller must switch out
    /// and retry the receive when it is woken. Urgent interrupt context returns
    /// [`QueueError::UrgentContext`], and kernel-aware interrupt context
    /// returns [`QueueError::InterruptContext`], without changing state.
    pub fn queue_receive<const CAP: usize>(
        &mut self,
        queue: &MessageQueue<CAP>,
        context: ExecutionContext,
    ) -> Result<ReceiveOutcome, QueueError> {
        self.queue_receive_until(queue, context, None, 0)
    }

    /// Attempts to receive a message from `queue`, blocking until one is
    /// available or `deadline` is reached.
    ///
    /// With `Some(deadline)`, an empty queue that remains empty until the
    /// deadline removes the caller's waiter bit and returns
    /// [`QueueError::Timeout`]. A wake from a sender removes the waiter bit and
    /// lets the retry dequeue the message.
    pub fn queue_receive_until<const CAP: usize>(
        &mut self,
        queue: &MessageQueue<CAP>,
        context: ExecutionContext,
        deadline: Option<Tick>,
        now: Tick,
    ) -> Result<ReceiveOutcome, QueueError> {
        match context {
            ExecutionContext::Urgent => return Err(QueueError::UrgentContext),
            ExecutionContext::Interrupt => return Err(QueueError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        let (current, index) = self.validate_running()?;
        let expired = deadline.is_some_and(|deadline| has_reached(now, deadline));
        if expired && queue.is_receive_waiter(current) {
            queue.remove_receive_waiter(current);
            return Err(QueueError::Timeout);
        }
        if let Some(value) = queue.try_pop() {
            let woke_sender = self
                .wake_highest_from_mask(queue.send_waiters(), |id| queue.remove_send_waiter(id))
                .is_some();
            return Ok(ReceiveOutcome::Received { value, woke_sender });
        }
        if expired {
            return Err(QueueError::Timeout);
        }
        if !queue.is_receive_waiter(current)
            && (index >= MAX_QUEUE_WAITERS || !queue.add_receive_waiter(current))
        {
            return Err(QueueError::InvalidTask);
        }
        let blocked = match deadline {
            Some(deadline) => self.schedule.block_task_until(current, deadline),
            None => self.schedule.block_task(current),
        };
        if !blocked {
            queue.remove_receive_waiter(current);
            return Err(QueueError::InvalidTask);
        }
        Ok(ReceiveOutcome::Blocked)
    }

    /// Sets event bits in `event` and wakes every waiter whose condition is now
    /// satisfied.
    ///
    /// Non-blocking: safe from thread and kernel-aware interrupt context, but
    /// urgent context returns [`EventError::UrgentContext`] without changing
    /// the event or scheduler. Returns `Ok(true)` when at least one waiting
    /// task was made `Ready`. Event bits stay latched until
    /// [`Self::event_clear`] is called.
    pub fn event_set(
        &mut self,
        event: &EventState,
        mask: u32,
        context: ExecutionContext,
    ) -> Result<bool, EventError> {
        match context {
            ExecutionContext::Urgent => return Err(EventError::UrgentContext),
            ExecutionContext::Interrupt | ExecutionContext::Thread => {}
        }
        if mask == 0 {
            return Err(EventError::InvalidMask);
        }
        let bits = event.set_bits(mask);
        let mut woke = false;
        let mut waiters = event.waiters();
        while waiters != 0 {
            let index = waiters.trailing_zeros() as usize;
            waiters &= waiters - 1;
            if index >= N || index >= MAX_EVENT_WAITERS {
                continue;
            }
            let id = TaskId::from_index(index);
            if self.schedule.state(id) != Some(TaskState::Waiting) {
                continue;
            }
            let wait_mask = self.event_wait_mask[index];
            if !self.event_wait_mode[index].satisfied(bits, wait_mask) {
                continue;
            }
            if event.remove_waiter(id) && self.schedule.wake_blocked(id) {
                self.event_wait_mask[index] = 0;
                self.event_wait_satisfied[index] = true;
                woke = true;
            }
        }
        Ok(woke)
    }

    /// Clears event bits in `event` and returns the remaining bits.
    ///
    /// Non-blocking and safe from thread or kernel-aware interrupt context;
    /// urgent context returns [`EventError::UrgentContext`] without changing
    /// state. A zero mask returns [`EventError::InvalidMask`].
    pub fn event_clear(
        &mut self,
        event: &EventState,
        mask: u32,
        context: ExecutionContext,
    ) -> Result<u32, EventError> {
        match context {
            ExecutionContext::Urgent => return Err(EventError::UrgentContext),
            ExecutionContext::Interrupt | ExecutionContext::Thread => {}
        }
        if mask == 0 {
            return Err(EventError::InvalidMask);
        }
        Ok(event.clear_bits(mask))
    }

    /// Attempts to wait for `mask` in `event` under `mode`, blocking until the
    /// condition is met or `deadline` is reached.
    ///
    /// Blocking waits are allowed only from thread context. A satisfied
    /// condition returns [`EventWaitOutcome::Satisfied`] with the current
    /// event bits even when the timeout is zero or already expired. Otherwise
    /// the task is moved to `Waiting` and recorded on the event's wait list; it
    /// must switch out and call this method again on resume. On timeout the
    /// waiter bit is removed and [`EventError::Timeout`] is returned.
    pub fn event_wait_until(
        &mut self,
        event: &EventState,
        mode: EventWaitMode,
        mask: u32,
        context: ExecutionContext,
        deadline: Option<Tick>,
        now: Tick,
    ) -> Result<EventWaitOutcome, EventError> {
        match context {
            ExecutionContext::Urgent => return Err(EventError::UrgentContext),
            ExecutionContext::Interrupt => return Err(EventError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        if mask == 0 {
            return Err(EventError::InvalidMask);
        }
        let current = self.current.ok_or(EventError::InvalidTask)?;
        let index = current.index();
        if index >= N || self.schedule.state(current) != Some(TaskState::Running) {
            return Err(EventError::InvalidTask);
        }
        if self.event_wait_satisfied[index] {
            self.event_wait_satisfied[index] = false;
            return Ok(EventWaitOutcome::Satisfied { bits: event.bits() });
        }
        let expired = deadline.is_some_and(|deadline| has_reached(now, deadline));
        if event.is_waiter(current) {
            if expired {
                event.remove_waiter(current);
                self.event_wait_mask[index] = 0;
                return Err(EventError::Timeout);
            }
            let blocked = match deadline {
                Some(deadline) => self.schedule.block_task_until(current, deadline),
                None => self.schedule.block_task(current),
            };
            if !blocked {
                return Err(EventError::InvalidTask);
            }
            return Ok(EventWaitOutcome::Blocked);
        }
        let bits = event.bits();
        if mode.satisfied(bits, mask) {
            return Ok(EventWaitOutcome::Satisfied { bits });
        }
        if expired {
            return Err(EventError::Timeout);
        }
        if index >= MAX_EVENT_WAITERS || !event.add_waiter(current) {
            return Err(EventError::InvalidTask);
        }
        self.event_wait_mask[index] = mask;
        self.event_wait_mode[index] = mode;
        let blocked = match deadline {
            Some(deadline) => self.schedule.block_task_until(current, deadline),
            None => self.schedule.block_task(current),
        };
        if !blocked {
            event.remove_waiter(current);
            self.event_wait_mask[index] = 0;
            return Err(EventError::InvalidTask);
        }
        Ok(EventWaitOutcome::Blocked)
    }

    /// Starts (or restarts) a software timer bound to `timer`.
    ///
    /// The first successful start binds the handle to a free timer slot; later
    /// starts on the same handle reuse that slot. `ticks` must be non-zero and
    /// is clamped like sleep durations. One-shot timers become inactive after
    /// firing; periodic timers reload from the current tick. Urgent and
    /// kernel-aware interrupt context return their respective errors without
    /// changing the handle or any slot.
    pub fn start_timer_in(
        &mut self,
        timer: &SoftwareTimer,
        mode: TimerMode,
        ticks: Tick,
        callback: TimerCallback,
        context: ExecutionContext,
        now: Tick,
    ) -> Result<TimerId, TimerError> {
        match context {
            ExecutionContext::Urgent => return Err(TimerError::UrgentContext),
            ExecutionContext::Interrupt => return Err(TimerError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        if ticks == 0 {
            return Err(TimerError::InvalidTicks);
        }
        let index = match timer.raw_slot() {
            NO_TIMER_SLOT => {
                let Some(index) = self.timers.iter().position(|slot| !slot.bound) else {
                    return Err(TimerError::Full);
                };
                self.timers[index].bound = true;
                timer.bind_slot(index);
                index
            }
            raw => {
                let index = raw as usize;
                if index >= MAX_SOFTWARE_TIMERS || !self.timers[index].bound {
                    return Err(TimerError::InvalidTimer);
                }
                index
            }
        };
        let slot = &mut self.timers[index];
        slot.active = true;
        slot.mode = mode;
        slot.period = clamp_sleep_ticks(ticks);
        slot.deadline = deadline_after(now, ticks);
        slot.callback = Some(callback);
        Ok(TimerId::from_index(index))
    }

    /// Starts a software timer from thread context.
    pub fn start_timer(
        &mut self,
        timer: &SoftwareTimer,
        mode: TimerMode,
        ticks: Tick,
        callback: TimerCallback,
        now: Tick,
    ) -> Result<TimerId, TimerError> {
        self.start_timer_in(timer, mode, ticks, callback, ExecutionContext::Thread, now)
    }

    /// Stops a software timer, leaving its slot bound to the same handle.
    ///
    /// Stopping an already inactive timer succeeds. An unbound handle returns
    /// [`TimerError::InvalidTimer`]; interrupt contexts return their context
    /// errors without changing the slot.
    pub fn stop_timer_in(
        &mut self,
        timer: &SoftwareTimer,
        context: ExecutionContext,
    ) -> Result<(), TimerError> {
        match context {
            ExecutionContext::Urgent => return Err(TimerError::UrgentContext),
            ExecutionContext::Interrupt => return Err(TimerError::InterruptContext),
            ExecutionContext::Thread => {}
        }
        let index = timer.slot().ok_or(TimerError::InvalidTimer)?;
        if index >= MAX_SOFTWARE_TIMERS || !self.timers[index].bound {
            return Err(TimerError::InvalidTimer);
        }
        self.timers[index].active = false;
        self.timers[index].callback = None;
        Ok(())
    }

    /// Stops a software timer from thread context.
    pub fn stop_timer(&mut self, timer: &SoftwareTimer) -> Result<(), TimerError> {
        self.stop_timer_in(timer, ExecutionContext::Thread)
    }

    /// Returns a read-only snapshot of a bound timer, or `None` for an unbound
    /// handle.
    pub fn timer_info(&self, timer: &SoftwareTimer) -> Option<TimerInfo> {
        let index = timer.slot()?;
        self.timer_info_by_id(TimerId::from_index(index))
    }

    /// Returns a read-only snapshot of a bound timer slot by ID, or `None` if
    /// the slot is unbound or out of range.
    pub fn timer_info_by_id(&self, id: TimerId) -> Option<TimerInfo> {
        let index = id.index();
        let slot = self.timers.get(index)?;
        if !slot.bound {
            return None;
        }
        Some(TimerInfo {
            id: TimerId::from_index(index),
            active: slot.active,
            mode: slot.mode,
            period: slot.period,
            deadline: slot.deadline,
        })
    }

    /// Returns the earliest armed software timer deadline, if any.
    pub fn next_timer_deadline(&self, now: Tick) -> Option<Tick> {
        let mut earliest: Option<Tick> = None;
        for slot in &self.timers {
            if !slot.active {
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

    /// Fires every active software timer whose deadline has been reached and
    /// returns how many callbacks ran.
    ///
    /// One-shot timers are deactivated before their callback runs; periodic
    /// timers reload their deadline from `now`. Callbacks must not call back
    /// into the kernel because this runs with the scheduler borrowed.
    pub fn process_timers(&mut self, now: Tick) -> u32 {
        let mut fired = 0;
        for (index, slot) in self.timers.iter_mut().enumerate() {
            let callback = {
                if !slot.bound || !slot.active || !has_reached(now, slot.deadline) {
                    continue;
                }
                let callback = slot.callback;
                match slot.mode {
                    TimerMode::OneShot => {
                        slot.active = false;
                        slot.callback = None;
                    }
                    TimerMode::Periodic => {
                        slot.deadline = deadline_after(now, slot.period);
                    }
                }
                callback
            };
            if let Some(callback) = callback {
                callback(index as u32);
                fired += 1;
            }
        }
        fired
    }

    /// Returns whether the current task may exit and release its slot.
    ///
    /// A task may exit only while `Running` and owning no mutex. This keeps
    /// mutex waiters and priority inheritance from being orphaned, including
    /// when any nested mutex is still held.
    pub fn can_exit_current(&self) -> Result<(), TaskExitError> {
        let current = self.current.ok_or(TaskExitError::InvalidTask)?;
        let index = current.index();
        if index >= N || self.schedule.state(current) != Some(TaskState::Running) {
            return Err(TaskExitError::InvalidTask);
        }
        if self.held_mutex_count[index] != 0 {
            return Err(TaskExitError::HoldsMutex);
        }
        if self.event_wait_mask[index] != 0 {
            return Err(TaskExitError::InvalidTask);
        }
        Ok(())
    }

    fn reset_task_slot(&mut self, id: TaskId) {
        let index = id.index();
        if index >= N {
            return;
        }
        self.saved_sp[index] = 0;
        self.bounds[index] = None;
        self.stacks[index] = None;
        self.base_priority[index] = DEFAULT_PRIORITY;
        self.effective_priority[index] = DEFAULT_PRIORITY;
        self.clear_held_mutexes(index);
        self.event_wait_mask[index] = 0;
        self.event_wait_mode[index] = EventWaitMode::Any;
        self.event_wait_satisfied[index] = false;
        self.cpu_ticks[index] = 0;
    }

    /// Saves the exiting task's stack pointer, releases its slot, and selects
    /// the next ready task.
    ///
    /// Called from the PendSV switch path after the exiting task has been
    /// switched away. If the current task is not actually allowed to exit the
    /// slot is not freed and the task yields instead, so a malformed exit
    /// request cannot leave stale scheduler state.
    pub fn switch_exit(&mut self, current_sp: u32, now: Tick) -> Option<(TaskId, u32)> {
        if let Some(id) = self.current {
            self.saved_sp[id.index()] = current_sp;
            if self.can_exit_current().is_ok() {
                if self.schedule.free(id) {
                    self.reset_task_slot(id);
                } else {
                    self.record_error(ErrorCode::SchedulerInvalidState, id.index() as u32);
                }
            } else if let Err(error) = self.schedule.apply(id, TaskAction::Yield, now) {
                DIAGNOSTICS.record_error(error);
            }
        }
        self.schedule.wake_expired(now);
        self.process_timers(now);
        self.select_next()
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
        self.process_timers(now);
        self.select_next()
    }

    /// Saves the current task's stack pointer when it has blocked itself via a
    /// blocking primitive such as a mutex or queue.
    ///
    /// Unlike [`Self::switch`], no task action is applied: the task's state was
    /// already changed to `Waiting` and it was recorded on the resource's wait
    /// list before this call. The highest-priority ready task is selected.
    pub fn switch_blocked(&mut self, current_sp: u32, now: Tick) -> Option<(TaskId, u32)> {
        if let Some(id) = self.current {
            self.saved_sp[id.index()] = current_sp;
        }
        self.schedule.wake_expired(now);
        self.process_timers(now);
        self.select_next()
    }

    fn select_next(&mut self) -> Option<(TaskId, u32)> {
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
        self.process_timers(now);
        self.select_next()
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
    use crate::stack::{STACK_CANARY, STACK_FILL_PATTERN};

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
    fn mutex_blocks_waiter_boosts_owner_and_hands_off_highest_priority() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let low = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let mid = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let high = scheduler.register(0x3000, bounds(0), 2).unwrap();
        let mutex = MutexState::new();

        assert_eq!(scheduler.start().unwrap().0, high);
        assert_eq!(
            scheduler
                .switch(0x2F00, TaskAction::Sleep { ticks: 5 }, 0)
                .unwrap()
                .0,
            mid
        );
        assert_eq!(
            scheduler
                .switch(0x1F00, TaskAction::Sleep { ticks: 5 }, 0)
                .unwrap()
                .0,
            low
        );

        assert_eq!(scheduler.lock_mutex(&mutex), Ok(LockOutcome::Acquired));
        assert_eq!(mutex.owner(), Some(low));
        assert_eq!(scheduler.holds_mutex(low), Some(true));
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 1).unwrap().0,
            low
        );

        // At tick 5 both sleepers wake; high is selected and blocks on the
        // mutex, boosting low above mid.
        assert_eq!(
            scheduler.switch(0x0E00, TaskAction::Yield, 5).unwrap().0,
            high
        );
        assert_eq!(scheduler.lock_mutex(&mutex), Ok(LockOutcome::Blocked));
        assert_eq!(scheduler.state(high), Some(TaskState::Waiting));
        assert_eq!(scheduler.effective_priority(low), Some(2));
        assert_eq!(scheduler.effective_priority(high), Some(2));
        assert_eq!(scheduler.effective_priority(mid), Some(1));
        assert_eq!(scheduler.priority(low), Some(0));
        assert_eq!(mutex.owner(), Some(low));
        assert!(mutex.is_waiter(high));

        // Low, boosted to high's priority, is selected ahead of mid.
        assert_eq!(scheduler.switch_blocked(0x3E00, 5).unwrap().0, low);
        assert_eq!(
            scheduler.unlock_mutex(&mutex),
            Ok(UnlockOutcome::HandedOff(high))
        );
        assert_eq!(mutex.owner(), Some(high));
        assert!(!mutex.is_waiter(high));
        assert_eq!(scheduler.state(high), Some(TaskState::Ready));
        assert_eq!(scheduler.holds_mutex(low), Some(false));
        assert_eq!(scheduler.holds_mutex(high), Some(true));
        assert_eq!(scheduler.effective_priority(low), Some(0));
        assert_eq!(scheduler.effective_priority(high), Some(2));

        // The new owner runs next, ahead of the ready medium task.
        assert_eq!(
            scheduler.switch(0x0D00, TaskAction::Yield, 5).unwrap().0,
            high
        );
        assert_eq!(scheduler.unlock_mutex(&mutex), Ok(UnlockOutcome::Unlocked));
        assert!(!mutex.is_locked());
        assert_eq!(scheduler.holds_mutex(high), Some(false));
        assert_eq!(
            scheduler
                .switch(0x3D00, TaskAction::Sleep { ticks: 1 }, 6)
                .unwrap()
                .0,
            mid
        );
    }

    #[test]
    fn mutex_supports_nested_locks_and_rejects_depth_recursive_and_context_errors() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let first = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let second = scheduler
            .register(0x2000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let mutex = MutexState::new();
        let second_mutex = MutexState::new();
        let third_mutex = MutexState::new();
        let fourth_mutex = MutexState::new();
        let fifth_mutex = MutexState::new();

        assert_eq!(scheduler.start().unwrap().0, first);
        assert_eq!(scheduler.lock_mutex(&mutex), Ok(LockOutcome::Acquired));
        assert_eq!(scheduler.holds_mutex(first), Some(true));
        assert_eq!(scheduler.held_mutex_count(first), Some(1));

        assert_eq!(scheduler.lock_mutex(&mutex), Err(MutexError::RecursiveLock));
        assert_eq!(
            scheduler.lock_mutex(&second_mutex),
            Ok(LockOutcome::Acquired)
        );
        assert_eq!(
            scheduler.lock_mutex(&third_mutex),
            Ok(LockOutcome::Acquired)
        );
        assert_eq!(
            scheduler.lock_mutex(&fourth_mutex),
            Ok(LockOutcome::Acquired)
        );
        assert_eq!(scheduler.held_mutex_count(first), Some(4));
        assert_eq!(
            scheduler.lock_mutex(&fourth_mutex),
            Err(MutexError::RecursiveLock)
        );
        assert_eq!(
            scheduler.lock_mutex(&fifth_mutex),
            Err(MutexError::NestedLock)
        );
        assert!(!fifth_mutex.is_locked());
        assert_eq!(
            scheduler.unlock_mutex(&fifth_mutex),
            Err(MutexError::NotOwner)
        );

        // Interrupt context cannot lock or unlock, even for the owner.
        assert_eq!(
            scheduler.lock_mutex_in(&fifth_mutex, ExecutionContext::Interrupt),
            Err(MutexError::InterruptContext)
        );
        assert_eq!(
            scheduler.unlock_mutex_in(&mutex, ExecutionContext::Interrupt),
            Err(MutexError::InterruptContext)
        );
        // Urgent interrupt context reports a distinct error and also leaves
        // the mutexes and scheduler unchanged.
        assert_eq!(
            scheduler.lock_mutex_in(&fifth_mutex, ExecutionContext::Urgent),
            Err(MutexError::UrgentContext)
        );
        assert_eq!(
            scheduler.unlock_mutex_in(&mutex, ExecutionContext::Urgent),
            Err(MutexError::UrgentContext)
        );
        assert_eq!(mutex.owner(), Some(first));
        assert!(!fifth_mutex.is_locked());
        assert_eq!(scheduler.held_mutex_count(first), Some(4));

        assert_eq!(
            scheduler.unlock_mutex(&fourth_mutex),
            Ok(UnlockOutcome::Unlocked)
        );
        assert_eq!(scheduler.held_mutex_count(first), Some(3));
        assert_eq!(scheduler.holds_mutex(first), Some(true));
        assert_eq!(
            scheduler.unlock_mutex(&third_mutex),
            Ok(UnlockOutcome::Unlocked)
        );
        assert_eq!(
            scheduler.unlock_mutex(&second_mutex),
            Ok(UnlockOutcome::Unlocked)
        );
        assert_eq!(scheduler.unlock_mutex(&mutex), Ok(UnlockOutcome::Unlocked));
        assert_eq!(scheduler.held_mutex_count(first), Some(0));
        assert_eq!(scheduler.holds_mutex(first), Some(false));
        assert_eq!(scheduler.unlock_mutex(&mutex), Err(MutexError::NotOwner));

        // A second task cannot unlock a mutex it does not own.
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 1).unwrap().0,
            second
        );
        assert_eq!(scheduler.lock_mutex(&mutex), Ok(LockOutcome::Acquired));
        assert_eq!(
            scheduler.switch(0x1F00, TaskAction::Yield, 2).unwrap().0,
            first
        );
        assert_eq!(scheduler.unlock_mutex(&mutex), Err(MutexError::NotOwner));
        assert_eq!(mutex.owner(), Some(second));
    }

    #[test]
    fn nested_mutex_inheritance_propagates_through_chain_and_unwinds() {
        let mut scheduler = PreemptScheduler::<4>::new();
        let low = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let mid = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let noise = scheduler.register(0x3000, bounds(0), 2).unwrap();
        let high = scheduler.register(0x4000, bounds(0), 3).unwrap();
        let outer = MutexState::new();
        let inner = MutexState::new();

        // HIGH, NOISE, and MID sleep so LOW can acquire the outer mutex.
        assert_eq!(scheduler.start().unwrap().0, high);
        assert_eq!(
            scheduler
                .switch(0x4F00, TaskAction::Sleep { ticks: 5 }, 0)
                .unwrap()
                .0,
            noise
        );
        assert_eq!(
            scheduler
                .switch(0x3F00, TaskAction::Sleep { ticks: 10 }, 0)
                .unwrap()
                .0,
            mid
        );
        assert_eq!(
            scheduler
                .switch(0x2F00, TaskAction::Sleep { ticks: 2 }, 0)
                .unwrap()
                .0,
            low
        );
        assert_eq!(scheduler.lock_mutex(&outer), Ok(LockOutcome::Acquired));
        assert_eq!(scheduler.held_mutex_count(low), Some(1));

        // At tick 2 MID wakes, acquires the inner mutex, then blocks on the
        // outer mutex held by LOW. LOW inherits MID's base priority (1).
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 2).unwrap().0,
            mid
        );
        assert_eq!(scheduler.lock_mutex(&inner), Ok(LockOutcome::Acquired));
        assert_eq!(scheduler.lock_mutex(&outer), Ok(LockOutcome::Blocked));
        assert_eq!(scheduler.held_mutex_count(mid), Some(1));
        assert_eq!(scheduler.effective_priority(mid), Some(1));
        assert_eq!(scheduler.effective_priority(low), Some(1));
        assert_eq!(scheduler.switch_blocked(0x2E00, 2).unwrap().0, low);

        // At tick 5 HIGH wakes and blocks on the inner mutex held by MID.
        // HIGH's priority must pass through MID to LOW so LOW outranks NOISE.
        assert_eq!(
            scheduler.switch(0x0E00, TaskAction::Yield, 5).unwrap().0,
            high
        );
        assert_eq!(scheduler.lock_mutex(&inner), Ok(LockOutcome::Blocked));
        assert_eq!(scheduler.effective_priority(high), Some(3));
        assert_eq!(scheduler.effective_priority(mid), Some(3));
        assert_eq!(scheduler.effective_priority(low), Some(3));
        assert_eq!(scheduler.effective_priority(noise), Some(2));
        assert_eq!(scheduler.switch_blocked(0x4E00, 5).unwrap().0, low);

        // At tick 10 NOISE becomes ready, but LOW's transitive boost keeps it
        // running ahead of NOISE until it releases the outer mutex.
        assert_eq!(
            scheduler.switch(0x0E00, TaskAction::Yield, 10).unwrap().0,
            low
        );
        assert_eq!(
            scheduler.unlock_mutex(&outer),
            Ok(UnlockOutcome::HandedOff(mid))
        );
        assert_eq!(scheduler.held_mutex_count(low), Some(0));
        assert_eq!(scheduler.effective_priority(low), Some(0));
        assert_eq!(scheduler.held_mutex_count(mid), Some(2));
        assert_eq!(scheduler.effective_priority(mid), Some(3));
        assert_eq!(
            scheduler.switch(0x0D00, TaskAction::Yield, 10).unwrap().0,
            mid
        );

        // MID unlocks the outer mutex first; it still inherits from HIGH
        // through the inner mutex until that handoff completes.
        assert_eq!(scheduler.unlock_mutex(&outer), Ok(UnlockOutcome::Unlocked));
        assert_eq!(scheduler.held_mutex_count(mid), Some(1));
        assert_eq!(scheduler.effective_priority(mid), Some(3));
        assert_eq!(
            scheduler.unlock_mutex(&inner),
            Ok(UnlockOutcome::HandedOff(high))
        );
        assert_eq!(scheduler.held_mutex_count(mid), Some(0));
        assert_eq!(scheduler.effective_priority(mid), Some(1));
        assert_eq!(scheduler.held_mutex_count(high), Some(1));
        assert_eq!(
            scheduler.switch(0x2D00, TaskAction::Yield, 10).unwrap().0,
            high
        );
        assert_eq!(scheduler.unlock_mutex(&inner), Ok(UnlockOutcome::Unlocked));
        assert_eq!(scheduler.held_mutex_count(high), Some(0));
        assert_eq!(
            scheduler
                .switch(0x4D00, TaskAction::Sleep { ticks: 1 }, 10)
                .unwrap()
                .0,
            noise
        );
    }

    #[test]
    fn nested_mutex_timeout_unwinds_inheritance_level_by_level() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let low = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let mid = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let high = scheduler.register(0x3000, bounds(0), 2).unwrap();
        let outer = MutexState::new();
        let inner = MutexState::new();

        assert_eq!(scheduler.start().unwrap().0, high);
        assert_eq!(
            scheduler
                .switch(0x3F00, TaskAction::Sleep { ticks: 5 }, 0)
                .unwrap()
                .0,
            mid
        );
        assert_eq!(
            scheduler
                .switch(0x2F00, TaskAction::Sleep { ticks: 2 }, 0)
                .unwrap()
                .0,
            low
        );
        assert_eq!(scheduler.lock_mutex(&outer), Ok(LockOutcome::Acquired));
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 2).unwrap().0,
            mid
        );
        assert_eq!(scheduler.lock_mutex(&inner), Ok(LockOutcome::Acquired));
        assert_eq!(
            scheduler.lock_mutex_until(&outer, ExecutionContext::Thread, Some(20), 2),
            Ok(LockOutcome::Blocked)
        );
        assert_eq!(scheduler.effective_priority(low), Some(1));
        assert_eq!(scheduler.switch_blocked(0x2E00, 2).unwrap().0, low);

        assert_eq!(
            scheduler.switch(0x0E00, TaskAction::Yield, 5).unwrap().0,
            high
        );
        assert_eq!(
            scheduler.lock_mutex_until(&inner, ExecutionContext::Thread, Some(10), 5),
            Ok(LockOutcome::Blocked)
        );
        assert_eq!(scheduler.effective_priority(mid), Some(2));
        assert_eq!(scheduler.effective_priority(low), Some(2));
        assert_eq!(scheduler.switch_blocked(0x3E00, 5).unwrap().0, low);

        // HIGH times out on the inner mutex at tick 10. MID keeps its base
        // priority, and that base priority still reaches LOW through the
        // outer mutex wait.
        assert_eq!(
            scheduler.switch(0x0E00, TaskAction::Yield, 10).unwrap().0,
            high
        );
        assert_eq!(
            scheduler.finish_mutex_wait(&inner, ExecutionContext::Thread, Some(10), 10),
            Ok(MutexWaitOutcome::TimedOut)
        );
        assert_eq!(scheduler.effective_priority(high), Some(2));
        assert_eq!(scheduler.effective_priority(mid), Some(1));
        assert_eq!(scheduler.effective_priority(low), Some(1));
        assert_eq!(scheduler.state(mid), Some(TaskState::Waiting));
        assert_eq!(scheduler.state(low), Some(TaskState::Ready));

        // MID then times out on the outer mutex at tick 20, so LOW drops back
        // to its base priority and can be unlocked without a waiter.
        assert_eq!(
            scheduler
                .switch(0x3D00, TaskAction::Sleep { ticks: 100 }, 10)
                .unwrap()
                .0,
            low
        );
        assert_eq!(
            scheduler.switch(0x0E00, TaskAction::Yield, 20).unwrap().0,
            mid
        );
        assert_eq!(
            scheduler.finish_mutex_wait(&outer, ExecutionContext::Thread, Some(20), 20),
            Ok(MutexWaitOutcome::TimedOut)
        );
        assert_eq!(scheduler.effective_priority(mid), Some(1));
        assert_eq!(scheduler.effective_priority(low), Some(0));
        assert_eq!(scheduler.held_mutex_count(mid), Some(1));
        assert_eq!(
            scheduler
                .switch(0x2D00, TaskAction::Sleep { ticks: 1 }, 20)
                .unwrap()
                .0,
            low
        );
        assert_eq!(scheduler.unlock_mutex(&outer), Ok(UnlockOutcome::Unlocked));
        assert_eq!(scheduler.held_mutex_count(low), Some(0));
    }

    #[test]
    fn mutex_handoff_breaks_equal_priority_ties_by_task_id() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let owner = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let first_waiter = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let second_waiter = scheduler.register(0x3000, bounds(0), 1).unwrap();
        let mutex = MutexState::new();

        // Start owner by sleeping the two higher-priority tasks first.
        assert_eq!(scheduler.start().unwrap().0, first_waiter);
        assert_eq!(
            scheduler
                .switch(0x2F00, TaskAction::Sleep { ticks: 10 }, 0)
                .unwrap()
                .0,
            second_waiter
        );
        assert_eq!(
            scheduler
                .switch(0x3F00, TaskAction::Sleep { ticks: 10 }, 0)
                .unwrap()
                .0,
            owner
        );
        assert_eq!(scheduler.lock_mutex(&mutex), Ok(LockOutcome::Acquired));
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 10).unwrap().0,
            first_waiter
        );
        assert_eq!(scheduler.lock_mutex(&mutex), Ok(LockOutcome::Blocked));
        assert_eq!(
            scheduler.switch_blocked(0x2E00, 10).unwrap().0,
            second_waiter
        );
        assert_eq!(scheduler.lock_mutex(&mutex), Ok(LockOutcome::Blocked));
        assert_eq!(scheduler.switch_blocked(0x3E00, 10).unwrap().0, owner);

        assert_eq!(scheduler.effective_priority(owner), Some(1));
        assert_eq!(
            scheduler.unlock_mutex(&mutex),
            Ok(UnlockOutcome::HandedOff(first_waiter))
        );
        assert_eq!(mutex.owner(), Some(first_waiter));
        assert!(mutex.is_waiter(second_waiter));
        assert_eq!(scheduler.effective_priority(first_waiter), Some(1));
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

    #[test]
    fn queue_receive_blocks_and_nonblocking_send_wakes_highest_priority_waiter() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let low = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let mid = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let high = scheduler.register(0x3000, bounds(0), 2).unwrap();
        let queue = MessageQueue::<2>::new();

        assert_eq!(scheduler.start().unwrap().0, high);
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Blocked)
        );
        assert_eq!(scheduler.state(high), Some(TaskState::Waiting));
        assert_eq!(scheduler.switch_blocked(0x2F00, 0).unwrap().0, mid);
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Blocked)
        );
        assert_eq!(scheduler.switch_blocked(0x1F00, 0).unwrap().0, low);

        // Non-blocking send (the ISR-safe path) wakes the higher-priority
        // receiver, not the medium one.
        assert_eq!(scheduler.queue_try_send(&queue, 42), Ok(true));
        assert_eq!(scheduler.state(high), Some(TaskState::Ready));
        assert_eq!(scheduler.state(mid), Some(TaskState::Waiting));
        assert_eq!(queue.len(), 1);

        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 1).unwrap().0,
            high
        );
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Received {
                value: 42,
                woke_sender: false
            })
        );
        assert_eq!(
            scheduler
                .switch(0x2E00, TaskAction::Sleep { ticks: 5 }, 2)
                .unwrap()
                .0,
            low
        );
        assert_eq!(scheduler.queue_try_send(&queue, 7), Ok(true));
        assert_eq!(scheduler.state(mid), Some(TaskState::Ready));
        assert_eq!(
            scheduler.switch(0x0E00, TaskAction::Yield, 3).unwrap().0,
            mid
        );
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Received {
                value: 7,
                woke_sender: false
            })
        );
    }

    #[test]
    fn queue_blocks_sender_when_full_and_receive_wakes_highest_priority_sender() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let low = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let mid = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let high = scheduler.register(0x3000, bounds(0), 2).unwrap();
        let queue = MessageQueue::<1>::new();

        assert_eq!(scheduler.start().unwrap().0, high);
        assert_eq!(scheduler.queue_try_send(&queue, 1), Ok(false));
        assert_eq!(
            scheduler
                .switch(0x2F00, TaskAction::Sleep { ticks: 1 }, 0)
                .unwrap()
                .0,
            mid
        );
        assert_eq!(
            scheduler.queue_send(&queue, 2, ExecutionContext::Thread),
            Ok(SendOutcome::Blocked)
        );
        assert_eq!(scheduler.state(mid), Some(TaskState::Waiting));
        assert_eq!(scheduler.switch_blocked(0x1F00, 0).unwrap().0, low);
        assert_eq!(
            scheduler.queue_send(&queue, 3, ExecutionContext::Thread),
            Ok(SendOutcome::Blocked)
        );
        assert_eq!(scheduler.state(low), Some(TaskState::Waiting));
        assert_eq!(scheduler.switch_blocked(0x0F00, 0), None);
        assert_eq!(scheduler.switch_from_idle(1).unwrap().0, high);

        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Received {
                value: 1,
                woke_sender: true
            })
        );
        assert_eq!(scheduler.state(mid), Some(TaskState::Ready));
        assert_eq!(scheduler.state(low), Some(TaskState::Waiting));

        assert_eq!(
            scheduler
                .switch(0x2E00, TaskAction::Sleep { ticks: 1 }, 1)
                .unwrap()
                .0,
            mid
        );
        assert_eq!(
            scheduler.queue_send(&queue, 2, ExecutionContext::Thread),
            Ok(SendOutcome::Sent {
                woke_receiver: false
            })
        );
        assert_eq!(
            scheduler.switch(0x1F00, TaskAction::Sleep { ticks: 2 }, 1),
            None
        );
        assert_eq!(scheduler.switch_from_idle(2).unwrap().0, high);
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Received {
                value: 2,
                woke_sender: true
            })
        );
        assert_eq!(scheduler.state(low), Some(TaskState::Ready));
        assert_eq!(
            scheduler
                .switch(0x2D00, TaskAction::Sleep { ticks: 1 }, 2)
                .unwrap()
                .0,
            low
        );
        assert_eq!(
            scheduler.queue_send(&queue, 3, ExecutionContext::Thread),
            Ok(SendOutcome::Sent {
                woke_receiver: false
            })
        );
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Sleep { ticks: 1 }, 2),
            None
        );
        assert_eq!(scheduler.switch_from_idle(3).unwrap().0, high);
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Received {
                value: 3,
                woke_sender: false
            })
        );
    }

    #[test]
    fn queue_rejects_blocking_operations_from_interrupt_context() {
        let mut scheduler = PreemptScheduler::<1>::new();
        let task = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let queue = MessageQueue::<2>::new();

        assert_eq!(scheduler.start().unwrap().0, task);
        assert_eq!(
            scheduler.queue_send(&queue, 5, ExecutionContext::Interrupt),
            Err(QueueError::InterruptContext)
        );
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Interrupt),
            Err(QueueError::InterruptContext)
        );
        // Urgent context has its own error and must not alter queue or task
        // state either.
        assert_eq!(
            scheduler.queue_send(&queue, 5, ExecutionContext::Urgent),
            Err(QueueError::UrgentContext)
        );
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Urgent),
            Err(QueueError::UrgentContext)
        );
        assert!(queue.is_empty());
        assert_eq!(scheduler.state(task), Some(TaskState::Running));

        // Non-blocking send is allowed in interrupt context.
        assert_eq!(scheduler.queue_try_send(&queue, 7), Ok(false));
        assert_eq!(scheduler.queue_try_send(&queue, 8), Ok(false));
        assert_eq!(scheduler.queue_try_send(&queue, 9), Err(QueueError::Full));
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Received {
                value: 7,
                woke_sender: false
            })
        );
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Received {
                value: 8,
                woke_sender: false
            })
        );
        assert_eq!(
            scheduler.queue_receive(&queue, ExecutionContext::Thread),
            Ok(ReceiveOutcome::Blocked)
        );
        assert_eq!(scheduler.state(task), Some(TaskState::Waiting));
    }

    #[test]
    fn task_info_is_a_read_only_snapshot_with_stack_peak() {
        let stack: &'static mut [u32] = Box::leak(vec![STACK_FILL_PATTERN; 128].into_boxed_slice());
        stack[0] = STACK_CANARY;
        stack[100] = 0x1234_5678; // lowest touched word: 28 words used through top
        let stack_bounds = StackBounds::new(0x2000_0000, 0x2000_0000 + 128 * 4).unwrap();

        let mut scheduler = PreemptScheduler::<2>::new();
        let task = scheduler
            .register_with_stack(0x2000_1000, stack_bounds, 2, stack)
            .unwrap();
        let plain = scheduler.register(0x3000, bounds(0), 1).unwrap();

        assert_eq!(scheduler.task_count(), 2);
        assert_eq!(scheduler.task_info(TaskId::from_index(5)), None);

        let before = scheduler.task_info(task).unwrap();
        assert_eq!(before.id, task);
        assert_eq!(before.state, TaskState::Ready);
        assert_eq!(before.priority, 2);
        assert_eq!(before.effective_priority, 2);
        assert_eq!(before.stack_used_words, 28);
        assert_eq!(before.stack_total_words, 128);
        assert_eq!(before.stack_used_bytes(), 112);
        assert_eq!(before.stack_total_bytes(), 512);
        assert_eq!(before.cpu_ticks, 0);

        // Repeated snapshots are identical and do not mutate the scheduler.
        assert_eq!(scheduler.task_info(task), Some(before));
        assert_eq!(scheduler.state(task), Some(TaskState::Ready));

        let plain_info = scheduler.task_info(plain).unwrap();
        assert_eq!(plain_info.state, TaskState::Ready);
        assert_eq!(plain_info.priority, 1);
        assert_eq!(plain_info.stack_used_words, 0);
        assert_eq!(plain_info.stack_total_words, 0x4000 / 4);

        // A running task is reported as Running without changing its state.
        assert_eq!(scheduler.start().unwrap().0, task);
        let running = scheduler.task_info(task).unwrap();
        assert_eq!(running.state, TaskState::Running);
        assert_eq!(running.stack_used_words, 28);
        assert_eq!(scheduler.state(task), Some(TaskState::Running));
    }

    #[test]
    fn cpu_ticks_accumulate_per_registered_task_and_wrap() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let first = scheduler
            .register(0x1000, bounds(0), DEFAULT_PRIORITY)
            .unwrap();
        let second = scheduler
            .register(0x2000, bounds(0), DEFAULT_PRIORITY)
            .unwrap();

        scheduler.account_cpu(first, 0);
        scheduler.account_cpu(TaskId::from_index(9), 5);
        assert_eq!(scheduler.task_info(first).unwrap().cpu_ticks, 0);
        assert_eq!(scheduler.task_info(second).unwrap().cpu_ticks, 0);

        scheduler.account_cpu(first, 7);
        scheduler.account_cpu(second, 3);
        scheduler.account_cpu(first, 5);
        assert_eq!(scheduler.task_info(first).unwrap().cpu_ticks, 12);
        assert_eq!(scheduler.task_info(second).unwrap().cpu_ticks, 3);

        scheduler.account_cpu(second, u32::MAX - 1);
        assert_eq!(scheduler.task_info(second).unwrap().cpu_ticks, 1);
        assert_eq!(scheduler.task_info(first).unwrap().cpu_ticks, 12);
    }

    #[test]
    fn cpu_accounting_rejects_stale_baseline_tick_delta() {
        // A boot self-test can leave a stale baseline of 7 while the timer
        // restarts at 0. The next tick of 1 must not wrap into a huge delta.
        assert_eq!(elapsed_ticks(7, 1), None);
        assert_eq!(elapsed_ticks(7, 7), Some(0));
        assert_eq!(elapsed_ticks(7, 8), Some(1));
        // A real u32 tick wrap remains a small positive elapsed count.
        assert_eq!(elapsed_ticks(u32::MAX, 0), Some(1));
    }

    #[test]
    fn event_waits_for_any_or_all_and_signal_wakes_matching_waiters() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let first = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let second = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let third = scheduler.register(0x3000, bounds(0), 2).unwrap();
        let event = EventState::new();

        assert_eq!(scheduler.start().unwrap().0, third);
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                0b0011,
                ExecutionContext::Thread,
                None,
                0
            ),
            Ok(EventWaitOutcome::Blocked)
        );
        assert!(event.is_waiter(third));
        assert_eq!(scheduler.switch_blocked(0x3F00, 0).unwrap().0, second);
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::All,
                0b0011,
                ExecutionContext::Thread,
                None,
                0
            ),
            Ok(EventWaitOutcome::Blocked)
        );
        assert_eq!(scheduler.switch_blocked(0x2F00, 0).unwrap().0, first);
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::All,
                0b0100,
                ExecutionContext::Thread,
                None,
                0
            ),
            Ok(EventWaitOutcome::Blocked)
        );

        // Setting bit 0 satisfies the Any waiter only.
        assert_eq!(
            scheduler.event_set(&event, 0b0001, ExecutionContext::Thread),
            Ok(true)
        );
        assert_eq!(event.bits(), 0b0001);
        assert_eq!(scheduler.state(third), Some(TaskState::Ready));
        assert_eq!(scheduler.state(second), Some(TaskState::Waiting));
        assert_eq!(scheduler.state(first), Some(TaskState::Waiting));
        assert!(!event.is_waiter(third));
        assert!(event.is_waiter(second));
        assert!(event.is_waiter(first));

        // Setting bit 1 completes the All waiter; the Any waiter gets the
        // latched bits back.
        assert_eq!(
            scheduler.event_set(&event, 0b0010, ExecutionContext::Interrupt),
            Ok(true)
        );
        assert_eq!(event.bits(), 0b0011);
        assert_eq!(scheduler.state(second), Some(TaskState::Ready));
        assert_eq!(scheduler.state(first), Some(TaskState::Waiting));

        // The event remains latched and clear is explicit.
        assert_eq!(
            scheduler.event_clear(&event, 0b0001, ExecutionContext::Thread),
            Ok(0b0010)
        );
        assert_eq!(event.bits(), 0b0010);
        assert_eq!(
            scheduler.event_set(&event, 0b0100, ExecutionContext::Thread),
            Ok(true)
        );
        assert_eq!(scheduler.state(first), Some(TaskState::Ready));
        assert!(!event.is_waiter(first));

        // Resume the highest-priority waiter first and observe satisfaction.
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 0).unwrap().0,
            third
        );
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                0b0011,
                ExecutionContext::Thread,
                None,
                0
            ),
            Ok(EventWaitOutcome::Satisfied { bits: 0b0110 })
        );
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                0b0011,
                ExecutionContext::Thread,
                None,
                0
            ),
            Ok(EventWaitOutcome::Satisfied { bits: 0b0110 })
        );
    }

    #[test]
    fn event_wait_timeout_removes_waiter_and_zero_timeout_polls() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let first = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let second = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let event = EventState::new();

        assert_eq!(scheduler.start().unwrap().0, second);
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                0b1000,
                ExecutionContext::Thread,
                Some(5),
                0
            ),
            Ok(EventWaitOutcome::Blocked)
        );
        assert!(event.is_waiter(second));
        assert_eq!(scheduler.switch_blocked(0x2F00, 0).unwrap().0, first);
        // First also blocks on a longer timeout; second expires at tick 5.
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                0b1000,
                ExecutionContext::Thread,
                Some(20),
                0
            ),
            Ok(EventWaitOutcome::Blocked)
        );
        assert_eq!(scheduler.switch_blocked(0x1F00, 4), None);
        assert_eq!(scheduler.state(second), Some(TaskState::Waiting));
        assert_eq!(scheduler.switch_from_idle(5).unwrap().0, second);
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                0b1000,
                ExecutionContext::Thread,
                Some(5),
                5
            ),
            Err(EventError::Timeout)
        );
        assert!(!event.is_waiter(second));
        assert_eq!(scheduler.state(first), Some(TaskState::Waiting));

        // Zero timeout polls the bits and never blocks.
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                0b1000,
                ExecutionContext::Thread,
                Some(5),
                5
            ),
            Err(EventError::Timeout)
        );
        assert_eq!(
            scheduler.event_clear(&event, 0, ExecutionContext::Thread),
            Err(EventError::InvalidMask)
        );
        assert_eq!(
            scheduler.event_set(&event, 0, ExecutionContext::Thread),
            Err(EventError::InvalidMask)
        );
        assert_eq!(
            scheduler.event_set(&event, 1, ExecutionContext::Urgent),
            Err(EventError::UrgentContext)
        );
        assert_eq!(
            scheduler.event_clear(&event, 1, ExecutionContext::Urgent),
            Err(EventError::UrgentContext)
        );
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                1,
                ExecutionContext::Interrupt,
                None,
                5
            ),
            Err(EventError::InterruptContext)
        );
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                1,
                ExecutionContext::Urgent,
                None,
                5
            ),
            Err(EventError::UrgentContext)
        );
        assert_eq!(event.bits(), 0);
        assert_eq!(
            scheduler.event_set(&event, 0b1000, ExecutionContext::Thread),
            Ok(true)
        );
        assert_eq!(scheduler.state(first), Some(TaskState::Ready));
        assert_eq!(
            scheduler
                .switch(0x0E00, TaskAction::Sleep { ticks: 1 }, 20)
                .unwrap()
                .0,
            first
        );
        assert_eq!(
            scheduler.event_wait_until(
                &event,
                EventWaitMode::Any,
                0b1000,
                ExecutionContext::Thread,
                Some(20),
                20
            ),
            Ok(EventWaitOutcome::Satisfied { bits: 0b1000 })
        );
    }

    #[test]
    fn queue_timeouts_clean_up_waiter_bits_and_preserve_resource_wakes() {
        let mut scheduler = PreemptScheduler::<2>::new();
        let first = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let second = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let queue = MessageQueue::<1>::new();

        // Empty receive times out and removes its waiter bit.
        assert_eq!(scheduler.start().unwrap().0, second);
        assert_eq!(
            scheduler.queue_receive_until(&queue, ExecutionContext::Thread, Some(5), 0),
            Ok(ReceiveOutcome::Blocked)
        );
        assert!(queue.is_receive_waiter(second));
        assert_eq!(scheduler.switch_blocked(0x2F00, 0).unwrap().0, first);
        // Zero timeout on an empty queue returns Timeout without blocking.
        assert_eq!(
            scheduler.queue_receive_until(&queue, ExecutionContext::Thread, Some(0), 0),
            Err(QueueError::Timeout)
        );
        assert!(!queue.is_receive_waiter(first));
        // First blocks with a longer timeout; second expires at tick 5.
        assert_eq!(
            scheduler.queue_receive_until(&queue, ExecutionContext::Thread, Some(20), 0),
            Ok(ReceiveOutcome::Blocked)
        );
        assert_eq!(scheduler.switch_blocked(0x1F00, 5).unwrap().0, second);
        assert_eq!(
            scheduler.queue_receive_until(&queue, ExecutionContext::Thread, Some(5), 5),
            Err(QueueError::Timeout)
        );
        assert!(!queue.is_receive_waiter(second));

        // A non-blocking send wakes the still-waiting receiver first.
        assert_eq!(scheduler.queue_try_send(&queue, 10), Ok(true));
        assert_eq!(scheduler.state(first), Some(TaskState::Ready));
        // Full queue send times out and removes its send waiter bit.
        assert_eq!(
            scheduler.queue_send_until(&queue, 20, ExecutionContext::Thread, Some(6), 5),
            Ok(SendOutcome::Blocked)
        );
        assert!(queue.is_send_waiter(second));
        // First is already Ready from the non-blocking send, so it runs while
        // second waits. Both have deadlines at tick 6; the higher-priority
        // second wins the wake-up.
        assert_eq!(scheduler.switch_blocked(0x2E00, 5).unwrap().0, first);
        assert_eq!(
            scheduler.switch(0x1F00, TaskAction::Sleep { ticks: 1 }, 5),
            None
        );
        assert_eq!(scheduler.switch_from_idle(6).unwrap().0, second);
        assert_eq!(
            scheduler.queue_send_until(&queue, 20, ExecutionContext::Thread, Some(6), 6),
            Err(QueueError::Timeout)
        );
        assert!(!queue.is_send_waiter(second));

        // A resource wake before the deadline still wins and lets the retry
        // complete.
        assert_eq!(
            scheduler.queue_send_until(&queue, 20, ExecutionContext::Thread, Some(10), 6),
            Ok(SendOutcome::Blocked)
        );
        assert_eq!(scheduler.switch_blocked(0x2D00, 6).unwrap().0, first);
        assert_eq!(
            scheduler.queue_receive_until(&queue, ExecutionContext::Thread, None, 7),
            Ok(ReceiveOutcome::Received {
                value: 10,
                woke_sender: true
            })
        );
        assert_eq!(scheduler.state(second), Some(TaskState::Ready));
        assert!(!queue.is_send_waiter(second));
        assert_eq!(
            scheduler.switch(0x1E00, TaskAction::Yield, 8).unwrap().0,
            second
        );
        assert_eq!(
            scheduler.queue_send_until(&queue, 20, ExecutionContext::Thread, Some(10), 8),
            Ok(SendOutcome::Sent {
                woke_receiver: false
            })
        );
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn mutex_timeout_cleans_up_waiter_and_restores_priority_inheritance() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let low = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let mid = scheduler.register(0x2000, bounds(0), 1).unwrap();
        let high = scheduler.register(0x3000, bounds(0), 2).unwrap();
        let mutex = MutexState::new();

        assert_eq!(scheduler.start().unwrap().0, high);
        assert_eq!(
            scheduler
                .switch(0x3F00, TaskAction::Sleep { ticks: 5 }, 0)
                .unwrap()
                .0,
            mid
        );
        assert_eq!(
            scheduler
                .switch(0x2F00, TaskAction::Sleep { ticks: 5 }, 0)
                .unwrap()
                .0,
            low
        );
        assert_eq!(scheduler.lock_mutex(&mutex), Ok(LockOutcome::Acquired));

        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Yield, 5).unwrap().0,
            high
        );
        // Zero timeout on a held mutex fails immediately without a waiter.
        assert_eq!(
            scheduler.lock_mutex_until(&mutex, ExecutionContext::Thread, Some(5), 5),
            Err(MutexError::Timeout)
        );
        assert!(!mutex.is_waiter(high));
        // High waits until tick 10; low is boosted meanwhile.
        assert_eq!(
            scheduler.lock_mutex_until(&mutex, ExecutionContext::Thread, Some(10), 5),
            Ok(LockOutcome::Blocked)
        );
        assert!(mutex.is_waiter(high));
        assert_eq!(scheduler.effective_priority(low), Some(2));
        assert_eq!(scheduler.switch_blocked(0x3E00, 5).unwrap().0, low);

        // At tick 10 high's wait expires; finish_mutex_wait removes it and
        // drops low's inherited priority back to base.
        assert_eq!(
            scheduler.switch(0x0E00, TaskAction::Yield, 10).unwrap().0,
            high
        );
        assert_eq!(
            scheduler.finish_mutex_wait(&mutex, ExecutionContext::Thread, Some(10), 10),
            Ok(MutexWaitOutcome::TimedOut)
        );
        assert!(!mutex.is_waiter(high));
        assert_eq!(scheduler.effective_priority(low), Some(0));
        assert_eq!(mutex.owner(), Some(low));
        // With high no longer boosting low, the ready medium task runs next.
        assert_eq!(
            scheduler
                .switch(0x3D00, TaskAction::Sleep { ticks: 1 }, 10)
                .unwrap()
                .0,
            mid
        );
        assert_eq!(
            scheduler
                .switch(0x2D00, TaskAction::Sleep { ticks: 1 }, 10)
                .unwrap()
                .0,
            low
        );
        // At tick 11 high wakes and blocks on the mutex with a deadline that
        // will be passed before it resumes. Low is boosted above mid again.
        assert_eq!(
            scheduler.switch(0x0D00, TaskAction::Sleep { ticks: 1 }, 10),
            None
        );
        assert_eq!(scheduler.switch_from_idle(11).unwrap().0, high);
        assert_eq!(
            scheduler.lock_mutex_until(&mutex, ExecutionContext::Thread, Some(20), 11),
            Ok(LockOutcome::Blocked)
        );
        assert_eq!(scheduler.effective_priority(low), Some(2));
        assert_eq!(scheduler.switch_blocked(0x3C00, 11).unwrap().0, low);
        // A handoff that completes before the deadline wins even if the
        // waiter resumes after the deadline tick.
        assert_eq!(
            scheduler.unlock_mutex(&mutex),
            Ok(UnlockOutcome::HandedOff(high))
        );
        assert_eq!(
            scheduler.switch(0x0C00, TaskAction::Yield, 21).unwrap().0,
            high
        );
        assert_eq!(
            scheduler.finish_mutex_wait(&mutex, ExecutionContext::Thread, Some(20), 21),
            Ok(MutexWaitOutcome::Acquired)
        );
        assert_eq!(mutex.owner(), Some(high));
        assert_eq!(scheduler.unlock_mutex(&mutex), Ok(UnlockOutcome::Unlocked));
    }

    #[test]
    fn software_timers_fire_one_shot_and_periodic_and_can_stop() {
        use core::sync::atomic::{AtomicU32, Ordering};
        static FIRED: AtomicU32 = AtomicU32::new(0);
        extern "C" fn callback(_id: u32) {
            FIRED.fetch_add(1, Ordering::SeqCst);
        }

        let mut scheduler = PreemptScheduler::<1>::new();
        let task = scheduler
            .register(0x1000, bounds(0), DEFAULT_PRIORITY)
            .unwrap();
        assert_eq!(scheduler.start().unwrap().0, task);

        let one_shot = SoftwareTimer::new();
        let periodic = SoftwareTimer::new();
        let one_id = scheduler
            .start_timer(&one_shot, TimerMode::OneShot, 2, callback, 0)
            .unwrap();
        assert_eq!(one_id.index(), 0);
        let info = scheduler.timer_info(&one_shot).unwrap();
        assert!(info.active);
        assert_eq!(info.mode, TimerMode::OneShot);
        assert_eq!(info.period, 2);
        assert_eq!(info.deadline, 2);
        assert_eq!(scheduler.next_timer_deadline(0), Some(2));

        assert_eq!(scheduler.process_timers(1), 0);
        assert_eq!(scheduler.process_timers(2), 1);
        assert_eq!(FIRED.load(Ordering::SeqCst), 1);
        assert!(!scheduler.timer_info(&one_shot).unwrap().active);
        assert_eq!(scheduler.process_timers(3), 0);

        let periodic_id = scheduler
            .start_timer(&periodic, TimerMode::Periodic, 3, callback, 3)
            .unwrap();
        assert_ne!(periodic_id, one_id);
        assert_eq!(scheduler.timer_info(&periodic).unwrap().deadline, 6);
        assert_eq!(scheduler.process_timers(6), 1);
        assert_eq!(scheduler.timer_info(&periodic).unwrap().deadline, 9);
        assert_eq!(scheduler.process_timers(8), 0);
        assert_eq!(scheduler.process_timers(9), 1);
        assert_eq!(FIRED.load(Ordering::SeqCst), 3);
        assert!(scheduler.timer_info(&periodic).unwrap().active);

        scheduler.stop_timer(&periodic).unwrap();
        assert!(!scheduler.timer_info(&periodic).unwrap().active);
        assert_eq!(scheduler.process_timers(12), 0);

        // Restarting a handle reuses its original slot.
        let restarted = scheduler
            .start_timer(&periodic, TimerMode::OneShot, 1, callback, 12)
            .unwrap();
        assert_eq!(restarted, periodic_id);
        assert_eq!(scheduler.process_timers(13), 1);
        assert_eq!(FIRED.load(Ordering::SeqCst), 4);

        // Timer expiry also runs from the scheduler switch path.
        let switched = scheduler
            .start_timer(&one_shot, TimerMode::OneShot, 1, callback, 12)
            .unwrap();
        assert_eq!(switched, one_id);
        assert_eq!(
            scheduler.switch(0x0F00, TaskAction::Sleep { ticks: 1 }, 14),
            None
        );
        assert_eq!(FIRED.load(Ordering::SeqCst), 5);
        assert_eq!(scheduler.switch_from_idle(15).unwrap().0, task);
    }

    #[test]
    fn software_timer_errors_capacity_and_context_rejection() {
        use core::sync::atomic::{AtomicU32, Ordering};
        static FIRED: AtomicU32 = AtomicU32::new(0);
        extern "C" fn callback(_id: u32) {
            FIRED.fetch_add(1, Ordering::SeqCst);
        }

        let mut scheduler = PreemptScheduler::<1>::new();
        let handle = SoftwareTimer::new();
        assert_eq!(scheduler.stop_timer(&handle), Err(TimerError::InvalidTimer));
        assert_eq!(scheduler.timer_info(&handle), None);
        assert_eq!(
            scheduler.start_timer(&handle, TimerMode::OneShot, 0, callback, 0),
            Err(TimerError::InvalidTicks)
        );
        assert_eq!(
            scheduler.start_timer_in(
                &handle,
                TimerMode::OneShot,
                2,
                callback,
                ExecutionContext::Interrupt,
                0
            ),
            Err(TimerError::InterruptContext)
        );
        assert_eq!(
            scheduler.start_timer_in(
                &handle,
                TimerMode::OneShot,
                2,
                callback,
                ExecutionContext::Urgent,
                0
            ),
            Err(TimerError::UrgentContext)
        );
        assert_eq!(handle.slot(), None);

        let handles: [SoftwareTimer; MAX_SOFTWARE_TIMERS] =
            core::array::from_fn(|_| SoftwareTimer::new());
        for (index, timer) in handles.iter().enumerate() {
            assert_eq!(
                scheduler
                    .start_timer(timer, TimerMode::OneShot, 1, callback, 0)
                    .unwrap()
                    .index(),
                index
            );
        }
        let extra = SoftwareTimer::new();
        assert_eq!(
            scheduler.start_timer(&extra, TimerMode::OneShot, 1, callback, 0),
            Err(TimerError::Full)
        );
        assert_eq!(extra.slot(), None);
        assert_eq!(
            scheduler.stop_timer_in(&handles[0], ExecutionContext::Interrupt),
            Err(TimerError::InterruptContext)
        );
        assert_eq!(
            scheduler.stop_timer_in(&handles[0], ExecutionContext::Urgent),
            Err(TimerError::UrgentContext)
        );
        assert!(scheduler.timer_info(&handles[0]).unwrap().active);

        scheduler.stop_timer(&handles[0]).unwrap();
        assert!(!scheduler.timer_info(&handles[0]).unwrap().active);
        assert_eq!(
            scheduler
                .start_timer(&handles[0], TimerMode::Periodic, 5, callback, 10)
                .unwrap()
                .index(),
            0
        );
        let info = scheduler.timer_info(&handles[0]).unwrap();
        assert!(info.active);
        assert_eq!(info.mode, TimerMode::Periodic);
        assert_eq!(info.period, 5);
        assert_eq!(info.deadline, 15);
        assert_eq!(FIRED.load(Ordering::SeqCst), 0);

        // A stopped handle still owns its slot, so capacity stays full.
        assert_eq!(
            scheduler.start_timer(&extra, TimerMode::OneShot, 1, callback, 0),
            Err(TimerError::Full)
        );
    }

    #[test]
    fn task_exit_releases_slot_and_reuse_resets_all_state() {
        let mut scheduler = PreemptScheduler::<3>::new();
        let low = scheduler
            .register(0x1000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let high = scheduler.register(0x2000, bounds(0), 2).unwrap();
        let mid = scheduler.register(0x3000, bounds(0), 1).unwrap();
        let mutex = MutexState::new();

        assert_eq!(scheduler.start().unwrap().0, high);
        scheduler.account_cpu(high, 7);
        assert_eq!(scheduler.can_exit_current(), Ok(()));

        // A task that still owns a mutex cannot exit.
        assert_eq!(scheduler.lock_mutex(&mutex), Ok(LockOutcome::Acquired));
        assert_eq!(scheduler.can_exit_current(), Err(TaskExitError::HoldsMutex));
        // A forced exit request while owning the mutex falls back to a yield
        // instead of freeing the slot.
        let (id, _) = scheduler.switch_exit(0x2F00, 1).unwrap();
        assert_eq!(id, high);
        assert_eq!(scheduler.state(high), Some(TaskState::Running));
        assert_eq!(scheduler.task_count(), 3);
        assert_eq!(mutex.owner(), Some(high));
        assert_eq!(scheduler.unlock_mutex(&mutex), Ok(UnlockOutcome::Unlocked));
        assert_eq!(scheduler.can_exit_current(), Ok(()));

        let (id, _) = scheduler.switch_exit(0x2E00, 2).unwrap();
        assert_eq!(id, mid);
        assert_eq!(scheduler.task_count(), 2);
        assert_eq!(scheduler.task_info(high), None);
        assert_eq!(scheduler.state(high), None);
        assert_eq!(scheduler.saved_sp(high), None);
        assert_eq!(scheduler.bounds(high), None);
        assert_eq!(scheduler.priority(high), None);
        assert_eq!(scheduler.effective_priority(high), None);
        assert_eq!(scheduler.holds_mutex(high), None);

        // The freed slot is reused with fresh priority, CPU ticks, and mutex
        // ownership state.
        let replacement = scheduler.register(0x4000, bounds(0), 3).unwrap();
        assert_eq!(replacement, high);
        assert_eq!(scheduler.task_count(), 3);
        let info = scheduler.task_info(replacement).unwrap();
        assert_eq!(info.state, TaskState::Ready);
        assert_eq!(info.priority, 3);
        assert_eq!(info.effective_priority, 3);
        assert_eq!(info.cpu_ticks, 0);
        assert_eq!(info.stack_used_words, 0);
        assert_eq!(scheduler.holds_mutex(replacement), Some(false));

        // The higher-priority replacement runs ahead of the older ready task.
        let (id, _) = scheduler.switch(0x3F00, TaskAction::Yield, 3).unwrap();
        assert_eq!(id, replacement);

        // Exiting every remaining task empties the scheduler and frees all
        // slots for reuse.
        let (id, _) = scheduler.switch_exit(0x4E00, 4).unwrap();
        assert_eq!(id, mid);
        let (id, _) = scheduler.switch_exit(0x3E00, 5).unwrap();
        assert_eq!(id, low);
        assert_eq!(scheduler.switch_exit(0x0E00, 6), None);
        assert_eq!(scheduler.current(), None);
        assert_eq!(scheduler.task_count(), 0);
        let first = scheduler
            .register(0x5000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let second = scheduler
            .register(0x6000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        let third = scheduler
            .register(0x7000, bounds(0), LOWEST_PRIORITY)
            .unwrap();
        assert_eq!(first.index(), 0);
        assert_eq!(second.index(), 1);
        assert_eq!(third.index(), 2);
    }
}
