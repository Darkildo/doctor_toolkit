/* Two mods on the same places through bench_hook_share.c. Build twice with
 * -DPROBE=0 (A) and -DPROBE=1 (B). docs/analysis/game-bench.md section 148.4.
 * DOCTOR_BENCH_SHARE=0 asks for nothing: the control. */
#include "bench_hook_share.h"
#include "doctor_sdk.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <windows.h>

DOCTOR_EXPORT_ABI

static const char me = 'A' + PROBE;
static ShareTraceFn trace;

/* Every place is in the frame function 0x0068BBE0 or called from it. The
 * callees take no arguments, some return a flag in AL. */
#define HOOK(place)                                 \
    static const void *next_##place;                \
    static uint32_t on_##place(void) {              \
        trace(place, me);                           \
        return ((uint32_t(*)(void))next_##place)(); \
    }
HOOK(1)
HOOK(2)
HOOK(3)
HOOK(5)
static const void *next_4;
static uint32_t on_4(void) {
    trace(4, me);
    if (PROBE == 0) /* A replaces the function and never goes on */
        return ((uint32_t(*)(void))0x0067E230)();
    return ((uint32_t(*)(void))next_4)();
}

int doctor_mod_init(const DoctorApi *api) {
    if (!api || api->abi != DOCTOR_ABI_VERSION || api->size < DOCTOR_API_SIZE_V1)
        return DOCTOR_ERR_ARGUMENT;
    HMODULE m = GetModuleHandleA("t_share.asi");
    ShareFn share = m ? (ShareFn)(void *)GetProcAddress(m, "bench_share") : NULL;
    trace = m ? (ShareTraceFn)(void *)GetProcAddress(m, "bench_share_trace") : NULL;
    if (!share || !trace)
        return DOCTOR_ERR_STATE;
    const char *on = getenv("DOCTOR_BENCH_SHARE");
    if (!on || strcmp(on, "1"))
        return DOCTOR_OK;
    const char owner[2] = {me, 0};
    static const uint8_t call_1[] = {0xE8, 0xD8, 0x13, 0xD8, 0xFF};
    static const uint8_t jump_2[] = {0x83, 0xEC, 0x0C, 0xA1, 0x40, 0x69, 0x20, 0x01};
    static const uint8_t call_3[] = {0xE8, 0x38, 0xEE, 0x33, 0x00};
    static const uint8_t call_4[] = {0xE8, 0xEF, 0x25, 0xFF, 0xFF};
    static const uint8_t call_5[] = {0xE8, 0x72, 0xC6, 0xF7, 0xFF};
    const ShareRequest wanted[] = {
        {0x0068BBE3, 0, call_1, on_1, PROBE ? 20 : 10, owner, &next_1}, /* A first */
        {0x0040CFC0, 8, jump_2, on_2, PROBE ? 10 : 20, owner, &next_2}, /* B first */
        {0x0068BC33, 0, call_3, on_3, 0, owner, &next_3},               /* by name */
        {0x0068BC3C, 0, call_4, on_4, PROBE ? 20 : 10, owner, &next_4}, /* A stops */
    };
    int r[4];
    for (unsigned i = 0; i < 4; ++i)
        r[i] = share(&wanted[i]);
    /* An exclusive hook of ABI 1 and a shared one: the first wins. */
    const ShareRequest mixed = {0x0068BC49, 0, call_5, on_5, 0, owner, &next_5};
    int exclusive = PROBE ? api->hook_call(0x0068BC49, on_5, &next_5) : share(&mixed);
    /* Refused: twice by one mod, inside a taken place, wrong bytes. */
    const ShareRequest inside = {0x0040CFC3, 5, jump_2 + 3, on_2, 0, owner, &next_2};
    ShareRequest wrong = wanted[0];
    wrong.expected = call_3;
    wrong.owner = "wrong";
    char line[160];
    snprintf(line, sizeof line, "share %c results=%d,%d,%d,%d mixed=%d again=%d inside=%d wrong=%d",
             me, r[0], r[1], r[2], r[3], exclusive, share(&wanted[0]), share(&inside), share(&wrong));
    api->log(line);
    return DOCTOR_OK;
}
