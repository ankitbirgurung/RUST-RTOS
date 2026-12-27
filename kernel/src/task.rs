//! Hardware-independent task representation.
//!
//! Tasks are cooperative state machines. Each call to [`Task::poll`] runs one
//! bounded step and returns a [`TaskAction`] describing what the executor
//! should do next. Tasks have no private stacks and never preempt each other.

use crate::time::{ms_to_ticks, Tick};

/// Maximum sleep duration in ticks (`2^31 - 1`, about 24.85 days at 1 ms/tick).
///
/// Sleep requests longer than this are clamped. The kernel's wraparound-safe
/// deadline comparison is only valid for intervals shorter than `2^31` ticks,
/// so no task is ever given a deadline outside that window.
pub const MAX_SLEEP_TICKS: u32 = i32::MAX as u32;

/// Unique task identifier assigned by the executor at registration.
///
/// The identifier is the task's slot index. It is stable for the lifetime of
/// the executor and is never reused because tasks cannot be unregistered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TaskId(usize);

impl TaskId {
    /// Constructs an identifier for a known registration index.
    ///
    /// This is primarily useful for interrupt handlers that must signal a task
    /// whose ID was fixed by registration order. The executor ignores IDs that
    /// do not refer to a registered task.
    pub const fn from_index(index: usize) -> Self {
        Self(index)
    }

    /// Returns the registration index.
    pub const fn index(self) -> usize {
        self.0
    }
}

/// Lifecycle state of a registered task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    /// Runnable and waiting for its next round-robin turn.
    Ready,
    /// Currently being polled by the executor.
    Running,
    /// Waiting for a deadline to expire.
    Sleeping,
    /// Blocked until a notification arrives.
    Waiting,
    /// Returned [`TaskAction::Complete`]; it will not run again.
    Completed,
}

impl TaskState {
    /// Encodes the state as a stable small integer for diagnostics.
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Ready => 0,
            Self::Running => 1,
            Self::Sleeping => 2,
            Self::Waiting => 3,
            Self::Completed => 4,
        }
    }

    /// Decodes a state previously produced by [`Self::as_u8`].
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Ready),
            1 => Some(Self::Running),
            2 => Some(Self::Sleeping),
            3 => Some(Self::Waiting),
            4 => Some(Self::Completed),
            _ => None,
        }
    }
}

/// Instruction returned by a task after one cooperative poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskAction {
    /// Remain ready and return control to the executor.
    Yield,
    /// Sleep for `ticks` kernel ticks.
    ///
    /// The deadline is `now + ticks`, where `now` is the kernel time when the
    /// action is applied (after [`Task::poll`] returns), not the poll start
    /// time reported by [`TaskContext::now`]. `ticks` is clamped to
    /// [`MAX_SLEEP_TICKS`]. `Sleep { ticks: 0 }` is treated as [`Yield`].
    ///
    /// A pending notification does **not** prevent sleeping. It remains
    /// pending while the task sleeps and can wake the task early if it arrives
    /// after the deadline was armed.
    ///
    /// [`Yield`]: TaskAction::Yield
    Sleep { ticks: u32 },
    /// Block until notified. If a notification is already pending, it is
    /// consumed and the task remains ready.
    WaitNotification,
    /// Finish the task. Completed tasks are never polled or notified again.
    Complete,
}

impl TaskAction {
    /// Sleep for `ms` milliseconds, converted using the kernel tick unit.
    ///
    /// The conversion saturates at [`MAX_SLEEP_TICKS`].
    pub const fn sleep_ms(ms: u32) -> Self {
        Self::Sleep {
            ticks: ms_to_ticks(ms),
        }
    }
}

/// Per-poll context passed to a task.
///
/// The context is only valid for the duration of one [`Task::poll`] call.
pub struct TaskContext<'a> {
    now: Tick,
    notified: &'a mut bool,
}

impl<'a> TaskContext<'a> {
    pub(crate) fn new(now: Tick, notified: &'a mut bool) -> Self {
        Self { now, notified }
    }

    /// Kernel time at the start of this poll.
    pub fn now(&self) -> Tick {
        self.now
    }

    /// Returns whether a notification is pending without consuming it.
    pub fn has_notification(&self) -> bool {
        *self.notified
    }

    /// Consumes and returns a pending notification.
    ///
    /// Notifications are binary and coalesce: multiple notifications before
    /// consumption leave a single pending flag set.
    pub fn take_notification(&mut self) -> bool {
        core::mem::replace(self.notified, false)
    }
}

/// A cooperatively scheduled task.
///
/// Implementations must return promptly from [`Task::poll`]. Blocking
/// operations are expressed by returning [`TaskAction::Sleep`] or
/// [`TaskAction::WaitNotification`] instead of spinning inside `poll`.
pub trait Task {
    /// Runs one bounded step of the task.
    fn poll(&mut self, ctx: &mut TaskContext<'_>) -> TaskAction;
}
