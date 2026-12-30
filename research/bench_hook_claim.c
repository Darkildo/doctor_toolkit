/* Two mods using the same SDK hook. See docs/analysis/game-bench.md §115.
 * Build twice with PROBE set to 'A' and 'B'. Both copies listen to the
 * same message. Set DOCTOR_BENCH_CLAIM=1 for both to request its call. */
#include "doctor_sdk.h"
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

DOCTOR_EXPORT_ABI

/* First call in 0x0068BBE0, before the input poll. Its callee takes no
 * arguments and sends iMsgSystemTick. The caller ignores the result. */
#define CALL 0x0068BBE3u
#define SEND_TICK 0x0040CFC0u

static const DoctorApi *sdk;
static const void *original;
static unsigned calls, messages, ticks;

static void send_tick(void) {
    ++calls;
    ((void (*)(void))original)();
}

static void message(void *user, uint32_t msg, uint32_t word) {
    (void)user;
    (void)msg;
    (void)word;
    ++messages;
}

static void tick(void *user, uint32_t mode) {
    (void)user;
    (void)mode;
    if (++ticks == 30) {
        char line[128];
        snprintf(line, sizeof line, "probe %c ticks=%u calls=%u messages=%u",
                 PROBE, ticks, calls, messages);
        sdk->log(line);
    }
}

int doctor_mod_init(const DoctorApi *api) {
    if (api->abi != DOCTOR_ABI_VERSION ||
        api->size < offsetof(DoctorApi, tick_listen) + sizeof api->tick_listen)
        return DOCTOR_ERR_ARGUMENT;
    sdk = api;
    if (api->subscribe(api->hash("iMsgSystemTick"), DOCTOR_PRIORITY_DEFAULT,
                       message, NULL) <= 0 ||
        api->tick_listen(tick, NULL) <= 0)
        return DOCTOR_ERR_ENGINE;

    const char *enabled = getenv("DOCTOR_BENCH_CLAIM");
    int before = api->hook_check(CALL, 5);
    char line[192];
    if (enabled && strcmp(enabled, "1") == 0) {
        /* Only the second mod should see TAKEN. Ask anyway to check
         * enforcement in hook_call itself. Do not touch foreign code. */
        const unsigned char expected[] = {0xe8, 0xd8, 0x13, 0xd8, 0xff};
        if (before == DOCTOR_OK && memcmp((const void *)CALL, expected, 5))
            return DOCTOR_ERR_ENGINE;
        int result = api->hook_call(CALL, send_tick, &original);
        snprintf(line, sizeof line, "probe %c before=%d result=%d original=%08x",
                 PROBE, before, result, (unsigned)(uintptr_t)original);
        api->log(line);
        if (result == DOCTOR_OK && (uintptr_t)original != SEND_TICK)
            return DOCTOR_ERR_ENGINE;
    }
    snprintf(line, sizeof line,
             "probe %c before=%d last=%d next=%d live=%d crash=%d render=%d platform=%d",
             PROBE, before, api->hook_check(CALL + 4, 1), api->hook_check(CALL + 5, 1),
             api->hook_check(0x00408A00, 5), api->hook_check(0x00408A11, 6),
             api->hook_check(0x00826BF5, 6), api->hook_check(0x0068BC15, 5));
    api->log(line);
    return DOCTOR_OK;
}
