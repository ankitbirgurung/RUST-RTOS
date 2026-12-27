/*
 * NANO-RX C ABI demo tasks for the qemu-capi image.
 *
 * All scheduling, mutex, queue, and interrupt-context operations in this file
 * go through the public C ABI in include/nano_rx.h. The Rust side of the image
 * only performs boot self-tests, timer/NVIC setup, and the final PASS/FAIL
 * report. The Timer0 interrupt handler in Rust calls qemu_capi_timer0_isr()
 * below, which uses nano_rx_queue_send_from_isr() and checks that blocking
 * calls are rejected in kernel-aware interrupt context. The urgent Timer1
 * handler calls qemu_capi_timer1_isr(), which checks that every kernel call
 * except nano_rx_abi_version() returns NANO_RX_ERR_URGENT_CONTEXT.
 */

#include "nano_rx.h"

#include <stddef.h>
#include <stdint.h>

#define STACK_WORDS 1024u
#define QUEUE_EXPECTED_LEN 11u
#define ISR_MESSAGE 0x5Au

/* Rust-side support functions in firmware/src/bin/qemu-capi.rs. */
extern void qemu_capi_pend_timer0(void);
extern void qemu_capi_pend_timer1(void);
_Noreturn void qemu_capi_finish(uint32_t pass);
_Noreturn void qemu_capi_fail(uint32_t stage);

/* Static, 32-byte-aligned task stacks (8-word MPU guard at low end). */
static uint32_t g_stack_high[STACK_WORDS]
    __attribute__((aligned(NANO_RX_STACK_ALIGNMENT)));
static uint32_t g_stack_low[STACK_WORDS]
    __attribute__((aligned(NANO_RX_STACK_ALIGNMENT)));
static uint32_t g_stack_min[NANO_RX_MIN_STACK_WORDS]
    __attribute__((aligned(NANO_RX_STACK_ALIGNMENT)));
static uint32_t g_validation_stack[NANO_RX_MIN_STACK_WORDS]
    __attribute__((aligned(NANO_RX_STACK_ALIGNMENT)));

/* Misalignment probe storage; only ever passed to rejecting pointer checks. */
static uint8_t g_validation_bytes[64]
    __attribute__((aligned(NANO_RX_OBJECT_ALIGNMENT)));

/* C-owned ABI objects, initialized once in qemu_capi_demo_run(). */
static nano_rx_mutex_t g_mutex;
static nano_rx_mutex_t g_mutex2;
static nano_rx_queue_t g_queue;

/* Dummy objects used only to check that init rejects interrupt context. */
static nano_rx_mutex_t g_isr_dummy_mutex;
static nano_rx_queue_t g_isr_dummy_queue;

/* Scenario flags shared between the C tasks and the Timer0 hook. */
static volatile uint32_t g_mutex_ok;
static volatile uint32_t g_yield_ok;
static volatile uint32_t g_min_started;
static volatile uint32_t g_received_len;
static volatile uint32_t g_received[QUEUE_EXPECTED_LEN];
static volatile uint32_t g_isr_phase;
static volatile uint32_t g_isr_full_ok;
static volatile uint32_t g_isr_wake_ok;
static volatile uint32_t g_isr_context_ok;
static volatile uint32_t g_urgent_phase;
static volatile uint32_t g_urgent_ok;

static const uint32_t EXPECTED[QUEUE_EXPECTED_LEN] = {
    10u, 20u, 30u, 40u, 50u, 60u, 70u, 80u, 90u, 100u, ISR_MESSAGE,
};

static void task_high(uint32_t arg);
static void task_low(uint32_t arg);
static void task_min(uint32_t arg);

static void task_should_not_run(uint32_t arg) {
    (void)arg;
    /* Reaching this entry means an invalid task creation was accepted. */
    qemu_capi_fail(0xEEu);
}

/*
 * Runs on the minimum 88-word stack (80 usable words). It only stores one flag and spins; the
 * empty loop has no stack frame, so periodic SysTick/PendSV switches save and
 * restore the full context on the minimum stack without touching the canary.
 */
static void task_min(uint32_t arg) {
    (void)arg;
    g_min_started = 1u;
    for (;;) {
    }
}

static void expect_status(nano_rx_status_t got, nano_rx_status_t want,
                          uint32_t stage) {
    if (got != want) {
        qemu_capi_fail(stage);
    }
}

/*
 * Checks NULL and misaligned pointer rejection for every pointer-taking ABI
 * function, plus invalid stack sizes and an invalid (non-Thumb) entry address.
 */
static void run_pointer_checks(void) {
    nano_rx_task_id_t id = 0u;
    uint32_t value = 0u;
    nano_rx_mutex_t *misaligned_mutex =
        (nano_rx_mutex_t *)(uintptr_t)((uintptr_t)g_validation_bytes + 2u);
    nano_rx_queue_t *misaligned_queue =
        (nano_rx_queue_t *)(uintptr_t)((uintptr_t)g_validation_bytes + 2u);
    uint32_t *misaligned_value =
        (uint32_t *)(uintptr_t)((uintptr_t)g_validation_bytes + 2u);
    nano_rx_task_id_t *misaligned_id =
        (nano_rx_task_id_t *)(uintptr_t)((uintptr_t)g_validation_bytes + 2u);
    void *misaligned_stack = (void *)(uintptr_t)((uintptr_t)g_validation_stack + 4u);
    nano_rx_task_entry_t even_entry =
        (nano_rx_task_entry_t)((uintptr_t)&task_should_not_run & ~(uintptr_t)1u);

    expect_status(nano_rx_task_create(NULL, g_validation_stack,
                                      NANO_RX_MIN_STACK_WORDS, 0u, 0u, &id),
                  NANO_RX_ERR_NULL, 0x101u);
    expect_status(nano_rx_task_create(task_should_not_run, NULL,
                                      NANO_RX_MIN_STACK_WORDS, 0u, 0u, &id),
                  NANO_RX_ERR_NULL, 0x102u);
    expect_status(nano_rx_task_create(task_should_not_run, g_validation_stack,
                                      NANO_RX_MIN_STACK_WORDS, 0u, 0u, NULL),
                  NANO_RX_ERR_NULL, 0x103u);
    expect_status(nano_rx_task_create(task_should_not_run, misaligned_stack,
                                      NANO_RX_MIN_STACK_WORDS, 0u, 0u, &id),
                  NANO_RX_ERR_MISALIGNED, 0x104u);
    expect_status(nano_rx_task_create(task_should_not_run, g_validation_stack,
                                      NANO_RX_MIN_STACK_WORDS, 0u, 0u,
                                      misaligned_id),
                  NANO_RX_ERR_MISALIGNED, 0x105u);
    expect_status(nano_rx_task_create(task_should_not_run, g_validation_stack,
                                      NANO_RX_MIN_STACK_WORDS - 1u, 0u, 0u,
                                      &id),
                  NANO_RX_ERR_INVALID_STACK, 0x106u);
    expect_status(nano_rx_task_create(task_should_not_run, g_validation_stack,
                                      0xFFFFFFFFu, 0u, 0u, &id),
                  NANO_RX_ERR_INVALID_STACK, 0x107u);
    /* Size whose byte count fits in 32 bits but exceeds isize::MAX. */
    expect_status(nano_rx_task_create(task_should_not_run, g_validation_stack,
                                      0x30000000u, 0u, 0u, &id),
                  NANO_RX_ERR_INVALID_STACK, 0x109u);
    expect_status(nano_rx_task_create(even_entry, g_validation_stack,
                                      NANO_RX_MIN_STACK_WORDS, 0u, 0u, &id),
                  NANO_RX_ERR_INVALID_ARGUMENT, 0x108u);

    expect_status(nano_rx_mutex_init(NULL), NANO_RX_ERR_NULL, 0x110u);
    expect_status(nano_rx_mutex_init(misaligned_mutex),
                  NANO_RX_ERR_MISALIGNED, 0x111u);
    expect_status(nano_rx_mutex_lock(NULL), NANO_RX_ERR_NULL, 0x112u);
    expect_status(nano_rx_mutex_lock(misaligned_mutex),
                  NANO_RX_ERR_MISALIGNED, 0x113u);
    expect_status(nano_rx_mutex_unlock(NULL), NANO_RX_ERR_NULL, 0x114u);
    expect_status(nano_rx_mutex_unlock(misaligned_mutex),
                  NANO_RX_ERR_MISALIGNED, 0x115u);

    expect_status(nano_rx_queue_init(NULL), NANO_RX_ERR_NULL, 0x116u);
    expect_status(nano_rx_queue_init(misaligned_queue),
                  NANO_RX_ERR_MISALIGNED, 0x117u);
    expect_status(nano_rx_queue_send(NULL, 1u), NANO_RX_ERR_NULL, 0x118u);
    expect_status(nano_rx_queue_send(misaligned_queue, 1u),
                  NANO_RX_ERR_MISALIGNED, 0x119u);
    expect_status(nano_rx_queue_receive(NULL, &value), NANO_RX_ERR_NULL,
                  0x11Au);
    expect_status(nano_rx_queue_receive(misaligned_queue, &value),
                  NANO_RX_ERR_MISALIGNED, 0x11Bu);
    expect_status(nano_rx_queue_receive(&g_queue, NULL), NANO_RX_ERR_NULL,
                  0x11Cu);
    expect_status(nano_rx_queue_receive(&g_queue, misaligned_value),
                  NANO_RX_ERR_MISALIGNED, 0x11Du);
    expect_status(nano_rx_queue_send_from_isr(NULL, 1u), NANO_RX_ERR_NULL,
                  0x11Eu);
    expect_status(nano_rx_queue_send_from_isr(misaligned_queue, 1u),
                  NANO_RX_ERR_MISALIGNED, 0x11Fu);
}

/*
 * Timer0 interrupt hook. Phase 1 runs while the queue is full: it checks that
 * every task-only operation is rejected with ERR_INTERRUPT_CONTEXT and that a
 * non-blocking send reports ERR_FULL. Phase 2 runs while HIGH is blocked on an
 * empty queue: send_from_isr must enqueue the message and wake HIGH.
 */
void qemu_capi_timer0_isr(void) {
    uint32_t phase = g_isr_phase;
    g_isr_phase = 0u;

    if (phase == 1u) {
        uint32_t value = 0u;
        nano_rx_task_id_t id = 0u;
        uint32_t ok = 1u;

        if (nano_rx_queue_send(&g_queue, 0u) != NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        if (nano_rx_queue_receive(&g_queue, &value) !=
            NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        if (nano_rx_mutex_lock(&g_mutex) != NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        if (nano_rx_mutex_unlock(&g_mutex) != NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        if (nano_rx_sleep(1u) != NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        if (nano_rx_yield() != NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        if (nano_rx_start() != NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        if (nano_rx_task_create(task_should_not_run, g_validation_stack,
                                NANO_RX_MIN_STACK_WORDS, 0u, 0u, &id) !=
            NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        if (nano_rx_mutex_init(&g_isr_dummy_mutex) !=
            NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        if (nano_rx_queue_init(&g_isr_dummy_queue) !=
            NANO_RX_ERR_INTERRUPT_CONTEXT) {
            ok = 0u;
        }
        g_isr_context_ok = ok;

        if (nano_rx_queue_send_from_isr(&g_queue, ISR_MESSAGE) ==
            NANO_RX_ERR_FULL) {
            g_isr_full_ok = 1u;
        }
    } else if (phase == 2u) {
        if (nano_rx_queue_send_from_isr(&g_queue, ISR_MESSAGE) == NANO_RX_OK) {
            g_isr_wake_ok = 1u;
        }
    }
}

/*
 * Urgent Timer1 interrupt hook. Only nano_rx_abi_version() is allowed from an
 * urgent handler; every other ABI function, including
 * nano_rx_queue_send_from_isr(), must report NANO_RX_ERR_URGENT_CONTEXT
 * without touching kernel state.
 */
void qemu_capi_timer1_isr(void) {
    uint32_t phase = g_urgent_phase;
    g_urgent_phase = 0u;
    if (phase != 1u) {
        return;
    }

    uint32_t value = 0u;
    nano_rx_task_id_t id = 0u;
    uint32_t ok = 1u;

    if (nano_rx_abi_version() != NANO_RX_ABI_VERSION) {
        ok = 0u;
    }
    if (nano_rx_queue_send_from_isr(&g_queue, 0u) !=
        NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_queue_send(&g_queue, 0u) != NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_queue_receive(&g_queue, &value) != NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_mutex_lock(&g_mutex) != NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_mutex_unlock(&g_mutex) != NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_sleep(1u) != NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_yield() != NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_start() != NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_task_create(task_should_not_run, g_validation_stack,
                            NANO_RX_MIN_STACK_WORDS, 0u, 0u, &id) !=
        NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_mutex_init(&g_isr_dummy_mutex) != NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    if (nano_rx_queue_init(&g_isr_dummy_queue) != NANO_RX_ERR_URGENT_CONTEXT) {
        ok = 0u;
    }
    g_urgent_ok = ok;
}

static _Noreturn void finish_and_exit(void) {
    if (g_mutex_ok != 1u) {
        qemu_capi_fail(0x300u);
    }
    if (g_yield_ok != 1u) {
        qemu_capi_fail(0x301u);
    }
    if (g_min_started != 1u) {
        qemu_capi_fail(0x324u);
    }
    if (g_received_len != QUEUE_EXPECTED_LEN) {
        qemu_capi_fail(0x302u);
    }
    for (uint32_t i = 0u; i < QUEUE_EXPECTED_LEN; ++i) {
        if (g_received[i] != EXPECTED[i]) {
            qemu_capi_fail(0x303u + i);
        }
    }
    if (g_isr_full_ok != 1u) {
        qemu_capi_fail(0x320u);
    }
    if (g_isr_wake_ok != 1u) {
        qemu_capi_fail(0x321u);
    }
    if (g_isr_context_ok != 1u) {
        qemu_capi_fail(0x322u);
    }
    if (g_isr_phase != 0u) {
        qemu_capi_fail(0x323u);
    }
    if (g_urgent_ok != 1u) {
        qemu_capi_fail(0x330u);
    }
    if (g_urgent_phase != 0u) {
        qemu_capi_fail(0x331u);
    }
    qemu_capi_finish(1u);
}

/*
 * HIGH (priority 3): sleeps, blocks on the mutex until LOW releases it, yields,
 * then receives all 11 queue messages. It sleeps 3 ticks after the first
 * message so LOW can fill the 8-entry queue and trigger the Timer0 checks.
 */
static void task_high(uint32_t arg) {
    (void)arg;

    expect_status(nano_rx_sleep(2u), NANO_RX_OK, 0x400u);
    expect_status(nano_rx_mutex_lock(&g_mutex), NANO_RX_OK, 0x401u);
    expect_status(nano_rx_mutex_unlock(&g_mutex), NANO_RX_OK, 0x402u);
    g_mutex_ok = 1u;
    expect_status(nano_rx_yield(), NANO_RX_OK, 0x403u);
    g_yield_ok = 1u;

    for (uint32_t i = 0u; i < QUEUE_EXPECTED_LEN; ++i) {
        uint32_t value = 0u;
        expect_status(nano_rx_queue_receive(&g_queue, &value), NANO_RX_OK,
                      0x404u);
        g_received[i] = value;
        g_received_len = i + 1u;
        if (i == 0u) {
            expect_status(nano_rx_sleep(3u), NANO_RX_OK, 0x405u);
        }
    }

    finish_and_exit();
}

/*
 * LOW (priority 1): locks the mutex, checks recursive locking is rejected,
 * nests a second mutex lock, holds both across a sleep so HIGH blocks, unlocks
 * the inner then outer mutex, then drives the queue and Timer0 phases before
 * sleeping forever.
 */
static void task_low(uint32_t arg) {
    (void)arg;

    expect_status(nano_rx_mutex_lock(&g_mutex), NANO_RX_OK, 0x500u);
    expect_status(nano_rx_mutex_lock(&g_mutex), NANO_RX_ERR_RECURSIVE_LOCK,
                  0x501u);
    expect_status(nano_rx_mutex_lock(&g_mutex2), NANO_RX_OK, 0x502u);
    expect_status(nano_rx_mutex_unlock(&g_mutex2), NANO_RX_OK, 0x503u);
    expect_status(nano_rx_mutex_lock(&g_mutex2), NANO_RX_OK, 0x510u);
    expect_status(nano_rx_sleep(4u), NANO_RX_OK, 0x504u);
    expect_status(nano_rx_mutex_unlock(&g_mutex2), NANO_RX_OK, 0x511u);
    expect_status(nano_rx_mutex_unlock(&g_mutex), NANO_RX_OK, 0x505u);
    expect_status(nano_rx_mutex_unlock(&g_mutex), NANO_RX_ERR_NOT_OWNER,
                  0x506u);

    expect_status(nano_rx_queue_send(&g_queue, 10u), NANO_RX_OK, 0x507u);
    for (uint32_t value = 20u; value <= 90u; value += 10u) {
        expect_status(nano_rx_queue_send(&g_queue, value), NANO_RX_OK,
                      0x508u);
    }

    /* Queue is full: arm the ISR full-queue and interrupt-context checks. */
    g_isr_phase = 1u;
    qemu_capi_pend_timer0();

    /* Urgent Timer1 must reject every kernel call except ABI version. */
    g_urgent_phase = 1u;
    qemu_capi_pend_timer1();
    for (uint32_t spins = 0u; g_urgent_phase != 0u && spins < 1000000u;
         ++spins) {
        __asm__ volatile("nop");
    }
    if (g_urgent_phase != 0u) {
        qemu_capi_fail(0x332u);
    }

    /* This blocking send completes once HIGH wakes and drains the queue. */
    expect_status(nano_rx_queue_send(&g_queue, 100u), NANO_RX_OK, 0x509u);

    /* HIGH is now blocked receiving on the empty queue; wake it from Timer0. */
    g_isr_phase = 2u;
    qemu_capi_pend_timer0();

    for (;;) {
        expect_status(nano_rx_sleep(1000u), NANO_RX_OK, 0x50Au);
    }
}

_Noreturn void qemu_capi_demo_run(void) {
    expect_status((nano_rx_status_t)(nano_rx_abi_version() == NANO_RX_ABI_VERSION
                                         ? NANO_RX_OK
                                         : NANO_RX_ERR_INTERNAL),
                  NANO_RX_OK, 0x01u);

    expect_status(nano_rx_mutex_init(&g_mutex), NANO_RX_OK, 0x02u);
    expect_status(nano_rx_mutex_init(&g_mutex2), NANO_RX_OK, 0x03u);
    expect_status(nano_rx_queue_init(&g_queue), NANO_RX_OK, 0x04u);

    run_pointer_checks();

    /* Start must report the empty task table rather than panicking. */
    expect_status(nano_rx_start(), NANO_RX_ERR_NO_READY_TASK, 0x05u);

    /*
     * Before start there is no running task. Yield and sleep must be rejected
     * without pending PendSV (which previously faulted on a missing task
     * stack), both before any task exists and after tasks are created.
     */
    expect_status(nano_rx_yield(), NANO_RX_ERR_INVALID_TASK, 0x0Au);
    expect_status(nano_rx_sleep(1u), NANO_RX_ERR_INVALID_TASK, 0x0Bu);

    nano_rx_task_id_t low_id = 0u;
    nano_rx_task_id_t high_id = 0u;
    nano_rx_task_id_t min_id = 0u;
    expect_status(nano_rx_task_create(task_low, g_stack_low, STACK_WORDS, 0x10u,
                                      1u, &low_id),
                  NANO_RX_OK, 0x06u);
    expect_status(nano_rx_task_create(task_high, g_stack_high, STACK_WORDS,
                                      0x20u, 3u, &high_id),
                  NANO_RX_OK, 0x07u);
    expect_status(nano_rx_task_create(task_min, g_stack_min,
                                      NANO_RX_MIN_STACK_WORDS, 0x30u, 0u,
                                      &min_id),
                  NANO_RX_OK, 0x0Eu);
    if (low_id >= NANO_RX_MAX_TASKS || high_id >= NANO_RX_MAX_TASKS ||
        min_id >= NANO_RX_MAX_TASKS || low_id == high_id ||
        low_id == min_id || high_id == min_id) {
        qemu_capi_fail(0x08u);
    }

    expect_status(nano_rx_yield(), NANO_RX_ERR_INVALID_TASK, 0x0Cu);
    expect_status(nano_rx_sleep(1u), NANO_RX_ERR_INVALID_TASK, 0x0Du);

    /* On success nano_rx_start never returns; any return is a failure. */
    (void)nano_rx_start();
    qemu_capi_fail(0x09u);
}
