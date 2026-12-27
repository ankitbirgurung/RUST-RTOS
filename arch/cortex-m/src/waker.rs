//! Heap-free `core::task::Waker` construction for async executor tasks.
//!
//! The kernel's async executor never constructs a `Waker` itself because
//! creating one from a raw vtable requires `unsafe`. This module owns that
//! small unsafe boundary for Cortex-M firmware: an [`AsyncWakerData`] is a
//! static descriptor that identifies a task's bit in a
//! [`WakeSet`](kernel::async_exec::WakeSet), and its `Waker` vtable marks that
//! bit and signals the preemptive task running the executor. Clone and drop
//! do not allocate: the data pointer always refers to the static descriptor.

use core::task::{RawWaker, RawWakerVTable, Waker};

use kernel::async_exec::WakeSet;

use crate::preempt;

/// Static wake descriptor for one async task.
///
/// Place this in a `static` so its address stays valid for the entire program;
/// [`Self::waker`] returns a `Waker` that refers to it without allocating.
pub struct AsyncWakerData {
    wake_set: &'static WakeSet,
    task_index: usize,
}

impl AsyncWakerData {
    /// Creates a descriptor for `task_index` in `wake_set`.
    ///
    /// The index must match the task's registration slot in the executor and
    /// be below [`kernel::async_exec::MAX_WAKE_TASKS`].
    pub const fn new(wake_set: &'static WakeSet, task_index: usize) -> Self {
        Self {
            wake_set,
            task_index,
        }
    }

    /// Returns a `Waker` for this descriptor.
    ///
    /// Must be called on a descriptor that lives in a `static` (or otherwise
    /// for `'static`), because the returned `Waker` keeps only its raw data
    /// pointer. The waker is safe to clone and call from thread context or a
    /// kernel-aware interrupt handler. An urgent interrupt handler's wake is
    /// rejected completely: it neither marks the [`WakeSet`] bit nor signals
    /// the preemptive runtime, so it never touches scheduler state.
    pub fn waker(&'static self) -> Waker {
        // SAFETY: `self` is a `'static` `AsyncWakerData`, so the raw data
        // pointer stays valid for every clone and every use of the returned
        // `Waker`. The vtable functions below only read the descriptor, mark
        // the task's bit in its `WakeSet`, and signal the async wake channel;
        // clone and drop perform no allocation or deallocation.
        unsafe { Waker::from_raw(RawWaker::new(self as *const Self as *const (), &VTABLE)) }
    }
}

static VTABLE: RawWakerVTable =
    RawWakerVTable::new(clone_waker, wake_waker, wake_waker_by_ref, drop_waker);

unsafe fn clone_waker(data: *const ()) -> RawWaker {
    // SAFETY: every vtable function receives the same `'static` descriptor
    // pointer created in `AsyncWakerData::waker`; cloning only copies it.
    RawWaker::new(data, &VTABLE)
}

unsafe fn wake_waker(data: *const ()) {
    // SAFETY: `data` points to the `'static` `AsyncWakerData` supplied to
    // `Waker::from_raw`; wake consumes the waker but the descriptor itself is
    // static and remains valid.
    let target = unsafe { &*(data as *const AsyncWakerData) };
    wake_target(target);
}

unsafe fn wake_waker_by_ref(data: *const ()) {
    // SAFETY: same static descriptor invariant as `wake_waker`; the waker is
    // only borrowed and no state is freed.
    let target = unsafe { &*(data as *const AsyncWakerData) };
    wake_target(target);
}

fn wake_target(target: &AsyncWakerData) {
    // Urgent handlers must never touch kernel state. Reject the whole wake
    // before marking the WakeSet bit so a rejected urgent wake cannot leave a
    // stale readiness bit behind while the executor task stays blocked.
    if crate::interrupt::in_urgent_interrupt() {
        return;
    }
    let _ = target.wake_set.wake(target.task_index);
    let _ = preempt::signal_async_wake();
}

unsafe fn drop_waker(_data: *const ()) {
    // The descriptor is static, so dropping a waker has nothing to release.
}
