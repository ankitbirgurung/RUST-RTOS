# Learning Notes: Urgent Interrupts, Async Executor, and v1.0.0/v1.1.0 Features

These notes explain the v0.2.0 stages, the v1.0.0 additions, and the v1.1.0
motor safe-state, simulated robot, black-box, replay, and stack-guard work in
plain language and point to the few code lines that matter most. Each section
ends with one small exercise you can try on the host or in a QEMU image. The
last section covers how flash, RAM, and stack numbers are measured without
making real-time claims.

## Stage 1: Urgent Interrupts

### The simple idea

A Cortex-M interrupt priority is a number where **smaller means more urgent**.
NANO-RX uses two levels for device interrupts:

- **Urgent** (`0x40`, e.g. Timer1): the kernel must never delay it. It may run
  even while the kernel is in the middle of updating scheduler state.
- **Kernel-aware** (`0x80`, e.g. SysTick, UART0, Timer0): the kernel is allowed
  to mask it briefly with `BASEPRI` while it updates shared scheduler state.

`BASEPRI = 0x80` masks priorities `0x80` and lower-urgency values, but leaves
`0x40` (and higher-urgency exceptions such as faults and `SVCall`) enabled.
That gives the kernel a critical section that does **not** block urgent
interrupts.

Because an urgent interrupt can run in the middle of a kernel critical section,
it must not touch the scheduler, call blocking kernel functions, or print to the
console. If it tries, every fallible kernel entry point detects the urgent
context and returns an `UrgentContext` error instead of corrupting state.

### Key code lines

1. The priority constants and the mask rule
   (`arch/cortex-m/src/interrupt.rs`):

   ```rust
   pub const PRIORITY_URGENT: u8 = 0x40;
   pub const PRIORITY_KERNEL_AWARE: u8 = 0x80;
   pub const BASEPRI_THRESHOLD: u8 = PRIORITY_KERNEL_AWARE;

   const fn effective_mask(previous: u8) -> u8 {
       if previous == 0 || previous > BASEPRI_THRESHOLD {
           BASEPRI_THRESHOLD
       } else {
           previous
       }
   }
   ```

   The critical section writes `BASEPRI = effective_mask(previous)` and restores
   `previous` on drop, then executes `ISB` so the restored priority takes effect
   before the caller continues. It never weakens a mask that was already
   stronger.

2. How urgent context is detected (`arch/cortex-m/src/interrupt.rs`):

   ```rust
   pub fn in_urgent_interrupt() -> bool {
       let exception = read_ipsr();
       exception != 0 && active_exception_priority(exception) < BASEPRI_THRESHOLD
   }
   ```

   `read_ipsr()` returns `0` in Thread mode. In Handler mode it returns the
   active exception number; the code looks up that exception's configured
   priority and compares it with `0x80`.

3. The guard that keeps urgent handlers out of the scheduler
   (`arch/cortex-m/src/preempt.rs`):

   ```rust
   fn with_runtime<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
       debug_assert!(
           !interrupt::in_urgent_interrupt(),
           "urgent interrupt handler must not access the kernel runtime"
       );
       interrupt::critical_section(|| {
           // SAFETY: kernel-aware interrupts and PendSV are masked by BASEPRI,
           // and urgent handlers are rejected before reaching this function.
           let runtime = unsafe { &mut *RUNTIME.0.get() };
           f(runtime)
       })
   }
   ```

   The public functions check `in_urgent_interrupt()` first and return an error
   before calling `with_runtime`. Read-only accessors return neutral values
   instead of borrowing the runtime.

4. Setting every priority explicitly at boot
   (`arch/cortex-m/src/boot.rs` and `platforms/mps2-an386/src/lib.rs`):

   ```rust
   scb.set_priority(SystemHandler::SVCall, PRIORITY_SVCALL);        // 0x00
   scb.set_priority(SystemHandler::SysTick, PRIORITY_KERNEL_AWARE); // 0x80
   scb.set_priority(SystemHandler::PendSV, PRIORITY_PENDSV);        // 0xFF
   ```

   MPS2 sets Timer1 to `0x40` and Timer0 to `0x80`. The `qemu-irq-priority`
   image demonstrates the ordering: a task holds `BASEPRI = 0x80`, pends both
   timers, and Timer1 runs immediately while Timer0 waits until the section
   ends.

### Exercise

In `kernel::preempt` (host-testable, no hardware needed), add a small check or
trace showing that a mutex/queue operation called from urgent context returns
`UrgentContext` **without** changing the owner, waiter mask, queue length, or
`pending_action`. Then extend `qemu-irq-priority` so its urgent Timer1 handler
also calls a read-only accessor and verifies it returns the neutral value.

## Stage 2: No-Heap Async Executor

### The simple idea

Rust `async` code is a state machine: each `async` block becomes a `Future`, and
the runtime polls it by calling `poll(cx)`. A future returns:

- `Poll::Ready(())` when it is done, or
- `Poll::Pending` when it cannot continue yet.

When a future returns `Pending`, it stores `cx.waker().clone()` somewhere (for
example in an interrupt handler's shared state). Later, an interrupt calls
`waker.wake()`. That must eventually cause the future to be polled again.

NANO-RX's stage 2 executor has three rules:

1. **No heap:** futures are pinned on the stack of one preemptive task and
   borrowed by `AsyncExecutor<N>`; the capacity `N` is a compile-time constant.
2. **Poll only what is ready:** a `WakeSet` is an atomic bitmask. A waker sets
   one bit, and `poll_ready()` polls newly registered tasks plus tasks whose bit
   is set. A pending task with no wake is not polled again.
3. **No busy polling:** when all tasks are pending, `poll_ready()` returns
   `PollOutcome::Pending`. The preemptive task then calls
   `preempt::wait_async_wake()`, which blocks on a one-message queue. The
   scheduler switches to the idle task and executes `WFI` until a kernel-aware
   interrupt (or another task) wakes the executor task.

The kernel side stays safe Rust (`#![forbid(unsafe_code)]`). Constructing a
`core::task::Waker` from a raw vtable requires `unsafe`, so that tiny boundary
lives in `arch/cortex-m/src/waker.rs`. The architecture waker marks the task's
bit in the `WakeSet` and calls `preempt::signal_async_wake()`, which queues a
token on the wake channel and wakes the blocked executor task.

### Key code lines

1. The wake bitmask (`kernel/src/async_exec.rs`):

   ```rust
   pub struct WakeSet {
       ready: AtomicU32,
   }

   impl WakeSet {
       pub fn wake(&self, index: usize) -> bool {
           if index >= MAX_WAKE_TASKS {
               return false;
           }
           self.ready.fetch_or(1u32 << index, Ordering::Release);
           true
       }

       pub fn take_ready(&self) -> u32 {
           self.ready.swap(0, Ordering::AcqRel)
       }
   }
   ```

   Multiple interrupts before the next poll coalesce into one bit. `swap(0)`
   takes and clears all ready bits atomically.

2. Polling only ready tasks (`kernel/src/async_exec.rs`):

   ```rust
   loop {
       let ready = wake.take_ready();
       for (index, slot) in self.slots.iter_mut().enumerate() {
           let Some(slot) = slot.as_mut() else { continue; };
           if slot.completed { continue; }
           let woken = (ready & (1u32 << index)) != 0;
           if slot.started && !woken { continue; }
           slot.started = true;
           let waker = slot.waker.clone();
           let mut context = Context::from_waker(&waker);
           if slot.future.as_mut().poll(&mut context).is_ready() {
               slot.completed = true;
           }
       }
       if wake.has_pending() { continue; }
       break;
   }
   ```

   The outer loop handles a wake that arrives while a task is being polled,
   including a future that wakes itself. If no new bit appeared, the loop exits
   and the caller gets `Pending` or `Complete`.

3. The Cortex-M waker boundary (`arch/cortex-m/src/waker.rs`):

   ```rust
   pub fn waker(&'static self) -> Waker {
       // SAFETY: `self` is a `'static` AsyncWakerData, so the raw data
       // pointer stays valid for every clone and every use of the returned
       // `Waker`. Clone and drop do not allocate or deallocate.
       unsafe { Waker::from_raw(RawWaker::new(self as *const Self as *const (), &VTABLE)) }
   }

   fn wake_target(target: &AsyncWakerData) {
       if crate::interrupt::in_urgent_interrupt() {
           return;
       }
       let _ = target.wake_set.wake(target.task_index);
       let _ = preempt::signal_async_wake();
   }
   ```

   Clone and drop only copy or ignore the static pointer; there is no
   allocation. The waker is safe from thread context and kernel-aware
   interrupts. An urgent wake is rejected before it marks the `WakeSet`, so it
   leaves no stale bit and never touches scheduler state; `signal_async_wake()`
   itself also returns `QueueError::UrgentContext`. The `qemu-irq-priority`
   urgent Timer1 handler verifies both rejections.

4. Blocking instead of spinning (`arch/cortex-m/src/preempt.rs`):

   ```rust
   static ASYNC_WAKE_QUEUE: Queue<1> = Queue::new();

   pub fn signal_async_wake() -> Result<(), QueueError> {
       ASYNC_WAKE_QUEUE.try_send(1)
   }

   pub fn wait_async_wake() -> Result<(), QueueError> {
       ASYNC_WAKE_QUEUE.receive().map(|_| ())
   }
   ```

   `wait_async_wake()` marks the executor task `Waiting` and pends `PendSV`, so
   the idle task runs `WFI`. A later interrupt wake queues a token and wakes the
   task. If the interrupt fires before the task calls `wait_async_wake()`, the
   token is already in the one-message queue and `receive()` returns
   immediately, so no wake-up is lost.

5. The firmware pattern (`firmware/src/bin/qemu-async-exec.rs`):

   ```rust
   let mut executor = AsyncExecutor::<2>::new();
   let mut future0 = core::pin::pin!(wait_event(0));
   let mut future1 = core::pin::pin!(wait_event(1));
   executor.register(future0.as_mut(), WAKER0.waker())?;
   executor.register(future1.as_mut(), WAKER1.waker())?;

   loop {
       match executor.poll_ready(&WAKE_SET) {
           PollOutcome::Complete => break,
           PollOutcome::Pending => {
               preempt::wait_async_wake()?;
           }
       }
   }
   ```

   Each Timer0 interrupt sets one event flag and calls that task's static waker.
   The image checks that each future was polled exactly twice (once initially
   and once after its interrupt), the idle task ran while the executor was
   blocked, and all boot self-tests passed.

### Exercise

Write a host test in `tests/runtime/tests/async_executor_tests.rs` with a future
that returns `Pending` once, wakes itself during that poll, and then returns
`Ready`. Register it with a `WakeSet`, call `poll_ready()` once, and assert that
the future was polled twice in that single call and the result is
`PollOutcome::Complete`. Then add a second task that stays pending and assert
that a wake for the first task does not increment the second task's poll count.

## v1.0.0 item 2: Event signals and bounded waits

1. **Latched bits, not pulses.** `kernel::EventState` keeps a 32-bit `bits`
   value and a waiter mask. `set` ORs bits in and never clears them; `clear`
   removes bits explicitly. A waiter chooses `Any` (at least one requested bit)
   or `All` (every requested bit), and `set` wakes every waiter whose condition
   becomes true. A per-task `event_wait_satisfied` flag remembers a wake even
   if another task clears the bits before the waiter resumes.

2. **Timeouts without a heap or resource pointers.** `Schedule` already stored
   a deadline for sleepers. A timed mutex/queue/event wait marks the task
   `Waiting` with `timed_wait = true` and a deadline. On expiry, the task becomes
   `Ready`, but waiter selection only accepts tasks still in `Waiting`, so an
   expired task cannot be handed a mutex or consume a queue message. When the
   wrapper resumes it removes its waiter bit and returns `Timeout`. A mutex
   handoff that happened before the deadline wins, and mutex timeout recomputes
   the owner's inherited priority.

3. **Try it:** in `qemu-events-timeouts`, `task_high` calls
   `EVENT.wait_timeout(0b0100, All, 3)`, checks `EVENT.waiter_count() == 0`, and
   then lets Timer0 set and clear bits to wake its `Any` wait. It also calls
   `QUEUE.receive_timeout(3)` and `MUTEX.lock_timeout(4)` while LOW owns the
   mutex, checking that both waiter counts return to zero. Host coverage lives in
   `kernel::preempt` tests `event_waits_for_any_or_all_and_signal_wakes_matching_waiters`,
   `event_wait_timeout_removes_waiter_and_zero_timeout_polls`,
   `queue_timeouts_clean_up_waiter_bits_and_preserve_resource_wakes`, and
   `mutex_timeout_cleans_up_waiter_and_restores_priority_inheritance`.

### Exercise

Add a task that waits with `EventWaitMode::All` for two bits while another task
sets only one bit and lets the timeout expire; assert the waiter is removed and
the second bit set later wakes nobody until a new wait is started.

## v1.0.0 item 3: Software timers and task exit with safe slot reuse

1. **A timer is a handle plus a fixed slot.** `SoftwareTimer` is a tiny static
   handle holding an atomic slot index. On its first successful start the
   scheduler binds it to one of eight `TimerSlot`s in the runtime and records
   one-shot or periodic mode, the period, the next deadline, and a
   `fn(TimerId)` callback. Stopping clears the active flag but keeps the slot
   bound, so restarting the same handle reuses the same slot instead of
   consuming another one. Callbacks run from `PreemptScheduler::process_timers`
   inside the scheduler switch path with the runtime borrowed, so they must be
   short and must not call back into kernel APIs; updating atomics is the
   intended use.

2. **Exiting a task is a two-step operation.** The task calls
   `preempt::try_exit()` (or `exit()`) from thread context. The runtime first
   checks that the current task is `Running` and owns no mutex, then records a
   PendSV `Exit` action and waits. Only after PendSV has saved the outgoing
   context does `switch_exit` free the `Schedule` slot and reset every
   per-slot field (bounds, stack view, priorities, mutex flag, event wait
   state, CPU ticks). This ordering matters: a slot cannot be reused while its
   old task is still executing on that stack. The exiting stack itself remains
   owned by its `'static` allocation; the next `spawn` supplies a fresh static
   stack, so slot reuse cannot alias the old stack.

3. **Try it:** in `qemu-timers-exit`, the HIGH controller starts a one-shot
   timer (2 ticks) and a periodic timer (2 ticks), then sleeps 6 ticks. LOW
   runs while HIGH sleeps, locks a mutex to verify `try_exit()` returns
   `ExitError::HoldsMutex`, unlocks, and exits with `preempt::exit()`. HIGH
   wakes to see callback counts 1 and 3, stops the periodic timer, checks that
   the old slot's `task_info` is `None`, and spawns two replacement tasks that
   both receive the freed slot ID. Host coverage lives in `kernel::preempt`
   tests `software_timers_fire_one_shot_and_periodic_and_can_stop`,
   `software_timer_errors_capacity_and_context_rejection`, and
   `task_exit_releases_slot_and_reuse_resets_all_state`.

### Exercise

Add a periodic timer that calls a task-wakeup event every few ticks, and let a
task exit while that timer is still running. Confirm the timer keeps firing
into the event with no task holding its old slot, then spawn a replacement and
check that its priority and CPU tick counter start clean.

## v1.0.0 item 4: Nested mutex locking and transitive priority inheritance

1. **Why nested locks need more than a count.** A task can legitimately need
   two locks (for example a device lock and a queue lock) at once. Tracking
   only a boolean "holds a mutex" cannot answer which mutex is held, cannot
   enforce a bounded nesting depth, and cannot undo the right inheritance when
   one lock is released. The scheduler now stores a small fixed held-mutex list
   per task slot (up to `MAX_NESTED_MUTEXES = 4`), a count, and the mutex
   address a blocked task is waiting on. No heap is needed, and locking the
   same mutex again still returns `RecursiveLock`; only a new distinct mutex
   beyond the depth limit returns `NestedLock`.

2. **Inheritance is a wait-for graph fixpoint.** Each time a task blocks or
   unlocks, `recompute_priorities` resets every effective priority to its base
   and repeatedly donates a waiting task's effective priority to the task that
   holds the mutex it waits on, stopping when a pass changes nothing. Consider
   LOW holding outer, MID holding inner and waiting on outer, and HIGH waiting
   on inner. First HIGH donates 3 to MID, then MID's boosted 3 propagates to
   LOW, so LOW outranks a priority-2 NOISE task. A single-hop or base-priority
   calculation would leave LOW at 1 and let NOISE starve the chain. Bounding
   the passes by the number of task slots also makes a deadlock cycle converge
   instead of looping forever.

3. **Unlock recomputes, it does not blindly reset.** When LOW unlocks the
   outer mutex, ownership is handed to MID and priorities are recomputed from
   what remains: LOW drops back to base (it holds nothing), while MID keeps
   its boost because it still holds inner with HIGH waiting. Unlocking inner
   hands it to HIGH and drops MID to base. Timed-out waits delete the wait edge
   and run the same recomputation, so a timeout unwinds inheritance one level
   at a time. `try_exit()` rejects a task that still holds any mutex.

4. **Try it:** in `qemu-preempt-mutex`, phase 2 has LOW snapshots
   `preempt::task_info` for all four tasks right before unlocking outer and
   requires LOW/MID/HIGH effective priority 3, NOISE Ready at priority 2, and
   the expected task states. Host coverage lives in
   `mutex_supports_nested_locks_and_rejects_depth_recursive_and_context_errors`,
   `nested_mutex_inheritance_propagates_through_chain_and_unwinds`, and
   `nested_mutex_timeout_unwinds_inheritance_level_by_level`.

### Exercise

Create three mutexes and three tasks. Have LOW lock A then B, MID lock C and
wait on B, and HIGH wait on C. Print each task's effective priority while the
chain is blocked, then unlock A and B from LOW in either order and confirm the
boosts unwind only as each wait edge disappears.

## v1.0.0 item 5 / v1.1.0 item 7: MPU stack guards and local arrays

1. **A guard is geometry, not a separate allocation.** Every task stack is a
   static 512-byte-aligned `[u32]` slice. The low 128 words (512 bytes) are
   reserved as the no-access MPU guard; word 128 is the canary
   (`0xDEAD_BEEF`), and the usable stack is the remaining words above it. That
   is why the minimum total is 208 words: 128 guard + 1 canary + 52-word
   initial frame + 26-word full PendSV save + 1 alignment-slack word (80 usable
   words). `kernel::stack::StackGuard` records the guard base and size,
   `StackBounds::from_guarded_slice` derives the usable bounds excluding the
   guard, and the idle stack gets the same 512-byte guard. Existing 4 KiB
   arrays keep their size; 512 bytes of each become the guard. v1.1.0 item 7
   enlarged the guard from 128 to 512 bytes (and the C ABI minimum from 112 to
   208 words, ABI version 5) so local frames up to 256 bytes plus compiler
   overhead hit the guard rather than skipping over it.

2. **One MPU region follows the running task.** Cortex-M4 has eight MPU
   regions; NANO-RX uses only region 0. `arch/cortex-m/src/mpu.rs` programs
   region 0 with the guard's 512-byte-aligned base, size encoding `8`
   (512 bytes), no access (AP = 0), and execute-never, then enables the MPU
   with `PRIVDEFENA = 1` so the privileged default map still covers all other
   memory. The 512-byte guard is large enough to hold a worst-case hardware
   exception frame (up to 108 bytes including alignment padding) and local
   frames up to 256 bytes plus compiler overhead, so an interrupt taken near
   the bottom of the usable stack fails exception stacking inside the guard
   instead of writing below it, and a local-array write that reaches the guard
   faults before modifying memory. `try_start` enables the MPU with the first
   task's guard, and `nano_rx_pendsv_switch` reprograms region 0 for the
   incoming task (or the idle stack) on every switch while kernel-aware
   interrupts and `PendSV` are masked. The guard catches a downward overflow
   into that 512-byte region before the write completes; it does not isolate
   the rest of memory, and a very large local frame can subtract more than 512
   bytes in one step and skip over the guard without touching it.

3. **The fault path is `MemManage`, not the canary check.** A store to the
   guard raises `MemManage` (priority 0) with `CFSR.DACCVIOL` (bit 1) and
   `CFSR.MMARVALID` (bit 7) set, and `MMFAR` holds the faulting guard address.
   When exception stacking itself hits the guard, hardware sets
   `CFSR.MSTKERR` (bit 4) and did not write the stacked frame. All four fault
   vectors use raw-pointer trampolines; the shared capture path checks
   `MSTKERR` before forming any frame reference, reports
   `ErrorCode::FaultMemManage`/`MemManage` instead of `HardFault`, and leaves
   the stacked-register fields zeroed so it never reads the missing frame.
   `fault::capture_and_report` records `KernelError::new(ErrorCode::FaultMemManage,
   ...)` in `DIAGNOSTICS`. The `PendSV` canary/PSP check still exists for a
   damaged canary in usable memory, an out-of-bounds saved PSP, or a large
   frame that skipped the guard; that path is deliberately after the fact, and
   `qemu-preempt-overflow` keeps testing it by writing word 128 (above the
   guard). The custom reporter in `qemu-mpu-guard` validates the MemManage
   fields, the active guard, diagnostics, and self-tests, and prints
   `QEMU-MPU-GUARD RESULT: PASS` only if the guard write faulted before
   changing memory. `qemu-mpu-recursion` exercises real recursive growth into
   the guard: its task recurses with a small frame, parks PSP 16 bytes above
   the guard, and lets SysTick stacking fail with `MSTKERR`; the reporter
   verifies the `MemManage` report and that a 128-word sentinel region below
   the guard is unchanged before printing `QEMU-MPU-RECURSION RESULT: PASS`.
   `qemu-mpu-local-arrays` (v1.1.0 item 7) runs local byte arrays of 8, 16, 32,
   64, 128, 192, and 256 bytes across resets; every size must fault in
   `MemManage` with `DACCVIOL`/`MMARVALID` and `MMFAR` inside the 512-byte
   guard while the sentinel below stays unchanged, then print
   `QEMU-MPU-LOCAL-ARRAYS RESULT: PASS`.

4. **Try it:** in `qemu-mpu-guard`, task B verifies its guard and yields; task
   A verifies that `PendSV` reprogrammed region 0 to A's guard, then writes the
   guard base. In `qemu-mpu-recursion`, the task recurses to the bottom of the
   usable stack and waits for SysTick with PSP just above the guard, checking
   that the failed stack frame never reaches the sentinel below it. Host
   coverage lives in `kernel::stack` tests
   `minimum_stack_holds_guard_canary_initial_frame_and_pendsv_save`,
   `guard_region_geometry_and_guarded_slice_bounds`, and
   `guard_rejects_bad_alignment_size_and_small_bounds`. QEMU execution of
   these images is **NOT RUN** here because `qemu-system-arm` is not
   installed.

### Exercise

Change one task's static stack declaration to `#[repr(align(8))]` and confirm
`spawn` rejects it with the alignment error before any frame is written. Then
restore 512-byte alignment, make task A write to `guard_base + 4` instead of
the base, and explain why the MPU still faults with `MMFAR` inside the guard
(the region covers all 512 bytes, not just the first word).
## v1.0.0 item 6: Critical-task watchdog reset

1. **A software watchdog needs a time base and a policy, not a peripheral.**
   `kernel::watchdog::Watchdog<const N: usize>` is hardware-independent and
   stores fixed entries (`TaskId`, timeout, last check-in, deadline). It uses
   the same `deadline_after`/`has_reached` helpers as sleep, so a timeout that
   straddles the `u32` tick wrap still expires at the right tick. Timeout zero
   and values above `MAX_SLEEP_TICKS` are rejected to keep every comparison in
   the wraparound-safe half-range. The runtime uses eight slots; no heap is
   involved.

2. **Where to evaluate and what to do on expiry.** The kernel does not own
   SysTick or a reset pin, so the Cortex-M runtime stores the table in its
   runtime cell, exposes register/kick/unregister/info under the `BASEPRI`
   critical section, and polls it from `preempt::on_tick`. Registration and
   unregistration are thread-only; a check-in may also come from a
   kernel-aware ISR, while urgent context returns `UrgentContext` without
   touching the runtime. On expiry the tick hook records
   `ErrorCode::WatchdogTimeout` with the task ID, reports `[WATCHDOG]`, and
   calls `boot::system_reset()` (`SCB::sys_reset()` / `SYSRESETREQ`). The
   reporter hook exists so a regression image can validate the report; if it
   returns, the reset still happens.

3. **Slot reuse must not inherit a watchdog.** Task exit removes the exiting
   task's entry before releasing its scheduler slot, and `spawn` also clears
   any stale entry for a reused slot. Otherwise a new task could be killed by
   the old task's deadline, or an old task's check-in could hide a new task's
   hang.

4. **Try it:** in `qemu-watchdog`, a healthy higher-priority keeper task
   checks in every 3 ticks with a 50-tick timeout, while a lower-priority
   critical task checks in once after 2 ticks with a 12-tick timeout and then
   stops. The custom reporter validates the timeout fields, diagnostics, keeper
   entry, and self-tests, writes a `.uninit` marker, and returns so the core
   resets. The second boot sees the marker, prints
   `QEMU-WATCHDOG RESULT: PASS`, and exits 0. Host coverage lives in
   `kernel::watchdog::tests` (register/check-in refresh, invalid timeout/
   duplicate/capacity errors, missing-entry errors, wraparound polling order,
   and clear). QEMU execution of the image is **NOT RUN** here because
   `qemu-system-arm` is not installed.

### Exercise

Register two tasks with different timeouts, let the longer-timeout task keep
checking in, and stop the shorter-timeout task. Explain why `poll` returning
the first expired entry is sufficient when `report_watchdog_timeout` resets the
core if the reporter returns, and why a reporter that exits the emulator
directly must validate the entry itself.
## v1.0.0 item 7: Robot motor demo with urgent emergency stop

1. **Keep the plant hardware-independent.** `kernel::motor` contains only
   integer logic: `SimulatedEncoder` is a deterministic first-order motor model
   whose command sets a target velocity in counts per tick, whose velocity
   moves halfway to that target each step, and whose position advances by the
   resulting velocity. `MotorController` computes a saturating proportional
   command (`gain * (target - position)`, clamped to `+/-1000`) and holds a
   latched emergency-stop flag that forces zero output until an explicit
   `clear_emergency_stop`. Because there is no floating point, no peripheral
   access, and no heap, the same logic is covered by fast host tests.

2. **Fixed-rate control is deadline scheduling, not `sleep(period)`.** If a
   task simply sleeps for a full period after each iteration, execution time
   accumulates as drift. `FixedRateLoop` tracks the next absolute deadline
   using wraparound-safe tick arithmetic. A normal wake returns
   `deadline - now` and advances the deadline by exactly one period; a late
   wake within the period returns the shorter remaining wait; reaching or
   passing a deadline counts a miss and resynchronizes to `now + period`. The
   firmware calls it with a 5-tick period and verifies 5-tick intervals and
   zero missed deadlines.

3. **An urgent emergency stop must not call the kernel.** The emergency-stop
   button is simulated by pending urgent Timer1 (`0x40`) from inside a
   kernel-aware `BASEPRI` (`0x80`) critical section. Because urgent interrupts
   are never masked by the kernel, Timer1 runs immediately, while the kernel
   cannot be entered. Its handler therefore does only platform/register/atomic
   work: `timer1::stop_and_clear()`, `basepri::read()`, and stores to static
   atomics (`ESTOP_BASE_PRIORITY`, `ESTOP_COUNT`, `ESTOP_LATCHED`). It calls no
   kernel function and touches no scheduler state.

4. **Latch the stop and verify the physical effect.** The control task polls
   the atomic latch at the start of each iteration, calls
   `MotorController::emergency_stop`, and keeps commanding zero for the rest of
   the run. The image checks closed-loop progress before the stop, urgent
   execution inside the critical section with `BASEPRI` still `0x80`, exactly
   one latch, zero post-stop commands, and that the simulated plant coasts to
   zero velocity. Host coverage lives in `kernel::motor::tests` (plant model,
   controller saturation/extremes, latch behavior, fixed-rate scheduling and
   wraparound, and the full demo scenario). QEMU execution of `robot_motor` is
   **NOT RUN** here because `qemu-system-arm` is not installed; this is a
   functional simulation, not a hardware motor driver or a real-time claim.

### Exercise

Change `CONTROL_PERIOD_TICKS` from 5 to 10 in `robot_motor` and predict how
many plant steps are needed for the velocity to reach zero after the latch.
Then make the urgent handler read `preempt::now()` (a kernel call) and explain
why that violates the urgent-context rule even though the handler would still
compile and run inside the critical section.

## v1.0.0 item 8: C ABI and useful shell commands

1. **The C ABI is a thin, validated skin over the kernel.** `capi/src/lib.rs`
   exports `extern "C"` functions that check context first (urgent, then
   kernel-aware/thread), validate every pointer and alignment, and only then
   call the kernel's existing `preempt`, `Event`, or `SoftwareTimer` methods.
   That ordering is why an urgent Timer1 hook gets
   `NANO_RX_ERR_URGENT_CONTEXT` even when it passes a valid pointer, and why a
   kernel-aware Timer0 hook gets `NANO_RX_ERR_INTERRUPT_CONTEXT` for
   task-only calls. The C header (`include/nano_rx.h`, ABI version 5) is the
   contract: 30 functions, opaque storage sized by build-time `_Static_assert`
   checks, status codes `-15..-19` for timeout, duplicate/missing watchdog
   entries, invalid timers, and exiting while holding a mutex, a 208-word
   minimum stack, and 512-byte stack alignment. ABI version 5 only changed
   the minimum stack/alignment requirement; version 4 added the timeout,
   event, timer, task-exit, and watchdog functions.

2. **New operations reuse the kernel's existing objects.** The event group is
   `kernel::event::Event` (latched bits plus waiter masks), the software timer
   handle is `kernel::timer::SoftwareTimer` (one slot in the scheduler's fixed
   8-slot timer table), and watchdog calls drive the fixed 8-slot
   `kernel::watchdog::Watchdog` table already polled from `preempt::on_tick`.
   The timer callback type changed to `extern "C" fn(u32)` so the same
   function pointer works from Rust and C, and the callback receives its
   stable timer slot ID. Callbacks run inside the kernel runtime critical
   section, so they must only touch atomics or urgent-safe state and must not
   call kernel APIs.

3. **Shell commands expose the same features without a host.** `nano-rx` owns
   static `SHELL_EVENT` and `SHELL_TIMER` objects plus an atomic callback
   counter. `event set/clear/wait/status` drives the event group (decimal or
   `0x` masks), `timer start <ticks> [periodic]`/`timer stop` arms or stops the
   timer and `timers` lists bound slots, and `watchdog register <ticks>` /
   `kick` / `unregister` / `watchdog` registers the shell task, checks in, or
   lists entries. The parser stays in `kernel::shell::parse_command` and is
   covered by host unit tests, so the shell task itself remains small.

4. **Try it:** in `qemu-capi`, `task_ephemeral` sets a flag and calls
   `nano_rx_task_exit()`; `task_holder` locks `g_mutex_timeout` and sleeps 500
   ticks so HIGH's `nano_rx_mutex_lock_timeout(..., 2)` must time out and
   unwind priority inheritance. On the host, add a parser case for
   `event wait 0x80000000 5` and explain why `event set 0` must return
   `NANO_RX_ERR_INVALID_ARGUMENT`. Host tests (180) and the C layout probe
   pass; QEMU execution of `qemu-capi` and the shell commands is **NOT RUN**
   here because `qemu-system-arm` is not installed.

## v1.1.0 item 1: Motor safe state

1. **Safe state is a latch, not a boolean.** `kernel::safety::SafeState` starts
   latched with reason `Boot` and stores one `SafeStateReason`: `Boot`,
   `EmergencyStop`, `Fault`, `Panic`, `WatchdogExpiry`, `Reset`, or
   `CommandTimeout`. `arm()` succeeds only from `Boot`, so a reboot or reset
   cannot silently re-enable motors. While a reason is latched, `gate()` and
   `apply()` return `0` for every command.

2. **Only operator faults are clearable.** `clear_operator_latch()` clears
   only `EmergencyStop` or `CommandTimeout` and leaves the state unarmed;
   fatal reasons (`Fault`, `Panic`, `WatchdogExpiry`, `Reset`) stay latched
   until a fresh boot. `record_command(now)` starts the command timeout and
   `check_timeout(now)` latches `CommandTimeout` when the deadline passes.

3. **Fatal paths call a hook.** The Cortex-M fault, panic, watchdog, and reset
   paths call an installed safe-state hook before reporting/resetting. In
   `nano-rx` that hook forces zero motor output and freezes the persistent black
   box directly without taking a mutex (a fatal path must not block).
   `qemu-safe-state` runs four boots via `.uninit` stage/reason words and checks
   boot-safe output, emergency stop and operator clear/re-arm, command timeout,
   a real `UsageFault`, panic, watchdog expiry, and reset, printing
   `QEMU-SAFE-STATE RESULT: PASS`.

### Exercise

Add a host test that arms `SafeState`, latches `EmergencyStop`, clears it, and
asserts the state is still unarmed until `arm()` is called. Then latch `Fault`
and confirm `clear_operator_latch()` returns false and `gate(500)` is still
zero.

## v1.1.0 item 2: Simulated two-wheeled robot

1. **Drivers are traits; the simulation is deterministic.** `kernel::robot`
   defines motor, encoder, and distance-sensor traits with simulated
   implementations (`SimulatedMotorDriver`, `SimulatedDistanceSensor`,
   `SimulatedTwoWheelRobot`). All arithmetic is integer, so target and host run
   the same code and produce the same result. No floating point, heap, or
   hardware peripheral is involved.

2. **One controller owns safety.** `RobotController` holds `ControlSettings`
   (defaults: target 500 mm, gain 2, damping 1, balance 1, timeout 25 ticks,
   max command 1000) and a `SafeState`. `step(inputs)` records the command
   time, gates output through the safe state, computes a bounded left/right
   command from distance, encoder velocity, and balance, and latches `Fault`
   on a distance-sensor fault or `CommandTimeout` on timeout. The 30-step
   closed loop from 800 mm has checksum `0x3A67_8A06`, distance 505 mm, and
   left position 295; `qemu-robot` verifies those and then injects a sensor
   fault to confirm zero outputs, printing `QEMU-ROBOT RESULT: PASS`.

### Exercise

Change `ROBOT_DEFAULT_TARGET_DISTANCE_MM` in a host test and compute how the
30-step final distance and checksum change. Then inject a sensor fault on step
10 and explain why every later decision stays at zero until a fresh boot.

## v1.1.0 item 3: Persistent robot black box

1. **Fixed ring with checksummed header and records.**
   `kernel::blackbox::BlackBox<const N: usize>` stores a 52-byte header and `N`
   52-byte records (format version 2). The header holds magic, version, record
   size, capacity, count, head, next sequence, frozen flag and reason, header
   CRC, records CRC, and geometry. Each record stores sequence, tick, left/right
   encoder position/rate/velocity, distance, flags, arm request, command, motor
   outputs, safe state, the pre-step safety reason, and the pre-step last command
   tick (plus pre-armed/pre-last-command flags). CRC-32 covers header and
   records; `init()` validates storage across reset (`.uninit`) and clears
   corrupt or incompatible data.

2. **Freezing preserves evidence, and normal reset does not freeze.** `push()`
   rejects new records once frozen; `freeze(reason)` latches the first failure
   reason, while boot and normal reset map to no freeze so the motors stay gated
   without freezing the recorder. `clear()` removes records and a latched
   failure so the robot runs and records again. In `nano-rx` the robot task
   records every 5 ticks into `BlackBox<64>` (3,380 bytes; 3,384 bytes
   `.uninit` with the 4-byte demo stage word), serialized by a kernel mutex,
   while the safe-state hook freezes it directly on failure. The measured cost
   is RAM 3,380 bytes and bounded CRC work: header 46 bytes, record 52 bytes,
   append push 98 bytes, worst-case full-ring push 46 + 64 * 52 = 3,374 bytes.
   No runtime CPU figure is claimed while QEMU is `NOT RUN`.

3. **Reset survival is tested explicitly.** `qemu-blackbox` records 8 normal
   steps plus a sensor-fault step (with pre-step safety state) into a
   capacity-16 box (888 bytes `.uninit`), freezes on `SensorFailure`, resets,
   then verifies records, freeze reason, recorded pre-step state, checksums,
   rejection of further pushes, exact replay, changed-gain first difference, and
   dump formatting before `QEMU-BLACKBOX RESULT: PASS`.

### Exercise

Compute `memory_bytes()` for `BlackBox<64>` from the 52-byte header and 52-byte
records, then fill a capacity-4 box with five pushes and list the retained
sequence numbers in chronological order.

## v1.1.0 item 4: Shell dump and host replay

1. **A stable text format is the interface.** `blackbox` and `blackbox dump`
   print `BLACKBOX v2`, a header line, a settings line, one record line per
   stored step (including `pre_armed`, `pre_safe`, and `pre_last_cmd`), and
   `BLACKBOX END`. `blackbox clear` clears records and a latched failure so the
   robot runs and records again. The host `nano-replay` CLI (`tools/replay`)
   extracts the dump even from a full terminal transcript, verifies both the
   header and record CRC-32 checksums and rejects altered dumps, prints the
   timeline, and replays each recorded input through the shared
   `RobotController`.

2. **Exact replay checks decisions, not guesses.** `kernel::replay` seeds the
   controller from the pre-step safety state in the oldest surviving record
   (armed flag, latched reason, last command tick), so replay remains exact
   after the ring wraps. It compares recomputed motor outputs and safe-state
   values against the recorded values and reports the first mismatch. If
   everything matches, replay confirms the shared controller would make the
   same decisions from the recorded inputs.

### Exercise

Delete one record line from a captured dump and run `nano-replay`; explain why
the checksum and geometry checks reject it before replay. Then alter a
`pre_armed` or `pre_safe` field and explain why the record checksum catches it.

## v1.1.0 item 5: What-if replay

1. **Changed settings show the first differing decision.** `replay_records`
   accepts altered `ControlSettings` (the host CLI exposes `--gain`,
   `--damping`, `--balance`, `--target-mm`, `--max-command`, and `--timeout`)
   and returns the first index where the recomputed decision differs from the
   recording.

2. **It cannot predict subsequent motion.** What-if replay feeds the recorded
   sensor inputs through the changed controller. In reality a different
   command would have moved the simulated robot differently, so later recorded
   inputs would not be the inputs the changed controller would have seen. The
   tool reports the first difference and stops short of claiming a new
   trajectory; the docs and output state this limitation.

### Exercise

Run what-if replay with `--gain 4` on a dump and find the first differing
record. Then explain why replaying the remaining recorded steps with that gain
does not tell you where the robot would actually have gone.

## v1.1.0 item 6: One-command failure demo

1. **The failure sequence is scripted end to end.** `blackbox demo` restarts
   only the simulated plant, drives four steps with changing nonzero outputs,
   then injects a distance-sensor failure so the final step records zero output
   and latches `Fault`, maps that sensor-caused failure to
   `BlackBoxFreezeReason::SensorFailure`, sets the persistent
   `DEMO_STAGE_CRASHED` word, and panics. After reset the next boot sees that
   stage word and prints `BLACKBOX DEMO DUMP BEGIN`/`END` around the automatic
   dump.

2. **One host command drives and checks it.** `tools/blackbox_demo.ps1` starts
   `nano-rx`, sends `blackbox demo`, waits for the robot to drive with changing
   nonzero outputs, fail, crash, and reboot, captures the `BLACKBOX v2` dump
   block, checks `freeze_reason=SensorFailure`, the final zero-output fault
   record, and the dump format, runs `nano-replay` on the captured dump
   requiring every record to match, and prints `BLACKBOX DEMO: PASS`.
   `tools/test_qemu.ps1` runs it after the interactive product checks and also
   replays the captured long-run dump (64 records) and demo dump itself.

### Exercise

Change the demo script's timeout to be too short and explain which check fails
first. Then explain why the final record must show zero outputs and
`safe=Fault` even though the freeze reason is `SensorFailure`.

## v1.1.0 item 7: Enlarged guard and local arrays

1. **Why enlarge the guard?** A 128-byte guard could be skipped by a local frame
   larger than 128 bytes in a single stack-pointer adjustment, landing in
   accessible memory below the guard without ever touching it. v1.1.0 aligns
   stacks to 512 bytes, makes the no-access guard 128 words (512 bytes), moves
   the canary to word 128, raises the C ABI minimum to 208 words (ABI version
   5), and updates the idle stack reservation to 384 words (1,536 bytes).

2. **What the image proves.** `qemu-mpu-local-arrays` recurses with local byte
   arrays of 8, 16, 32, 64, 128, 192, and 256 bytes across resets. Each stage
   must fault in `MemManage` with `DACCVIOL`/`MMARVALID` and `MMFAR` inside the
   guard, leave the 128-word sentinel below the guard unchanged, and reset into
   the next size; after 256 bytes it prints `QEMU-MPU-LOCAL-ARRAYS RESULT:
   PASS`.

### Exercise

Add a 384-byte local array stage to `qemu-mpu-local-arrays` on a host test and
explain why a single 384-byte frame may still skip the 512-byte guard depending
on compiler stack adjustment, while the switch-time canary/bounds check remains
the fallback.

## v1.0.0 item 9: Measuring flash, RAM, and stacks honestly

1. **Count the bytes the linker actually placed.** The flat `.bin` size is the
   code-region image: `.vector_table + .text + .rodata + .data`. The `.data`
   bytes are stored in the code region as a load image and copied to RAM before
   `main`, so they count once in flash and once in static RAM. Static RAM is
   `.data + .bss + .uninit` from the ELF; the ELF file size on disk is much
   larger because `debug = true` keeps DWARF sections that never run on the
   target. Keeping these three numbers separate prevents accidental
   double-counting or comparing an ELF file with a 4 MiB region.

2. **Static stack reservations are not stack usage.** Each task stack is a
   fixed static array (4 KiB for most tasks; 256 words for the C demo's
   ephemeral/holder tasks; 208 words minimum for the C minimum-stack task and
   validation stack), aligned to 512 bytes. The first 128 words (512 bytes)
   are the MPU guard, word 128 is the canary, and the rest is the usable stack.
   The runtime's idle stack is 384 words (1,536 bytes total: 128 guard words +
   256-word slice). Adding those arrays gives a configured reservation, not a
   high-water mark. The kernel fills usable stacks with `0xA5A5_A5A5` and
   `task_info`/`tasks` can report how deep each task actually went, but that
   requires a running target.

3. **Never turn static numbers into real-time claims.** Without QEMU or
   hardware execution, there is no measured interrupt latency, context-switch
   cost, timer jitter, CPU share, or stack high-water mark. The docs therefore
   label all image numbers as static host-side measurements, report QEMU as
   **NOT RUN**, and keep nominal virtual-time descriptions clearly separated
   from measurements.

4. **Try it:** from the repository root, run `tools/build.ps1` and check that
   `nano-rx.bin` equals `192 + .text + .rodata + .data` for that build, and that
   static RAM equals `.data + .bss + .uninit`. Then explain why adding a new
   global to `.bss` changes the "free before stack" number but does not change
   the `.bin` size, while adding a string literal changes the `.bin` size.