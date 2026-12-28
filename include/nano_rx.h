/*
 * NANO-RX C ABI (version 5)
 *
 * This header is the public C interface to the NANO-RX Cortex-M preemptive
 * runtime: static task creation/start/exit, sleep/yield, a blocking mutex
 * with priority inheritance and bounded waits, a fixed-capacity message queue
 * with bounded waits and an interrupt-safe send, latched event groups,
 * software timers, and critical-task watchdog registration.
 *
 * Storage and lifetime rules
 * --------------------------
 * NANO-RX has no heap. All objects and task stacks are supplied by the caller
 * in static or otherwise permanently valid storage:
 *
 *   - A task stack passed to nano_rx_task_create() must be writable, at least
 *     NANO_RX_MIN_STACK_WORDS (208) 32-bit words (832 bytes), and aligned to
 *     NANO_RX_STACK_ALIGNMENT (512) bytes. The first 128 words (512 bytes) are
 *     reserved as a no-access MPU guard region below the stack canary; the
 *     scheduler programs the guard for the running task so a downward overflow
 *     faults in MemManage before corrupting memory below the stack. The guard
 *     is large enough to contain a worst-case hardware exception frame (up to
 *     108 bytes including alignment padding) and local arrays up to 256 bytes
 *     plus normal compiler frame overhead, so an interrupt or local-frame
 *     overflow near the bottom of the usable stack faults in the guard. The
 *     canary is at word 128 and the usable stack is words 128..stack_words.
 *     The initial frame is placed at the highest 8-byte-aligned address at or
 *     below the end of the stack, so an odd-word stack leaves its top word
 *     unused while keeping the frame aligned. A very large local frame can
 *     still jump over the 512-byte guard in one stack pointer adjustment and
 *     write below it without touching the guard; the switch-time canary and
 *     stack-pointer checks remain the after-the-fact fallback. The scheduler
 *     takes ownership of the stack forever: it must
 *     remain valid and must not be reused, freed, overlaid, or modified by C
 *     code after nano_rx_task_create() succeeds. A 1024-word (4096-byte) stack
 *     is recommended for application tasks.
 *   - A nano_rx_mutex_t, nano_rx_queue_t, nano_rx_event_t, or nano_rx_timer_t
 *     must be in writable memory and remain valid for the lifetime of the
 *     program. Call the matching _init function before first use, do not
 *     reinitialize an object while it is in use, and do not copy or move it
 *     after initialization.
 *   - Object pointers must be non-NULL and aligned to
 *     NANO_RX_OBJECT_ALIGNMENT (4) bytes. Out-parameter pointers must be
 *     non-NULL and naturally aligned (4 bytes for uint32_t/nano_rx_task_id_t).
 *     All pointer arguments are validated before use; invalid pointers return
 *     NANO_RX_ERR_NULL or NANO_RX_ERR_MISALIGNED. A non-NULL pointer that does
 *     not point to valid, writable storage of the required size/lifetime is a
 *     caller error and is outside the ABI contract.
 *   - Every function validates its arguments and returns a status code. No
 *     Rust panic is allowed to cross into C; valid and invalid calls return a
 *     status instead.
 *
 * Interrupt context and priority levels
 * -------------------------------------
 * Cortex-M interrupts have one of two NANO-RX priority levels:
 *
 *   - Kernel-aware interrupts (priority 0x80 on MPS2 AN386: SysTick, Timer0,
 *     UART0RX, UART0TX) are masked by the kernel's BASEPRI critical sections.
 *     Their handlers may call nano_rx_abi_version(), the non-blocking
 *     nano_rx_queue_send_from_isr(), nano_rx_event_set(),
 *     nano_rx_event_clear(), and nano_rx_watchdog_kick().
 *   - Urgent interrupts (priority 0x40 on MPS2 AN386: Timer1) are never masked
 *     by the kernel, even while it holds a critical section. Urgent handlers
 *     must not call kernel functions; they must not touch kernel state or
 *     print to the console. Only nano_rx_abi_version() may be called from an
 *     urgent handler. Every other function, including
 *     nano_rx_queue_send_from_isr(), returns NANO_RX_ERR_URGENT_CONTEXT
 *     without changing any state.
 *
 * Functions callable from Handler mode:
 *
 *   - nano_rx_abi_version()  (read-only, callable from any context,
 *     including urgent interrupts)
 *   - nano_rx_queue_send_from_isr()  (non-blocking; kernel-aware interrupts
 *     and Thread mode only. Returns NANO_RX_ERR_FULL when the queue is full,
 *     NANO_RX_ERR_URGENT_CONTEXT from an urgent interrupt, and otherwise may
 *     wake a blocked receiver)
 *   - nano_rx_event_set() and nano_rx_event_clear()  (non-blocking; kernel-aware
 *     interrupts and Thread mode only. Return NANO_RX_ERR_URGENT_CONTEXT from
 *     an urgent interrupt)
 *   - nano_rx_watchdog_kick()  (checks in the current task; kernel-aware
 *     interrupts and Thread mode only. Returns NANO_RX_ERR_URGENT_CONTEXT from
 *     an urgent interrupt)
 *
 * All other functions are for Thread mode (boot code or tasks):
 *
 *   - nano_rx_task_create(), nano_rx_start(), nano_rx_task_exit(),
 *     nano_rx_mutex_init(), nano_rx_queue_init(), nano_rx_event_init(),
 *     nano_rx_timer_init(), nano_rx_timer_start_one_shot(),
 *     nano_rx_timer_start_periodic(), nano_rx_timer_stop(),
 *     nano_rx_timer_is_active(), nano_rx_watchdog_register(),
 *     nano_rx_watchdog_unregister(), nano_rx_watchdog_info() return
 *     NANO_RX_ERR_INTERRUPT_CONTEXT from a kernel-aware interrupt handler and
 *     NANO_RX_ERR_URGENT_CONTEXT from an urgent interrupt handler.
 *   - nano_rx_sleep() and nano_rx_yield() return
 *     NANO_RX_ERR_INTERRUPT_CONTEXT from a kernel-aware interrupt handler,
 *     NANO_RX_ERR_URGENT_CONTEXT from an urgent interrupt handler, and
 *     NANO_RX_ERR_INVALID_TASK in Thread mode before nano_rx_start() has
 *     selected the first task (no PendSV is pended in that state).
 *   - nano_rx_mutex_lock()/unlock(), nano_rx_mutex_lock_timeout(),
 *     nano_rx_queue_send()/receive()/send_timeout()/receive_timeout(),
 *     nano_rx_event_wait()/wait_timeout(), and nano_rx_task_exit() return
 *     NANO_RX_ERR_INTERRUPT_CONTEXT from a kernel-aware interrupt handler and
 *     NANO_RX_ERR_URGENT_CONTEXT from an urgent interrupt handler.
 *
 * nano_rx_queue_send() and nano_rx_queue_receive() block the calling task
 * when the queue is full or empty. Their _timeout variants wait at most the
 * given ticks and return NANO_RX_ERR_TIMEOUT. nano_rx_mutex_lock() blocks when
 * the mutex is held; nano_rx_mutex_lock_timeout() bounds that wait.
 * nano_rx_event_wait() blocks until the requested Any/All event bits are set;
 * wait_timeout() bounds that wait. Blocking calls are never allowed in
 * interrupt context.
 *
 * Scheduling rules
 * ----------------
 * Priorities are 0..255; a larger value runs first, equal priorities rotate
 * round-robin, and the built-in idle context runs only when no task is ready.
 * A mutex is non-recursive, can be unlocked only by its owner, and implements
 * priority inheritance while a higher priority task waits for it. A task may
 * hold several distinct mutexes in a nested order (up to four) and inheritance
 * propagates through the ownership chain to the outermost owner. A queue holds
 * NANO_RX_QUEUE_CAPACITY (8) messages and preserves FIFO order.
 */
#ifndef NANO_RX_H
#define NANO_RX_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ------------------------------------------------------------------------- */
/* Compile-time ABI constants                                                */
/* ------------------------------------------------------------------------- */

#define NANO_RX_ABI_VERSION 5u
#define NANO_RX_MAX_TASKS 8u
#define NANO_RX_MIN_STACK_WORDS 208u
#define NANO_RX_STACK_ALIGNMENT 512u
#define NANO_RX_QUEUE_CAPACITY 8u
#define NANO_RX_MUTEX_STORAGE_WORDS 2u
#define NANO_RX_QUEUE_STORAGE_WORDS 13u
#define NANO_RX_EVENT_STORAGE_WORDS 2u
#define NANO_RX_TIMER_STORAGE_WORDS 1u
#define NANO_RX_OBJECT_ALIGNMENT 4u
#define NANO_RX_EVENT_ANY 0u
#define NANO_RX_EVENT_ALL 1u
#define NANO_RX_MAX_WATCHDOG_TASKS 8u

/* ------------------------------------------------------------------------- */
/* Types and status codes                                                    */
/* ------------------------------------------------------------------------- */

/* Status returned by every fallible C ABI function. Zero is success. */
typedef int32_t nano_rx_status_t;

#define NANO_RX_OK ((nano_rx_status_t)0)
/* A required pointer argument was NULL. */
#define NANO_RX_ERR_NULL ((nano_rx_status_t)-1)
/* A pointer argument did not meet its required alignment. */
#define NANO_RX_ERR_MISALIGNED ((nano_rx_status_t)-2)
/* An argument value was out of range or not a valid Thumb entry address. */
#define NANO_RX_ERR_INVALID_ARGUMENT ((nano_rx_status_t)-3)
/* The task table is full, or a non-blocking queue send found a full queue. */
#define NANO_RX_ERR_FULL ((nano_rx_status_t)-4)
/* Reserved for non-blocking queue receives. */
#define NANO_RX_ERR_EMPTY ((nano_rx_status_t)-5)
/* The calling task does not own the mutex. */
#define NANO_RX_ERR_NOT_OWNER ((nano_rx_status_t)-6)
/* The calling task already owns this mutex. */
#define NANO_RX_ERR_RECURSIVE_LOCK ((nano_rx_status_t)-7)
/* The calling task already holds the maximum number of nested mutexes. */
#define NANO_RX_ERR_NESTED_LOCK ((nano_rx_status_t)-8)
/* The operation is not allowed from kernel-aware interrupt context. */
#define NANO_RX_ERR_INTERRUPT_CONTEXT ((nano_rx_status_t)-9)
/* There is no valid running task for the operation. */
#define NANO_RX_ERR_INVALID_TASK ((nano_rx_status_t)-10)
/* nano_rx_start() found no ready task to run. */
#define NANO_RX_ERR_NO_READY_TASK ((nano_rx_status_t)-11)
/* The task stack is too small, misaligned, or its address range is invalid. */
#define NANO_RX_ERR_INVALID_STACK ((nano_rx_status_t)-12)
/* An internal runtime invariant failed; should not occur for valid usage. */
#define NANO_RX_ERR_INTERNAL ((nano_rx_status_t)-13)
/* The operation is not allowed from urgent interrupt context. */
#define NANO_RX_ERR_URGENT_CONTEXT ((nano_rx_status_t)-14)

/* A bounded mutex/queue/event wait reached its timeout without completing. */
#define NANO_RX_ERR_TIMEOUT ((nano_rx_status_t)-15)
/* The current task already has a registered watchdog entry. */
#define NANO_RX_ERR_ALREADY_REGISTERED ((nano_rx_status_t)-16)
/* No watchdog entry is registered for the requested task. */
#define NANO_RX_ERR_NOT_FOUND ((nano_rx_status_t)-17)
/* A software timer handle has not been started or is invalid. */
#define NANO_RX_ERR_INVALID_TIMER ((nano_rx_status_t)-18)
/* A task cannot exit while it still owns a mutex. */
#define NANO_RX_ERR_HOLDS_MUTEX ((nano_rx_status_t)-19)

/* Stable task identifier (registration slot, 0 .. NANO_RX_MAX_TASKS-1). */
typedef uint32_t nano_rx_task_id_t;

/* Task priority: 0 (lowest) .. 255 (highest). */
typedef uint8_t nano_rx_priority_t;

/*
 * Task entry function. `arg` is passed in r0. The function must never return;
 * returning from a task is undefined behavior. It runs on the task's PSP
 * stack in Thread mode.
 */
typedef void (*nano_rx_task_entry_t)(uint32_t arg);

/*
 * Opaque mutex storage. The size and alignment are checked at build time
 * against the Rust Mutex type. Initialize with nano_rx_mutex_init().
 */
typedef struct {
    uint32_t _storage[NANO_RX_MUTEX_STORAGE_WORDS];
} nano_rx_mutex_t;

/*
 * Opaque message-queue storage (8 messages). The size and alignment are
 * checked at build time against the Rust Queue<8> type. Initialize with
 * nano_rx_queue_init().
 */
typedef struct {
    uint32_t _storage[NANO_RX_QUEUE_STORAGE_WORDS];
} nano_rx_queue_t;

/*
 * Opaque latched event-group storage. The size and alignment are checked at
 * build time against the Rust Event type. Initialize with
 * nano_rx_event_init().
 */
typedef struct {
    uint32_t _storage[NANO_RX_EVENT_STORAGE_WORDS];
} nano_rx_event_t;

/*
 * Opaque software-timer handle storage. The size and alignment are checked at
 * build time against the Rust Timer type. Initialize with nano_rx_timer_init()
 * before starting it.
 */
typedef struct {
    uint32_t _storage[NANO_RX_TIMER_STORAGE_WORDS];
} nano_rx_timer_t;

/*
 * Software-timer callback. `timer_id` is the stable timer slot identifier.
 * Callbacks run inside the kernel runtime critical section from the scheduling
 * path: they must be short, must not call any nano_rx_* function, and should
 * only update atomics or urgent-safe state.
 */
typedef void (*nano_rx_timer_callback_t)(uint32_t timer_id);

/* Read-only snapshot of a critical-task watchdog entry. */
typedef struct {
    nano_rx_task_id_t task_id;
    uint32_t timeout_ticks;
    uint32_t last_check_in;
    uint32_t deadline;
} nano_rx_watchdog_info_t;

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(nano_rx_status_t) == 4, "nano_rx_status_t must be 4 bytes");
_Static_assert(sizeof(nano_rx_task_id_t) == 4, "nano_rx_task_id_t must be 4 bytes");
_Static_assert(sizeof(nano_rx_priority_t) == 1, "nano_rx_priority_t must be 1 byte");
_Static_assert(sizeof(nano_rx_task_entry_t) == 4, "nano_rx_task_entry_t must be 4 bytes");
_Static_assert(sizeof(nano_rx_mutex_t) == NANO_RX_MUTEX_STORAGE_WORDS * 4u,
               "nano_rx_mutex_t size mismatch");
_Static_assert(_Alignof(nano_rx_mutex_t) == NANO_RX_OBJECT_ALIGNMENT,
               "nano_rx_mutex_t alignment mismatch");
_Static_assert(sizeof(nano_rx_queue_t) == NANO_RX_QUEUE_STORAGE_WORDS * 4u,
               "nano_rx_queue_t size mismatch");
_Static_assert(_Alignof(nano_rx_queue_t) == NANO_RX_OBJECT_ALIGNMENT,
               "nano_rx_queue_t alignment mismatch");
_Static_assert(sizeof(nano_rx_event_t) == NANO_RX_EVENT_STORAGE_WORDS * 4u,
               "nano_rx_event_t size mismatch");
_Static_assert(_Alignof(nano_rx_event_t) == NANO_RX_OBJECT_ALIGNMENT,
               "nano_rx_event_t alignment mismatch");
_Static_assert(sizeof(nano_rx_timer_t) == NANO_RX_TIMER_STORAGE_WORDS * 4u,
               "nano_rx_timer_t size mismatch");
_Static_assert(_Alignof(nano_rx_timer_t) == NANO_RX_OBJECT_ALIGNMENT,
               "nano_rx_timer_t alignment mismatch");
_Static_assert(sizeof(nano_rx_watchdog_info_t) == 16u,
               "nano_rx_watchdog_info_t size mismatch");
_Static_assert(_Alignof(nano_rx_watchdog_info_t) == 4u,
               "nano_rx_watchdog_info_t alignment mismatch");
#endif

/* ------------------------------------------------------------------------- */
/* Version                                                                   */
/* ------------------------------------------------------------------------- */

/*
 * Returns NANO_RX_ABI_VERSION. Callable from Thread or Handler mode; has no
 * side effects.
 */
uint32_t nano_rx_abi_version(void);

/* ------------------------------------------------------------------------- */
/* Tasks, start, sleep, yield                                                */
/* ------------------------------------------------------------------------- */

/*
 * Creates a preemptive task from a caller-owned static stack.
 *
 * `entry` must be non-NULL and a valid Thumb function address (bit 0 set).
 * `stack` must be non-NULL, 512-byte aligned, and point to at least
 * `stack_words` writable 32-bit words including the 128-word MPU guard; it must
 * remain valid and unused by C forever after success (see the lifetime rules
 * above). `stack_words` must be at least NANO_RX_MIN_STACK_WORDS (208), the
 * byte count must not exceed INT32_MAX, and the byte range must not wrap. Odd
 * word counts are accepted: the top of the stack is rounded down to an 8-byte
 * boundary for the initial frame.
 * `priority` is 0..255 (larger runs first). `arg` is passed to `entry` in r0.
 * `out_id` must be non-NULL and 4-byte aligned; on success it receives the
 * new task's ID.
 *
 * Must be called from Thread mode before nano_rx_start(). Returns
 * NANO_RX_ERR_INTERRUPT_CONTEXT from a kernel-aware interrupt handler,
 * NANO_RX_ERR_URGENT_CONTEXT from an urgent interrupt handler,
 * NANO_RX_ERR_NULL, NANO_RX_ERR_MISALIGNED, NANO_RX_ERR_INVALID_ARGUMENT,
 * NANO_RX_ERR_INVALID_STACK, NANO_RX_ERR_FULL, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_task_create(nano_rx_task_entry_t entry,
                                     void *stack,
                                     uint32_t stack_words,
                                     uint32_t arg,
                                     nano_rx_priority_t priority,
                                     nano_rx_task_id_t *out_id);

/*
 * Starts the highest-priority ready task. On success this function does not
 * return to the caller; execution continues in the first task. It returns
 * only on failure: NANO_RX_ERR_INTERRUPT_CONTEXT if called from a kernel-aware
 * interrupt handler, NANO_RX_ERR_URGENT_CONTEXT if called from an urgent
 * interrupt handler, NANO_RX_ERR_NO_READY_TASK if no task has been created, or
 * NANO_RX_ERR_INTERNAL if the built-in idle stack is invalid.
 *
 * Must be called once from Thread mode after all tasks have been created.
 */
nano_rx_status_t nano_rx_start(void);

/*
 * Puts the calling task to sleep for `ticks` kernel ticks (1 tick = 1 ms on
 * the MPS2 target). `ticks` is clamped by the kernel; zero behaves as yield.
 * Task context only: returns NANO_RX_ERR_INTERRUPT_CONTEXT from a kernel-aware
 * interrupt handler, NANO_RX_ERR_URGENT_CONTEXT from an urgent interrupt
 * handler, returns NANO_RX_ERR_INVALID_TASK before nano_rx_start() has
 * selected a running task (without pending PendSV), otherwise NANO_RX_OK.
 */
nano_rx_status_t nano_rx_sleep(uint32_t ticks);

/*
 * Requests a reschedule so equal-priority ready tasks can rotate. Task
 * context only: returns NANO_RX_ERR_INTERRUPT_CONTEXT from a kernel-aware
 * interrupt handler, NANO_RX_ERR_URGENT_CONTEXT from an urgent interrupt
 * handler, returns NANO_RX_ERR_INVALID_TASK before nano_rx_start() has
 * selected a running task (without pending PendSV), otherwise NANO_RX_OK.
 */
nano_rx_status_t nano_rx_yield(void);

/* ------------------------------------------------------------------------- */
/* Mutex                                                                     */
/* ------------------------------------------------------------------------- */

/*
 * Initializes `mutex` to the unlocked state. Must be called from Thread mode
 * before the mutex is used by any task or interrupt, and must not be called
 * again while the mutex is in use. Returns NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, NANO_RX_ERR_NULL, NANO_RX_ERR_MISALIGNED, or
 * NANO_RX_OK.
 */
nano_rx_status_t nano_rx_mutex_init(nano_rx_mutex_t *mutex);

/*
 * Locks `mutex`, blocking the calling task until it owns the mutex. Task
 * context only. A task may hold up to four distinct mutexes nested; locking
 * the same mutex again returns NANO_RX_ERR_RECURSIVE_LOCK, and exceeding the
 * nesting limit returns NANO_RX_ERR_NESTED_LOCK. Returns NANO_RX_ERR_NULL,
 * NANO_RX_ERR_MISALIGNED, NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, NANO_RX_ERR_RECURSIVE_LOCK,
 * NANO_RX_ERR_NESTED_LOCK, NANO_RX_ERR_INVALID_TASK, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_mutex_lock(nano_rx_mutex_t *mutex);

/*
 * Unlocks `mutex` and hands ownership to the highest-priority waiter, if any.
 * Task context only; only the owning task may unlock. Returns
 * NANO_RX_ERR_NULL, NANO_RX_ERR_MISALIGNED, NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, NANO_RX_ERR_NOT_OWNER, NANO_RX_ERR_INVALID_TASK,
 * or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_mutex_unlock(nano_rx_mutex_t *mutex);

/* ------------------------------------------------------------------------- */
/* Queue                                                                     */
/* ------------------------------------------------------------------------- */

/*
 * Initializes `queue` to the empty state (capacity NANO_RX_QUEUE_CAPACITY).
 * Must be called from Thread mode before the queue is used by any task or
 * interrupt, and must not be called again while the queue is in use. Returns
 * NANO_RX_ERR_INTERRUPT_CONTEXT, NANO_RX_ERR_URGENT_CONTEXT, NANO_RX_ERR_NULL,
 * NANO_RX_ERR_MISALIGNED, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_queue_init(nano_rx_queue_t *queue);

/*
 * Sends `value`, blocking the calling task while the queue is full. Task
 * context only. Returns NANO_RX_ERR_NULL, NANO_RX_ERR_MISALIGNED,
 * NANO_RX_ERR_INTERRUPT_CONTEXT, NANO_RX_ERR_URGENT_CONTEXT,
 * NANO_RX_ERR_INVALID_TASK, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_queue_send(nano_rx_queue_t *queue, uint32_t value);

/*
 * Receives a message, blocking the calling task while the queue is empty. On
 * success writes the message to `*out_value`; on error leaves it unchanged.
 * `out_value` must be non-NULL and 4-byte aligned. Task context only. Returns
 * NANO_RX_ERR_NULL, NANO_RX_ERR_MISALIGNED, NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, NANO_RX_ERR_INVALID_TASK, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_queue_receive(nano_rx_queue_t *queue,
                                       uint32_t *out_value);

/*
 * Non-blocking send that is safe from Thread mode or a kernel-aware interrupt
 * handler. Returns NANO_RX_ERR_NULL, NANO_RX_ERR_MISALIGNED,
 * NANO_RX_ERR_FULL (queue full, no state changed),
 * NANO_RX_ERR_URGENT_CONTEXT (called from an urgent interrupt; no state
 * changed), NANO_RX_ERR_INVALID_TASK, or NANO_RX_OK. On success a blocked
 * receiver is made ready; only PendSV is pended, so an action already recorded
 * by an interrupted task is preserved.
 */
nano_rx_status_t nano_rx_queue_send_from_isr(nano_rx_queue_t *queue,
                                             uint32_t value);

/* ------------------------------------------------------------------------- */
/* Task exit                                                                 */
/* ------------------------------------------------------------------------- */

/*
 * Exits the calling task and releases its scheduler slot for reuse. On
 * success this function never returns. Task context only. Returns
 * NANO_RX_ERR_HOLDS_MUTEX if the task still owns a mutex (unlock all mutexes
 * first), NANO_RX_ERR_INTERRUPT_CONTEXT, NANO_RX_ERR_URGENT_CONTEXT,
 * NANO_RX_ERR_INVALID_TASK before start or in idle, or NANO_RX_ERR_INTERNAL
 * if the runtime unexpectedly returns.
 */
nano_rx_status_t nano_rx_task_exit(void);

/* ------------------------------------------------------------------------- */
/* Bounded mutex and queue waits                                             */
/* ------------------------------------------------------------------------- */

/*
 * Locks `mutex`, waiting at most `ticks` kernel ticks. A zero timeout tries
 * immediately and returns NANO_RX_ERR_TIMEOUT if the mutex is held. On
 * timeout the waiter is removed and any inherited priority is unwound. Task
 * context only. Returns the same pointer/context/ownership errors as
 * nano_rx_mutex_lock(), NANO_RX_ERR_TIMEOUT, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_mutex_lock_timeout(nano_rx_mutex_t *mutex,
                                             uint32_t ticks);

/*
 * Sends `value`, waiting at most `ticks` kernel ticks for queue space.
 * Returns NANO_RX_ERR_TIMEOUT if the queue remains full. Task context only.
 */
nano_rx_status_t nano_rx_queue_send_timeout(nano_rx_queue_t *queue,
                                            uint32_t value,
                                            uint32_t ticks);

/*
 * Receives a message, waiting at most `ticks` kernel ticks. On success writes
 * the message to `*out_value`; on error (including NANO_RX_ERR_TIMEOUT)
 * leaves it unchanged. `out_value` must be non-NULL and 4-byte aligned. Task
 * context only.
 */
nano_rx_status_t nano_rx_queue_receive_timeout(nano_rx_queue_t *queue,
                                               uint32_t *out_value,
                                               uint32_t ticks);

/* ------------------------------------------------------------------------- */
/* Events                                                                    */
/* ------------------------------------------------------------------------- */

/*
 * Initializes `event` with no bits set and no waiters. Thread mode only;
 * must not be called again while the event is in use. Returns NANO_RX_ERR_NULL,
 * NANO_RX_ERR_MISALIGNED, NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_event_init(nano_rx_event_t *event);

/*
 * Sets `mask` event bits (latched) and wakes every waiter whose Any/All
 * condition is satisfied. Non-blocking; safe from Thread mode or a
 * kernel-aware interrupt handler. A zero mask returns
 * NANO_RX_ERR_INVALID_ARGUMENT without changing state. Urgent context returns
 * NANO_RX_ERR_URGENT_CONTEXT without changing state. Returns NANO_RX_ERR_NULL,
 * NANO_RX_ERR_MISALIGNED, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_event_set(nano_rx_event_t *event, uint32_t mask);

/*
 * Clears `mask` event bits. Non-blocking; safe from Thread mode or a
 * kernel-aware interrupt handler. A zero mask returns
 * NANO_RX_ERR_INVALID_ARGUMENT. Urgent context returns
 * NANO_RX_ERR_URGENT_CONTEXT without changing state.
 */
nano_rx_status_t nano_rx_event_clear(nano_rx_event_t *event, uint32_t mask);

/*
 * Waits until `mask` is satisfied under `mode` (NANO_RX_EVENT_ANY or
 * NANO_RX_EVENT_ALL). `out_bits` must be non-NULL and 4-byte aligned; on
 * success it receives the current latched event bits. On error it is left
 * unchanged. Task context only. Returns NANO_RX_ERR_INVALID_ARGUMENT for a
 * zero mask or unknown mode, NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, NANO_RX_ERR_INVALID_TASK, NANO_RX_ERR_NULL,
 * NANO_RX_ERR_MISALIGNED, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_event_wait(nano_rx_event_t *event,
                                    uint32_t mask,
                                    uint32_t mode,
                                    uint32_t *out_bits);

/*
 * Bounded event wait: waits at most `ticks` kernel ticks for `mask` under
 * `mode`. Returns NANO_RX_ERR_TIMEOUT if the condition is not met in time,
 * after removing the waiter. Zero timeout succeeds immediately only if the
 * condition is already met. On success writes the current bits to `*out_bits`;
 * on error leaves it unchanged. Task context only.
 */
nano_rx_status_t nano_rx_event_wait_timeout(nano_rx_event_t *event,
                                            uint32_t mask,
                                            uint32_t mode,
                                            uint32_t ticks,
                                            uint32_t *out_bits);

/* ------------------------------------------------------------------------- */
/* Software timers                                                           */
/* ------------------------------------------------------------------------- */

/*
 * Initializes `timer` as an unbound handle. Thread mode only; must not be
 * called again while the timer is in use. Returns NANO_RX_ERR_NULL,
 * NANO_RX_ERR_MISALIGNED, NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_timer_init(nano_rx_timer_t *timer);

/*
 * Starts or restarts `timer` as a one-shot timer for `ticks` ticks.
 * `callback` must be non-NULL and must obey the callback rules above. A zero
 * period returns NANO_RX_ERR_INVALID_ARGUMENT; an uninitialized or invalid
 * handle returns NANO_RX_ERR_INVALID_TIMER; all timer slots occupied returns
 * NANO_RX_ERR_FULL. Thread mode only. Returns NANO_RX_ERR_NULL,
 * NANO_RX_ERR_MISALIGNED, NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_timer_start_one_shot(nano_rx_timer_t *timer,
                                              uint32_t ticks,
                                              nano_rx_timer_callback_t callback);

/*
 * Starts or restarts `timer` as a periodic timer with period `ticks` ticks.
 * The callback runs on every expiry until stopped or restarted. Thread mode
 * only; errors and validation match nano_rx_timer_start_one_shot().
 */
nano_rx_status_t nano_rx_timer_start_periodic(nano_rx_timer_t *timer,
                                              uint32_t ticks,
                                              nano_rx_timer_callback_t callback);

/*
 * Stops `timer`, leaving its slot bound to the handle so a later start reuses
 * it. Stopping an already inactive bound timer succeeds; an uninitialized
 * handle returns NANO_RX_ERR_INVALID_TIMER. Thread mode only.
 */
nano_rx_status_t nano_rx_timer_stop(nano_rx_timer_t *timer);

/*
 * Writes 1 to `*out_active` if the bound timer is armed and 0 otherwise.
 * `out_active` must be non-NULL and 4-byte aligned. An uninitialized handle
 * returns NANO_RX_ERR_INVALID_TIMER. Thread mode only.
 */
nano_rx_status_t nano_rx_timer_is_active(nano_rx_timer_t *timer,
                                         uint32_t *out_active);

/* ------------------------------------------------------------------------- */
/* Critical-task watchdog                                                    */
/* ------------------------------------------------------------------------- */

/*
 * Registers the calling task with the software watchdog for `timeout_ticks`
 * ticks. The task must call nano_rx_watchdog_kick() before each deadline; on
 * expiry the kernel records a WatchdogTimeout fault, reports it, and resets
 * the system. `timeout_ticks` must be non-zero and within the kernel's
 * wraparound-safe range (NANO_RX_ERR_INVALID_ARGUMENT otherwise). Thread mode
 * only. Returns NANO_RX_ERR_INVALID_ARGUMENT, NANO_RX_ERR_FULL,
 * NANO_RX_ERR_ALREADY_REGISTERED, NANO_RX_ERR_INVALID_TASK,
 * NANO_RX_ERR_INTERRUPT_CONTEXT, NANO_RX_ERR_URGENT_CONTEXT, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_watchdog_register(uint32_t timeout_ticks);

/*
 * Checks in the calling task, restarting its watchdog deadline from the
 * current tick. Safe from Thread mode or a kernel-aware interrupt handler;
 * urgent context returns NANO_RX_ERR_URGENT_CONTEXT. Returns
 * NANO_RX_ERR_NOT_FOUND if the current task has no registered watchdog entry,
 * NANO_RX_ERR_INVALID_TASK before start or in idle, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_watchdog_kick(void);

/*
 * Removes the calling task's watchdog entry. Task exit also removes the
 * entry automatically. Thread mode only. Returns NANO_RX_ERR_NOT_FOUND,
 * NANO_RX_ERR_INVALID_TASK, NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_watchdog_unregister(void);

/*
 * Reads a snapshot of `task_id`'s watchdog entry into `*out_info`.
 * `out_info` must be non-NULL and 4-byte aligned; on error it is left
 * unchanged. Thread mode only. Returns NANO_RX_ERR_NOT_FOUND,
 * NANO_RX_ERR_NULL, NANO_RX_ERR_MISALIGNED, NANO_RX_ERR_INTERRUPT_CONTEXT,
 * NANO_RX_ERR_URGENT_CONTEXT, or NANO_RX_OK.
 */
nano_rx_status_t nano_rx_watchdog_info(nano_rx_task_id_t task_id,
                                       nano_rx_watchdog_info_t *out_info);

#ifdef __cplusplus
}
#endif

#endif /* NANO_RX_H */
