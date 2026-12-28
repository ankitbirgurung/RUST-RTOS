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
//!
//! Optional Cargo features keep the product small: `shell` adds the shell line
//! editor and parser, `robot` adds the simulated robot/controller/motor code,
//! `blackbox` adds the persistent black-box recorder and replay (and implies
//! `robot`), `selftests` adds the boot self-test framework, and `usb-storage`
//! adds the block-device/FAT file layer. Core scheduling, synchronization,
//! diagnostics, and safety are always present.

pub mod async_exec;
#[cfg(feature = "blackbox")]
pub mod blackbox;
pub mod context;
pub mod diag;
pub mod event;
pub mod executor;
#[cfg(feature = "robot")]
pub mod motor;
pub mod mutex;
pub mod notification;
pub mod platform;
pub mod preempt;
pub mod queue;
#[cfg(feature = "blackbox")]
pub mod replay;
#[cfg(feature = "robot")]
pub mod robot;
pub mod safety;
pub mod scheduler;
#[cfg(feature = "selftests")]
pub mod selftest;
#[cfg(feature = "shell")]
pub mod shell;
pub mod stack;
#[cfg(feature = "usb-storage")]
pub mod storage;
pub mod task;
pub mod time;
pub mod timer;
pub mod watchdog;

pub use async_exec::{AsyncExecutor, AsyncTaskId, PollOutcome, WakeSet, MAX_WAKE_TASKS};
#[cfg(feature = "blackbox")]
pub use blackbox::{
    BlackBox, BlackBoxError, BlackBoxFreezeReason, BlackBoxRecord, BLACKBOX_MAGIC,
    BLACKBOX_VERSION, HEADER_CRC_BYTES, HEADER_RAM_BYTES, NO_SAFE_STATE, RECORD_CRC_BYTES,
    RECORD_RAM_BYTES,
};
pub use diag::{
    BootIdentity, Diagnostics, DiagnosticsSnapshot, ErrorCode, FaultCode, KernelError,
    RuntimeDiagnostics, SelfTestSummary, Severity, DIAGNOSTICS,
};
pub use event::{EventError, EventState, EventWaitMode, EventWaitOutcome, MAX_EVENT_WAITERS};
pub use executor::{Executor, RegisterError, StepOutcome};
#[cfg(feature = "robot")]
pub use motor::{
    EncoderSample, FixedRateLoop, MotorController, MotorError, SimulatedEncoder,
    MOTOR_DEFAULT_GAIN, MOTOR_DEFAULT_PERIOD_TICKS, MOTOR_MAX_COMMAND,
};
pub use mutex::{
    ExecutionContext, LockOutcome, MutexError, MutexState, MutexWaitOutcome, UnlockOutcome,
    MAX_MUTEX_WAITERS,
};
pub use notification::IrqSignal;
pub use platform::Platform;
pub use preempt::{PreemptScheduler, TaskExitError, TaskInfo};
pub use queue::{MessageQueue, QueueError, ReceiveOutcome, SendOutcome, MAX_QUEUE_WAITERS};
#[cfg(feature = "blackbox")]
pub use replay::{replay_records, DecisionSnapshot, ReplayDifference, ReplayReport};
#[cfg(feature = "robot")]
pub use robot::{
    ControlDecision, ControlSettings, DistanceReading, DistanceSensorDriver, EncoderDriver,
    MotorDriver, MotorOutput, RobotController, RobotInputs, RobotSensors, SimulatedDistanceSensor,
    SimulatedMotorDriver, SimulatedTwoWheelRobot, ROBOT_DEFAULT_BALANCE_GAIN,
    ROBOT_DEFAULT_COMMAND_TIMEOUT_TICKS, ROBOT_DEFAULT_DAMPING_GAIN, ROBOT_DEFAULT_GAIN,
    ROBOT_DEFAULT_TARGET_DISTANCE_MM, ROBOT_MAX_COMMAND,
};
pub use safety::{SafeState, SafeStateReason, SafeStateSnapshot};
pub use scheduler::Schedule;
pub use stack::{
    stack_peak_words, StackBounds, StackCheckError, StackGuard, IDLE_TASK_ID, MIN_STACK_WORDS,
    MIN_USABLE_STACK_WORDS, MPU_GUARD_ALIGNMENT, MPU_GUARD_BYTES, MPU_GUARD_WORDS, STACK_CANARY,
    STACK_FILL_PATTERN,
};
#[cfg(feature = "usb-storage")]
pub use storage::{
    BlockDevice, BlockError, MediaState, Storage, StorageError, StorageStats, BLOCK_SIZE,
};
pub use task::{Task, TaskAction, TaskContext, TaskId, TaskState};
pub use time::{Clock, Tick};
pub use timer::{
    SoftwareTimer, TimerCallback, TimerError, TimerId, TimerInfo, TimerMode, MAX_SOFTWARE_TIMERS,
    NO_TIMER_SLOT,
};
pub use watchdog::{Watchdog, WatchdogError, WatchdogInfo, WatchdogTimeout, MAX_WATCHDOG_TASKS};
