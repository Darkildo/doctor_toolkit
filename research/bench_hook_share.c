/* t_share.asi: one owner of a place for every mod that wants it.
 * See bench_hook_share.h and docs/analysis/game-bench.md section 148.4.
 *
 * The place is taken from the platform once, by hook_call or hook_jump, so
 * an exclusive hook still excludes. It leads to a stub `jmp [first]`. Every
 * mod gets a stub `jmp [next]` of its own. Adding a mod writes the slot of
 * the new link first and then one aligned word before it: the code of the
 * game changes only for the first mod, and the chain is whole at any time.
 */
#include "bench_hook_share.h"
#include "doctor_sdk.h"
#include <stdio.h>
#include <string.h>
#include <windows.h>

DOCTOR_EXPORT_ABI

enum { PLACES = 16, LINKS = 8, STUB = 8 };

typedef struct {
    const void *target;
    const void *next; /* the slot the stub of this link jumps through */
    int32_t order;
    char owner[32];
} Link;
typedef struct {
    uint32_t address, len, count;
    uint8_t bytes[16];
    const void *first;    /* the slot of the place */
    const void *original; /* what the platform gave: the old callee or a trampoline */
    Link *chain[LINKS];   /* in the order they run */
    Link links[LINKS];
} Place;

static const DoctorApi *sdk;
static Place places[PLACES];
static unsigned used;
static uint8_t *stubs;
static unsigned stub_count;

static const DoctorApi *platform(void) {
    if (!sdk) {
        HMODULE m = GetModuleHandleA("doctor_platform.asi");
        const DoctorApi *(*get)(void) =
            m ? (const DoctorApi *(*)(void))(void *)GetProcAddress(m, "doctor_platform_api") : NULL;
        sdk = get ? get() : NULL;
    }
    return sdk;
}

static const void *stub(const void **slot) {
    if (!stubs)
        stubs = VirtualAlloc(NULL, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
    if (!stubs || (stub_count + 1) * STUB > 4096)
        return NULL;
    uint8_t *code = stubs + stub_count++ * STUB;
    code[0] = 0xFF; /* jmp dword ptr [slot]: keeps every register */
    code[1] = 0x25;
    memcpy(code + 2, &slot, 4);
    FlushInstructionCache(GetCurrentProcess(), code, STUB);
    return code;
}

static int runs_before(const Link *a, const Link *b) {
    return a->order != b->order ? a->order < b->order : strcmp(a->owner, b->owner) < 0;
}

DOCTOR_EXPORT int bench_share(const ShareRequest *r) {
    if (!platform() || !r || !r->expected || !r->target || !r->next || !r->owner ||
        !*r->owner || strlen(r->owner) >= sizeof places->links->owner ||
        (r->len && (r->len < 5 || r->len > 16)))
        return DOCTOR_ERR_ARGUMENT;
    uint32_t bytes = r->len ? r->len : 5;
    Place *p = NULL;
    for (unsigned i = 0; i < used; ++i)
        if (places[i].address == r->address)
            p = &places[i];
    if (p) {
        /* The bytes in the game are ours now: compare with the ones kept. */
        if (p->len != r->len || memcmp(p->bytes, r->expected, bytes))
            return DOCTOR_ERR_TAKEN;
        if (p->count == LINKS)
            return DOCTOR_ERR_FULL;
        for (unsigned i = 0; i < p->count; ++i)
            if (!strcmp(p->links[i].owner, r->owner))
                return DOCTOR_ERR_TAKEN;
    } else {
        int free = sdk->hook_check(r->address, bytes);
        if (free != DOCTOR_OK)
            return free;
        if (memcmp((const void *)(uintptr_t)r->address, r->expected, bytes))
            return DOCTOR_ERR_TAKEN; /* somebody patched it past the platform */
        if (used == PLACES)
            return DOCTOR_ERR_FULL;
        p = &places[used];
        memcpy(p->bytes, r->expected, bytes);
    }
    Link *link = &p->links[p->count];
    link->target = r->target;
    link->order = r->order;
    strcpy(link->owner, r->owner);
    const void *next = stub(&link->next);
    if (!next)
        return DOCTOR_ERR_FULL;
    if (!p->count) {
        const void *entry = stub(&p->first);
        if (!entry)
            return DOCTOR_ERR_FULL;
        p->first = link->target;
        *r->next = next;
        int result = r->len ? sdk->hook_jump(r->address, r->len, entry, &p->original)
                            : sdk->hook_call(r->address, entry, &p->original);
        if (result != DOCTOR_OK)
            return result;
        link->next = p->original;
        p->address = r->address;
        p->len = r->len;
        p->chain[0] = link;
        p->count = 1;
        ++used;
        return DOCTOR_OK;
    }
    unsigned at = 0;
    while (at < p->count && !runs_before(link, p->chain[at]))
        ++at;
    link->next = at < p->count ? p->chain[at]->target : p->original;
    *r->next = next;
    *(const void *volatile *)(at ? &p->chain[at - 1]->next : &p->first) = link->target;
    memmove(&p->chain[at + 1], &p->chain[at], (p->count - at) * sizeof *p->chain);
    p->chain[at] = link;
    ++p->count;
    return DOCTOR_OK;
}

/* --- the report --- */
static char now[8][16];
static struct {
    char text[16];
    unsigned frames;
} seen[8][4];

DOCTOR_EXPORT void bench_share_trace(unsigned place, char owner) {
    size_t n = place < 8 ? strlen(now[place]) : 15;
    if (n < 15)
        now[place][n] = owner;
}

static void tick(void *user, uint32_t mode) {
    static unsigned ticks;
    (void)user;
    (void)mode;
    if (++ticks > 60)
        return;
    for (unsigned p = 0; p < 8; ++p) {
        for (unsigned i = 0; *now[p] && i < 4; ++i)
            if (!seen[p][i].frames || !strcmp(seen[p][i].text, now[p])) {
                strcpy(seen[p][i].text, now[p]);
                ++seen[p][i].frames;
                break;
            }
        memset(now[p], 0, sizeof now[p]);
        for (unsigned i = 0; ticks == 60 && i < 4 && seen[p][i].frames; ++i) {
            char line[96];
            snprintf(line, sizeof line, "share place=%u ran=%s frames=%u", p,
                     seen[p][i].text, seen[p][i].frames);
            sdk->log(line);
        }
    }
    if (ticks == 60)
        sdk->log("share ticks=60");
}

int doctor_mod_init(const DoctorApi *api) {
    if (!api || api->abi != DOCTOR_ABI_VERSION || api->size < sizeof *api)
        return DOCTOR_ERR_ARGUMENT;
    sdk = api;
    return api->tick_listen(tick, NULL) > 0 ? DOCTOR_OK : DOCTOR_ERR_ENGINE;
}
