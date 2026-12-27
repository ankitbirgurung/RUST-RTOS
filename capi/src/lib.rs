#![no_std]
#![cfg(all(target_arch = "arm", target_os = "none"))]
#![deny(unsafe_op_in_unsafe_fn)]
// The exported C ABI functions accept raw pointers and validate them before
// dereferencing; they are intentionally safe to call from C. The lint's
// `unsafe fn` convention cannot be used because C has no `unsafe` marker.
#![allow(clippy::not_unsafe_ptr_arg_deref)]
//! C ABI for the NANO-RX Cortex-M preemptive runtime.
//!
//! Every exported function has C linkage, returns a status code instead of
//! panicking, and validates NULL and misaligned pointer arguments before
//! touching caller memory. The public contract and lifetime rules are in
//! `include/nano_rx.h`.
//!
//! The C header stores mutexes and queues in caller-owned opaque storage.
//! Compile-time assertions below check that those C objects have exactly the
//! size and alignment of the Rust [`Mutex`] and [`Queue`] types that this
//! module casts them to; `build.rs` separately compiles a C probe that checks
//! the header constants and layouts with `_Static_assert`.

pub mod layout;

pub use layout::*;

use core::ffi::c_void;
use core::mem::{align_of, size_of};

use cortex_m_arch::preempt::{
    self, Mutex, MutexError, Priority, Queue, QueueError, SpawnError, StartError, TaskContextError,
};

/// Opaque C mutex storage; layout matches [`Mutex`] (checked below).
#[repr(C)]
pub struct NanoRxMutex {
    _storage: [u32; MUTEX_STORAGE_WORDS],
}

/// Opaque C queue storage; layout matches [`Queue<QUEUE_CAPACITY>`] (checked
/// below).
#[repr(C)]
pub struct NanoRxQueue {
    _storage: [u32; QUEUE_STORAGE_WORDS],
}

/// C status type (`int32_t`).
pub type NanoRxStatus = i32;
/// C task ID type (`uint32_t`).
pub type NanoRxTaskId = u32;
/// C priority type (`uint8_t`).
pub type NanoRxPriority = u8;
/// C task entry function type. The task must never return.
pub type NanoRxTaskEntry = extern "C" fn(u32);

const _: () = assert!(size_of::<NanoRxMutex>() == size_of::<Mutex>());
const _: () = assert!(align_of::<NanoRxMutex>() == align_of::<Mutex>());
const _: () = assert!(size_of::<NanoRxQueue>() == size_of::<Queue<QUEUE_CAPACITY>>());
const _: () = assert!(align_of::<NanoRxQueue>() == align_of::<Queue<QUEUE_CAPACITY>>());
const _: () = assert!(align_of::<Mutex>() == OBJECT_ALIGNMENT);
const _: () = assert!(align_of::<Queue<QUEUE_CAPACITY>>() == OBJECT_ALIGNMENT);
const _: () = assert!(size_of::<NanoRxStatus>() == STATUS_BYTES);
const _: () = assert!(align_of::<NanoRxStatus>() == STATUS_ALIGN);
const _: () = assert!(size_of::<NanoRxTaskId>() == TASK_ID_BYTES);
const _: () = assert!(align_of::<NanoRxTaskId>() == TASK_ID_ALIGN);
const _: () = assert!(size_of::<NanoRxPriority>() == PRIORITY_BYTES);
const _: () = assert!(align_of::<NanoRxPriority>() == PRIORITY_ALIGN);
const _: () = assert!(size_of::<Option<NanoRxTaskEntry>>() == ENTRY_POINTER_BYTES);
const _: () = assert!(align_of::<Option<NanoRxTaskEntry>>() == ENTRY_POINTER_ALIGN);
const _: () = assert!(preempt::MAX_TASKS == MAX_TASKS);
const _: () = assert!(kernel::stack::MIN_STACK_WORDS as u32 == MIN_STACK_WORDS);
const _: () = assert!(kernel::stack::MPU_GUARD_ALIGNMENT as usize == STACK_ALIGNMENT);

/// Checks that `ptr` is non-NULL and aligned for `T`.
fn check_aligned<T>(ptr: *const T) -> Result<(), NanoRxStatus> {
    if ptr.is_null() {
        return Err(ERR_NULL);
    }
    if !(ptr as usize).is_multiple_of(align_of::<T>()) {
        return Err(ERR_MISALIGNED);
    }
    Ok(())
}

/// Returns a borrowed reference to the Rust mutex stored in C storage.
///
/// The C contract requires the object to have been initialized with
/// `nano_rx_mutex_init` and to remain valid for the program lifetime.
fn mutex_from_ptr<'a>(ptr: *mut NanoRxMutex) -> Result<&'a Mutex, NanoRxStatus> {
    check_aligned(ptr)?;
    // SAFETY: `ptr` is non-NULL and aligned, the C object size/alignment are
    // asserted equal to `Mutex` above, and `include/nano_rx.h` requires the
    // caller to initialize the storage and keep it valid for the program
    // lifetime. The returned reference is used only for the duration of one
    // ABI call; no mutable reference to the object is created.
    Ok(unsafe { &*(ptr as *const Mutex) })
}

/// Returns a borrowed reference to the Rust queue stored in C storage.
fn queue_from_ptr<'a>(ptr: *mut NanoRxQueue) -> Result<&'a Queue<QUEUE_CAPACITY>, NanoRxStatus> {
    check_aligned(ptr)?;
    // SAFETY: `ptr` is non-NULL and aligned, the C object size/alignment are
    // asserted equal to `Queue<QUEUE_CAPACITY>` above, and `include/nano_rx.h`
    // requires the caller to initialize the storage and keep it valid for the
    // program lifetime. The returned reference is used only for the duration
    // of one ABI call; no mutable reference to the object is created.
    Ok(unsafe { &*(ptr as *const Queue<QUEUE_CAPACITY>) })
}

/// Returns the rejection status for the current interrupt context, if any.
///
/// Urgent interrupts are never masked by the kernel and must not call kernel
/// functions, so they take precedence over the kernel-aware interrupt check.
fn interrupt_context_status() -> Option<NanoRxStatus> {
    if preempt::in_urgent_interrupt() {
        Some(ERR_URGENT_CONTEXT)
    } else if preempt::in_interrupt() {
        Some(ERR_INTERRUPT_CONTEXT)
    } else {
        None
    }
}

fn mutex_error_status(error: MutexError) -> NanoRxStatus {
    match error {
        MutexError::NotOwner => ERR_NOT_OWNER,
        MutexError::RecursiveLock => ERR_RECURSIVE_LOCK,
        MutexError::NestedLock => ERR_NESTED_LOCK,
        MutexError::InterruptContext => ERR_INTERRUPT_CONTEXT,
        MutexError::UrgentContext => ERR_URGENT_CONTEXT,
        MutexError::InvalidTask => ERR_INVALID_TASK,
        MutexError::Timeout => ERR_TIMEOUT,
    }
}

fn queue_error_status(error: QueueError) -> NanoRxStatus {
    match error {
        QueueError::Full => ERR_FULL,
        QueueError::Empty => ERR_EMPTY,
        QueueError::InterruptContext => ERR_INTERRUPT_CONTEXT,
        QueueError::UrgentContext => ERR_URGENT_CONTEXT,
        QueueError::InvalidTask => ERR_INVALID_TASK,
        QueueError::Timeout => ERR_TIMEOUT,
    }
}

/// Returns the C ABI version (`NANO_RX_ABI_VERSION`).
#[no_mangle]
pub extern "C" fn nano_rx_abi_version() -> u32 {
    ABI_VERSION
}

/// Creates a preemptive task from a caller-owned static stack.
#[no_mangle]
pub extern "C" fn nano_rx_task_create(
    entry: Option<NanoRxTaskEntry>,
    stack: *mut c_void,
    stack_words: u32,
    arg: u32,
    priority: NanoRxPriority,
    out_id: *mut NanoRxTaskId,
) -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    let Some(entry) = entry else {
        return ERR_NULL;
    };
    if stack.is_null() || out_id.is_null() {
        return ERR_NULL;
    }
    let stack_addr = stack as usize;
    if !stack_addr.is_multiple_of(STACK_ALIGNMENT) {
        return ERR_MISALIGNED;
    }
    if !(out_id as usize).is_multiple_of(align_of::<NanoRxTaskId>()) {
        return ERR_MISALIGNED;
    }
    let Some(bytes) = (stack_words as usize).checked_mul(size_of::<u32>()) else {
        return ERR_INVALID_STACK;
    };
    if stack_words < MIN_STACK_WORDS
        || bytes > isize::MAX as usize
        || stack_addr.checked_add(bytes).is_none()
    {
        return ERR_INVALID_STACK;
    }
    let entry_addr = entry as usize;
    if entry_addr & 1 == 0 {
        return ERR_INVALID_ARGUMENT;
    }

    // SAFETY: `stack` is non-NULL, 32-byte aligned, points to at least
    // `MIN_STACK_WORDS` words, and its address range was checked not to wrap.
    // The header requires the caller to keep the stack valid and exclusively
    // owned by the scheduler for the program lifetime, so creating one
    // `'static` mutable slice here does not alias any other live reference.
    let stack_slice =
        unsafe { core::slice::from_raw_parts_mut(stack as *mut u32, stack_words as usize) };
    // SAFETY: `entry_addr` is non-NULL with the Thumb bit set, comes from a C
    // function pointer whose ABI is `extern "C" fn(u32)`, and the header
    // requires the task function to never return. Transmuting the address to
    // the `-> !` entry type keeps the same machine-level calling convention.
    let entry_fn: extern "C" fn(u32) -> ! =
        unsafe { core::mem::transmute::<usize, extern "C" fn(u32) -> !>(entry_addr) };

    match preempt::spawn(stack_slice, entry_fn, arg, priority as Priority) {
        Ok(id) => {
            // SAFETY: `out_id` is non-NULL, 4-byte aligned, and points to a
            // writable `nano_rx_task_id_t` supplied by the caller for this call.
            unsafe { out_id.write(id.index() as NanoRxTaskId) };
            OK
        }
        Err(SpawnError::Full) => ERR_FULL,
        Err(SpawnError::InvalidStack) => ERR_INVALID_STACK,
        Err(SpawnError::UrgentContext) => ERR_URGENT_CONTEXT,
    }
}

/// Starts the first ready task; on success this never returns.
#[no_mangle]
pub extern "C" fn nano_rx_start() -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    match preempt::try_start() {
        // `try_start` only returns on failure; this arm keeps the function
        // total without panicking if the architecture ever changes.
        Ok(()) => ERR_INTERNAL,
        Err(StartError::NoReadyTask) => ERR_NO_READY_TASK,
        Err(StartError::InvalidIdleStack) => ERR_INTERNAL,
        Err(StartError::UrgentContext) => ERR_URGENT_CONTEXT,
    }
}

/// Puts the calling task to sleep for `ticks` kernel ticks.
#[no_mangle]
pub extern "C" fn nano_rx_sleep(ticks: u32) -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    match preempt::sleep(ticks) {
        Ok(()) => OK,
        Err(TaskContextError::NoRunningTask) => ERR_INVALID_TASK,
        Err(TaskContextError::UrgentContext) => ERR_URGENT_CONTEXT,
    }
}

/// Requests a reschedule from the calling task.
#[no_mangle]
pub extern "C" fn nano_rx_yield() -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    match preempt::yield_now() {
        Ok(()) => OK,
        Err(TaskContextError::NoRunningTask) => ERR_INVALID_TASK,
        Err(TaskContextError::UrgentContext) => ERR_URGENT_CONTEXT,
    }
}

/// Initializes a C mutex object to the unlocked state.
#[no_mangle]
pub extern "C" fn nano_rx_mutex_init(mutex: *mut NanoRxMutex) -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    if let Err(error) = check_aligned(mutex) {
        return error;
    }
    // SAFETY: `mutex` is non-NULL and aligned, and the header requires it to
    // point to writable storage matching `Mutex` in size and alignment that
    // remains valid for the program lifetime. `write` initializes the object
    // without dropping or reading any previous contents; the caller must not
    // reinitialize a mutex that is in use.
    unsafe { (mutex as *mut Mutex).write(Mutex::new()) };
    OK
}

/// Locks a mutex, blocking the calling task until it owns the mutex.
#[no_mangle]
pub extern "C" fn nano_rx_mutex_lock(mutex: *mut NanoRxMutex) -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    let mutex = match mutex_from_ptr(mutex) {
        Ok(mutex) => mutex,
        Err(error) => return error,
    };
    match mutex.lock() {
        Ok(()) => OK,
        Err(error) => mutex_error_status(error),
    }
}

/// Unlocks a mutex and hands ownership to the highest-priority waiter.
#[no_mangle]
pub extern "C" fn nano_rx_mutex_unlock(mutex: *mut NanoRxMutex) -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    let mutex = match mutex_from_ptr(mutex) {
        Ok(mutex) => mutex,
        Err(error) => return error,
    };
    match mutex.unlock() {
        Ok(()) => OK,
        Err(error) => mutex_error_status(error),
    }
}

/// Initializes a C queue object to the empty state.
#[no_mangle]
pub extern "C" fn nano_rx_queue_init(queue: *mut NanoRxQueue) -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    if let Err(error) = check_aligned(queue) {
        return error;
    }
    // SAFETY: `queue` is non-NULL and aligned, and the header requires it to
    // point to writable storage matching `Queue<QUEUE_CAPACITY>` in size and
    // alignment that remains valid for the program lifetime. `write`
    // initializes the object without dropping or reading any previous
    // contents; the caller must not reinitialize a queue that is in use.
    unsafe { (queue as *mut Queue<QUEUE_CAPACITY>).write(Queue::new()) };
    OK
}

/// Sends a message, blocking while the queue is full.
#[no_mangle]
pub extern "C" fn nano_rx_queue_send(queue: *mut NanoRxQueue, value: u32) -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    let queue = match queue_from_ptr(queue) {
        Ok(queue) => queue,
        Err(error) => return error,
    };
    match queue.send(value) {
        Ok(()) => OK,
        Err(error) => queue_error_status(error),
    }
}

/// Receives a message, blocking while the queue is empty.
#[no_mangle]
pub extern "C" fn nano_rx_queue_receive(
    queue: *mut NanoRxQueue,
    out_value: *mut u32,
) -> NanoRxStatus {
    if let Some(status) = interrupt_context_status() {
        return status;
    }
    let queue = match queue_from_ptr(queue) {
        Ok(queue) => queue,
        Err(error) => return error,
    };
    if let Err(error) = check_aligned(out_value) {
        return error;
    }
    match queue.receive() {
        Ok(value) => {
            // SAFETY: `out_value` is non-NULL, 4-byte aligned, and points to a
            // writable `uint32_t` supplied by the caller for this call.
            unsafe { out_value.write(value) };
            OK
        }
        Err(error) => queue_error_status(error),
    }
}

/// Non-blocking queue send that is safe from interrupt context.
#[no_mangle]
pub extern "C" fn nano_rx_queue_send_from_isr(queue: *mut NanoRxQueue, value: u32) -> NanoRxStatus {
    if preempt::in_urgent_interrupt() {
        return ERR_URGENT_CONTEXT;
    }
    let queue = match queue_from_ptr(queue) {
        Ok(queue) => queue,
        Err(error) => return error,
    };
    match queue.send_from_isr(value) {
        Ok(()) => OK,
        Err(error) => queue_error_status(error),
    }
}
