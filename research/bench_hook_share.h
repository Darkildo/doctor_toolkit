/* A prototype of shared hooks for native mods, not a part of the SDK.
 * docs/analysis/game-bench.md section 148.4. The module t_share.asi
 * (bench_hook_share.c) exports one function, the two test mods look it up. */
#ifndef BENCH_HOOK_SHARE_H
#define BENCH_HOOK_SHARE_H
#include <stdint.h>

typedef struct {
    uint32_t address;
    uint32_t len;            /* 0: the call at address. 5..16: jump, as hook_jump */
    const uint8_t *expected; /* the bytes of the unpatched game: 5 or len */
    const void *target;      /* the function of the mod */
    int32_t order;           /* a lower one runs earlier */
    const char *owner;       /* id of the mod: decides between equal orders */
    const void **next;       /* what the function must call to go on. It never
                                changes, also when mods come later */
} ShareRequest;
typedef int (*ShareFn)(const ShareRequest *);
/* Notes that a function of `owner` ran, for the report on tick 60. */
typedef void (*ShareTraceFn)(unsigned place, char owner);
#endif
