/* Research only, PC 1.0.789.0: an NPC throws a ThrowableItem at a point
 * (docs/analysis/game-bench.md §150). Commands come as lines of the file
 * scripts/throw.cmd, which the module deletes after reading:
 *
 *   D npc guid x y z   create the item and launch it from the right hand
 *   I npc guid x y z   the same, but the item goes through the inventory first;
 *                      the gun stays in the hand
 *   F npc guid x y z   put it into the hand and fire it at once
 *   A npc guid x y z   put it into the hand and play the throw clip
 *                      proj_1h_std_throw_upperbody, whose event "item throw" fires it
 *   T npc guid x y z   as F, but the gun is back in the hand in the same frame
 *   G npc guid x y z   as T, but the NPC aims at its own target (+0x24C4)
 *   S npc guid x y z   play the clip with the gun in the hand, throw as T on
 *                      frame SWING of the clip, before its own event
 *   H npc count gap damage bone who   hit the NPC as a bullet does, count
 *                      times, gap frames apart (reactions, §150.2). bone: where
 *                      the NPC keeps the bone number, 678 is the chest; without
 *                      the right number the damage counts, but no clip plays.
 *                      who: address of the shooter, 0 is the player; the crew
 *                      takes no damage from the player
 *
 * In the bench F, T and G reached the target, S threw but hit an obstacle.
 * T and G are the ones to copy into a mod. D and I lost the item after a frame,
 * and A crashed the game: a shooting NPC must not hold a throwable (0x0076C515).
 *
 * npc: address of the object, guid: 32 hex digits as in the exported JSON.
 *
 * i686-w64-mingw32-gcc -shared -O1 -static-libgcc -Icrates/doctor-toolkit-sdk/include \
 *     research/bench_throw.c -o throw.asi
 */
#include "doctor_sdk.h"
#include <math.h>
#include <stdio.h>
#include <string.h>
#include <windows.h>

DOCTOR_EXPORT_ABI

#define THISCALL __attribute__((thiscall))
#define U32(p, o) (*(volatile uint32_t *)((char *)(p) + (o)))
#define F32(p, o) (*(volatile float *)((char *)(p) + (o)))
#define VT(p, o) (*(void **)(*(char **)(p) + (o)))
#define NPC_VT 0x00D626D8u
#define THROWABLE_VT 0x00D61640u
#define SWING 9 /* frames at 20 a second; the event of the clip is at 0.53 s */
#define HANDLE(h) ((h) > 0x48 ? (void *)((h) - 0x48) : NULL)

typedef struct { float x, y, z, w; } Vec;

static const DoctorApi *sdk;
static unsigned frame;

/* the one throw in progress */
static char *npc, *item, *gun;
static unsigned started, thrown;
static float aim[3];
static int flagged;
static char command[MAX_PATH + 32];

static void say(const char *text) { sdk->log(text); }

static void *make_item(void *who, const uint8_t guid[16]) {
    return ((void *(THISCALL *)(void *, const uint8_t *))0x00800800)(who, guid);
}

static void hand(void *who, Vec *at) {
    float m[16] __attribute__((aligned(16)));
    ((void(THISCALL *)(void *, float *, const void *, int))VT(who, 0x90))(
        who, m, (char *)who + 0x710, 1);
    at->x = m[12]; at->y = m[13]; at->z = m[14]; at->w = 0;
}

static void set_aim(int on) {
    if (on) {
        F32(npc, 0x8F0) = aim[0]; F32(npc, 0x8F4) = aim[1]; F32(npc, 0x8F8) = aim[2];
        U32(npc, 0x8E0) |= 1u << 25;
        U32(npc, 0x1F58) |= 1u << 22; /* keep NPC::Fire from aiming by itself */
    } else {
        U32(npc, 0x8E0) &= ~(1u << 25);
        U32(npc, 0x1F58) &= ~(1u << 22);
    }
    flagged = on;
}

static void take(void *it) {
    ((char(THISCALL *)(void *, void *))VT(npc, 0x248))(npc, it);
    ((void(THISCALL *)(void *, void *))VT(npc, 0x24C))(npc, it);
}

static void report(const char *what) {
    char line[256];
    snprintf(line, sizeof line,
             "THROW %u %s npc %p item %p flags %04x owner %08x held %08x pos %.2f %.2f %.2f",
             frame, what, npc, item, (unsigned)*(volatile uint16_t *)(item + 0x39E),
             (unsigned)U32(item, 0x2D4), (unsigned)U32(npc, 0x74C), F32(item, 0x100),
             F32(item, 0x104), F32(item, 0x108));

    say(line);
}

/* the hits and the watch of the one who is hit */
static char *victim;
static unsigned hits, gap, next_hit, watch_end;
static float damage;
static unsigned bone;
static char *shooter;

static void link(uint32_t *node, char *object) {
    uint32_t *handle = (uint32_t *)(object + 0x48);
    node[0] = (uint32_t)(uintptr_t)handle;
    node[1] = handle[1];
    handle[1] = (uint32_t)(uintptr_t)node;
}

static void unlink_node(uint32_t *node) {
    if (!node[0]) return;
    uint32_t *at = (uint32_t *)(uintptr_t)node[0] + 1;
    while (*at && *at != (uint32_t)(uintptr_t)node) at = (uint32_t *)(uintptr_t)*at + 1;
    if (*at) *at = node[1];
    node[0] = 0;
}

static void hit(void) {
    uint32_t info[24] __attribute__((aligned(16))) = {0};
    char *player = *(char **)(*(uintptr_t *)(*(uintptr_t *)0x012233A0 + 4));
    ((void *(THISCALL *)(void *))0x0084DD20)(info);
    if (!player) return say("HIT no player");
    if (shooter && U32(shooter, 0) != NPC_VT) return say("HIT the shooter is gone");
    link(info + 3, shooter ? shooter : player - 0x1F30); /* +0xC: who hits */
    F32(info, 0x14) = F32(victim, 0x100);
    F32(info, 0x18) = F32(victim, 0x104) + 1.2f;
    F32(info, 0x1C) = F32(victim, 0x108);
    F32(info, 0x20) = 1;
    F32(info, 0x2C) = damage;
    info[0x30 / 4] = 2; /* a bullet */
    if (shooter && U32(shooter, 0x74C) > 0x48) link(info + 1, HANDLE(U32(shooter, 0x74C)));
    info[0x34 / 4] = 3; /* weapon group 1..5, as 0x00854750 sets it */
    info[0x38 / 4] = 3;
    info[0x3C / 4] = U32(victim, bone) >> 2; /* the pain clip depends on it */
    info[0x40 / 4] = *(uint32_t *)0x01205224;
    /* the filter of the damage component: 2 refuses, 1 keeps the health */
    char *part = *(char **)(victim + 0x5F4), *states = *(char **)(victim + 0x3B0);
    unsigned pass = ((unsigned(THISCALL *)(void *, void *))0x009AFA10)(part, info);
    unsigned twitch = ((unsigned char(THISCALL *)(void *, void *))0x00736B20)(victim, info);
    unsigned takes = states ? ((unsigned(THISCALL *)(void *))0x004ABD90)(states) : 0;
    char line[200];
    snprintf(line, sizeof line,
             "HIT filter %u kinds %x group %u twitch %u events %x +1B94 %08x family %08x from %08x",
             pass, (unsigned)U32(part, 0x4C), (unsigned)U32(part, 0x50), twitch, takes,
             (unsigned)U32(victim, 0x1B94), (unsigned)U32(victim, 0x1ED4),
             shooter ? (unsigned)U32(shooter, 0x1ED4) : 0);
    say(line);
    ((void (*)(void *, void *, void *, int))0x00408BB0)((void *)0x0112DD94, victim + 0x3C, info, 0);
    unlink_node(info + 3);
    unlink_node(info + 1);
}

/* one line for every change of the pose, the flags or the clip */
static void watch(void) {
    static uint32_t old[4];
    char *actor = *(char **)(victim + 0x218), *body = *(char **)(victim + 0x5F4);
    uint32_t now[4] = {*(unsigned char *)(victim + 0x1B8C), U32(victim, 0x8E0) & 0x00800442u,
                       actor ? U32(actor, 0x18) : 0, body ? U32(body, 0x10) : 0};
    if (!memcmp(now, old, sizeof now)) return;
    memcpy(old, now, sizeof now);
    char line[160];
    snprintf(line, sizeof line, "HIT %u npc %p pose %u flags %08x clip %08x time %.2f health %.0f", frame,
             victim, (unsigned)now[0], (unsigned)now[1], (unsigned)now[2],
             actor ? F32(actor, 0x24) : 0, body ? F32(body, 0x10) : 0);
    say(line);
}

static void launch(void) {
    take(item);
    report("taken");
    ((void(THISCALL *)(void *))VT(npc, 0x264))(npc);
    report("fired");
    if (flagged) set_aim(0);
    if (gun) {
        ((void(THISCALL *)(void *, void *))VT(npc, 0x24C))(npc, gun);
        say(U32(npc, 0x74C) == (uint32_t)(uintptr_t)gun + 0x48 ? "THROW gun back at once"
                                                               : "THROW gun refused");
    }
}

static int swing;

static void run(const char *line) {
    char kind, text[40];
    unsigned address, count, frames, who_hits;
    if (sscanf(line, " H %x %u %u %f %x %x", &address, &count, &frames, &damage, &bone, &who_hits) == 6) {
        if (U32((uintptr_t)address, 0) != NPC_VT) return say("HIT not an NPC");
        victim = (char *)(uintptr_t)address;
        shooter = (char *)(uintptr_t)who_hits;
        hits = count; gap = frames; next_hit = frame + 3; watch_end = frame + 120;
        return;
    }
    uint8_t guid[16];
    if (sscanf(line, " %c %x %32s %f %f %f", &kind, &address, text, aim, aim + 1, aim + 2) != 6)
        return say("THROW bad command");
    for (int i = 0; i < 16; ++i) {
        unsigned b;
        if (sscanf(text + 2 * i, "%2x", &b) != 1) return say("THROW bad guid");
        guid[i] = (uint8_t)b;
    }
    char *who = (char *)(uintptr_t)address;
    if (U32(who, 0) != NPC_VT) return say("THROW not an NPC");
    npc = who;
    item = make_item(who, guid);
    if (!item || U32(item, 0) != THROWABLE_VT) { item = NULL; return say("THROW no item"); }
    gun = HANDLE(U32(npc, 0x74C));
    started = frame; thrown = 0;
    if (kind == 'D' || kind == 'I') {
        Vec at __attribute__((aligned(16))), v __attribute__((aligned(16))) = {0};
        if (kind == 'I')
            ((char(THISCALL *)(void *, void *))VT(npc, 0x248))(npc, item);
        ((void(THISCALL *)(void *, void *))VT(item, 0x160))(item, npc); /* owner */
        hand(npc, &at);
        float to[3] = {aim[0] - at.x, aim[1] - at.y, aim[2] - at.z};
        /* start velocity for a horizontal speed, ThrowableItem 4 */
        ((void (*)(const float *, Vec *, float))0x0084F820)(to, &v, F32(item, 0x2F0));
        char s[160];
        snprintf(s, sizeof s, "THROW %u from %.2f %.2f %.2f v %.2f %.2f %.2f", frame, at.x, at.y,
                 at.z, v.x, v.y, v.z);
        say(s);
        char ok = ((char(THISCALL *)(void *, const Vec *, const Vec *, int))VT(item, 0x198))(
            item, &at, &v, 1);
        report(ok ? "direct" : "refused");
        if (!ok) item = NULL;
        return;
    }
    if (kind == 'T' || kind == 'G') {
        if (kind == 'T') set_aim(1);
        launch();
        return;
    }
    if (kind != 'S') {
        take(item);
        report("taken");
    }
    if (kind == 'F') {
        set_aim(1);
        ((void(THISCALL *)(void *))VT(npc, 0x264))(npc);
        report("fired");
        return;
    }
    if (kind == 'A') set_aim(1);
    /* the player's throw state: upper body overlay from the spine bone (0x007DEF50) */
    ((void(THISCALL *)(void *, int, float))0x00460340)(npc, 0, 1.0f);
    char ok = ((char(THISCALL *)(void *, uint32_t, int, int, int, int, int, int))0x0045F0C0)(
        npc, 0x834CA389, 0, (int)(U32(npc, 0x6E8) >> 2), 1, 0, 0, 1);
    say(ok ? "THROW clip started" : "THROW clip refused");
    swing = kind == 'S';
}

/* The game calls with a stack aligned to 4; its vectors and matrices need 16. */
__attribute__((force_align_arg_pointer))
static void tick(void *user, uint32_t mode) {
    (void)user; (void)mode;
    if (++frame == 100) say("THROW ticks");
    if (victim) {
        if (U32(victim, 0) != NPC_VT || frame > watch_end) victim = NULL;
        else {
            watch();
            if (hits && frame >= next_hit) {
                say("HIT sent");
                hit();
                --hits; next_hit = frame + gap;
            }
        }
    }
    if (swing && frame - started >= SWING) {
        swing = 0;
        if (U32(npc, 0) == NPC_VT && U32(item, 0) == THROWABLE_VT) {
            set_aim(1);
            launch();
        }
    }
    if (item) {
        unsigned age = frame - started;
        int flying = *(volatile uint16_t *)(item + 0x39E) & 2;
        if (U32(item, 0) != THROWABLE_VT) {
            say("THROW item gone");
            item = NULL;
        } else {
            if (flying && !thrown) { thrown = frame; report("released"); }
            else if (age % 2 == 0 || (*(volatile uint16_t *)(item + 0x39E) & 1)) report("track");
            if (*(volatile uint16_t *)(item + 0x39E) & 1 || age > 200) item = NULL;
        }
    }
    if (npc && (thrown || frame - started > 120)) {
        if (flagged) set_aim(0);
        if (frame - (thrown ? thrown : started) > 10) {
            if (gun && U32(npc, 0) == NPC_VT && !U32(npc, 0x74C)) {
                ((void(THISCALL *)(void *, void *))VT(npc, 0x24C))(npc, gun);
                say("THROW gun back");
            }
            npc = NULL;
        }
    }
    if (frame % 5 == 0 && !npc && !victim) {
        FILE *f = fopen(command, "r");
        if (!f) return;
        char line[200] = "";
        char *got = fgets(line, sizeof line, f);
        fclose(f);
        remove(command);
        if (got) run(line);
    }
}

int doctor_mod_init(const DoctorApi *api) {
    if (api->abi != DOCTOR_ABI_VERSION || strcmp(api->edition(), "PC 1.0.789.0 (build of 2009-10-05)"))
        return DOCTOR_ERR_ARGUMENT;
    sdk = api;
    DWORD n = GetModuleFileNameA(NULL, command, MAX_PATH);
    while (n && command[n - 1] != '\\') --n;
    strcpy(command + n, "scripts\\throw.cmd");
    if (api->tick_listen(tick, NULL) <= 0) return DOCTOR_ERR_ENGINE;
    say(command);
    say("THROW ready");
    return DOCTOR_OK;
}
