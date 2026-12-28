//! Shared C ABI layout and status constants.
//!
//! This module is included by `capi/build.rs` on the host (to generate the C
//! layout probe) and by `capi/src/lib.rs` on the target. Keeping the expected
//! sizes, alignments, and status values here lets the build script compare
//! `include/nano_rx.h` against the same numbers Rust asserts at compile time.

/// Version of the C ABI described by `include/nano_rx.h`.
pub const ABI_VERSION: u32 = 5;

/// Maximum number of preemptive tasks; matches `cortex_m_arch::preempt::MAX_TASKS`.
pub const MAX_TASKS: usize = 8;

/// Minimum task stack size in 32-bit words including the 128-word MPU guard;
/// matches `kernel::stack::MIN_STACK_WORDS`.
pub const MIN_STACK_WORDS: u32 = 208;

/// Required alignment of a task stack, in bytes; matches
/// `kernel::stack::MPU_GUARD_ALIGNMENT`.
pub const STACK_ALIGNMENT: usize = 512;

/// Capacity of the C ABI queue.
pub const QUEUE_CAPACITY: usize = 8;

/// Storage size of `nano_rx_queue_t`, in 32-bit words.
///
/// A `Queue<QUEUE_CAPACITY>` holds `QUEUE_CAPACITY` message words plus five
/// bookkeeping atomics (head, tail, length, send waiters, receive waiters).
pub const QUEUE_STORAGE_WORDS: usize = QUEUE_CAPACITY + 5;

/// Storage size of `nano_rx_mutex_t`, in 32-bit words.
///
/// A `Mutex` holds two atomics (owner and waiter mask).
pub const MUTEX_STORAGE_WORDS: usize = 2;

/// Storage size of `nano_rx_event_t`, in 32-bit words.
///
/// An `Event` holds the 32-bit latched bits and 32-bit waiter mask.
pub const EVENT_STORAGE_WORDS: usize = 2;

/// Storage size of `nano_rx_timer_t`, in 32-bit words.
///
/// A `Timer` holds one atomic software-timer slot handle.
pub const TIMER_STORAGE_WORDS: usize = 1;

/// Required alignment of all C ABI object types, in bytes.
pub const OBJECT_ALIGNMENT: usize = 4;

/// Size and alignment of the C `nano_rx_watchdog_info_t` snapshot.
pub const WATCHDOG_INFO_BYTES: usize = 16;
/// Alignment of `nano_rx_watchdog_info_t`.
pub const WATCHDOG_INFO_ALIGN: usize = 4;

/// Event wait mode: any requested bit satisfies the wait.
pub const EVENT_ANY: u32 = 0;
/// Event wait mode: all requested bits satisfy the wait.
pub const EVENT_ALL: u32 = 1;

/// Maximum number of critical-task watchdog entries.
pub const MAX_WATCHDOG_TASKS: usize = 8;

/// Size and alignment of the C `nano_rx_status_t` return type.
pub const STATUS_BYTES: usize = 4;
/// Alignment of `nano_rx_status_t`.
pub const STATUS_ALIGN: usize = 4;

/// Size and alignment of `nano_rx_task_id_t`.
pub const TASK_ID_BYTES: usize = 4;
/// Alignment of `nano_rx_task_id_t`.
pub const TASK_ID_ALIGN: usize = 4;

/// Size and alignment of `nano_rx_priority_t`.
pub const PRIORITY_BYTES: usize = 1;
/// Alignment of `nano_rx_priority_t`.
pub const PRIORITY_ALIGN: usize = 1;

/// Size and alignment of the nullable C task entry function pointer.
pub const ENTRY_POINTER_BYTES: usize = 4;
/// Alignment of the task entry function pointer.
pub const ENTRY_POINTER_ALIGN: usize = 4;

/// Success status.
pub const OK: i32 = 0;
/// A required pointer argument was null.
pub const ERR_NULL: i32 = -1;
/// A pointer argument did not meet its required alignment.
pub const ERR_MISALIGNED: i32 = -2;
/// An argument value was out of range or not representable.
pub const ERR_INVALID_ARGUMENT: i32 = -3;
/// The scheduler task table or a non-blocking queue send was full.
pub const ERR_FULL: i32 = -4;
/// A queue receive found no message (reserved for non-blocking operations).
pub const ERR_EMPTY: i32 = -5;
/// The calling task does not own the mutex.
pub const ERR_NOT_OWNER: i32 = -6;
/// The calling task already owns this mutex.
pub const ERR_RECURSIVE_LOCK: i32 = -7;
/// The calling task already holds a different mutex.
pub const ERR_NESTED_LOCK: i32 = -8;
/// The operation is not allowed from kernel-aware interrupt context.
pub const ERR_INTERRUPT_CONTEXT: i32 = -9;
/// There is no valid running task for the operation.
pub const ERR_INVALID_TASK: i32 = -10;
/// `nano_rx_start` found no ready task to run.
pub const ERR_NO_READY_TASK: i32 = -11;
/// The task stack is too small or not correctly aligned.
pub const ERR_INVALID_STACK: i32 = -12;
/// An internal invariant failed; this should not occur for valid usage.
pub const ERR_INTERNAL: i32 = -13;
/// The operation is not allowed from urgent interrupt context.
pub const ERR_URGENT_CONTEXT: i32 = -14;
pub const ERR_TIMEOUT: i32 = -15;
/// A critical task already has a registered watchdog entry.
pub const ERR_ALREADY_REGISTERED: i32 = -16;
/// No watchdog entry is registered for the task.
pub const ERR_NOT_FOUND: i32 = -17;
/// A software timer handle has not been started or is invalid.
pub const ERR_INVALID_TIMER: i32 = -18;
/// A task cannot exit while it still owns a mutex.
pub const ERR_HOLDS_MUTEX: i32 = -19;
