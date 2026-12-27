#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
//! NANO-RX kernel.
//!
//! The kernel is hardware-independent. Its main scheduling API is the
//! preemptive scheduler ([`PreemptScheduler`] plus the architecture
//! `preempt` runtime): static tasks with fixed priorities, `PendSV` context
//! switching, tick-based sleep, a blocking mutex with priority inheritance,
//! and a fixed-size message queue with an interrupt-safe send. The
//! cooperative [`Executor`] remains available as a compatibility path with
//! round-robin polling, notifications, and deadline-based sleep. The kernel
//! also provides a monotonic clock interface, structured diagnostics, and a
//! self-test framework. It contains no `unsafe` code and no MCU/PAC or
//! Cortex-M dependencies. Architecture and platform support live in separate
//! crates (`cortex-m-arch` and `platforms/mps2-an386`); host tests exercise
//! these modules directly.

pub mod async_exec;
pub mod context;
pub mod diag;
pub mod event;
pub mod executor;
pub mod mutex;
pub mod notification;
pub mod platform;
pub mod preempt;
pub mod queue;
pub mod scheduler;
pub mod selftest;
pub mod shell;
pub mod stack;
pub mod task;
pub mod time;
pub mod timer;

pub use async_exec::{AsyncExecutor, AsyncTaskId, PollOutcome, WakeSet, MAX_WAKE_TASKS};
pub use diag::{
    BootIdentity, Diagnostics, DiagnosticsSnapshot, ErrorCode, FaultCode, KernelError,
    RuntimeDiagnostics, SelfTestSummary, Severity, DIAGNOSTICS,
};
pub use event::{EventError, EventState, EventWaitMode, EventWaitOutcome, MAX_EVENT_WAITERS};
pub use executor::{Executor, RegisterError, StepOutcome};
pub use mutex::{
    ExecutionContext, LockOutcome, MutexError, MutexState, MutexWaitOutcome, UnlockOutcome,
    MAX_MUTEX_WAITERS,
};
pub use notification::IrqSignal;
pub use platform::Platform;
pub use preempt::{PreemptScheduler, TaskExitError, TaskInfo};
pub use queue::{MessageQueue, QueueError, ReceiveOutcome, SendOutcome, MAX_QUEUE_WAITERS};
pub use scheduler::Schedule;
pub use stack::{
    stack_peak_words, StackBounds, StackCheckError, IDLE_TASK_ID, STACK_CANARY, STACK_FILL_PATTERN,
};
pub use task::{Task, TaskAction, TaskContext, TaskId, TaskState};
pub use time::{Clock, Tick};
pub use timer::{
    SoftwareTimer, TimerCallback, TimerError, TimerId, TimerInfo, TimerMode, MAX_SOFTWARE_TIMERS,
    NO_TIMER_SLOT,
};
