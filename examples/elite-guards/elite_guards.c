/*
 * elite_guards.asi: the code of the mod "Elite guards", PC 1.0.789.0.
 *
 *  - a venue never has more than two elites at a time;
 *  - the Arsonist throws a bottle every 10-15 s while he fights the player or
 *    his people and has a clear way to the target;
 *  - over the head of an elite hangs the crest of his family, and he is on the
 *    radar while he is near.
 *
 * Without this module the data of the mod work alone: the elites are there,
 * their number in a venue is up to chance, and none of the rest happens.
 * Every place of the game the module calls or patches is compared with the
 * bytes of the edition first; one difference, and the module does nothing.
 *
 * make.sh builds it with i686-w64-mingw32-gcc.
 */
#include "doctor_sdk.h"
#include <stdio.h>
#include <string.h>

DOCTOR_EXPORT_ABI

#define MOST_IN_VENUE 2
#define THROW_FROM 10000 /* ms between two bottles, from and to */
#define THROW_TO 15000
#define FIRST_FROM 2000 /* ms from the first sight of the enemy to the first bottle */
#define FIRST_TO 5000
#define RETRY 500 /* ms to the next try when the way is blocked */
#define SWING 690 /* ms from the start of the swing to the throw: the hand is over the head */
#define NEAREST 6.0f /* metres; nearer the blast would reach the thrower */
#define FARTHEST 27.0f /* a bottle of the game flies 30 */
#define BOTTLE_SPEED 22.5f
#define RADAR 60.0f /* metres from the player */
#define SCAN 250 /* ms between two looks at the elites */
#define RADAR_ICON 24

/* The GUIDs elite.py gives: a man is "elite-guard", type, family, number, 0, 0. */
#define TYPES 4
#define FAMILIES 5
#define EACH 48 /* no type has more people in a family */
static const uint8_t BOTTLE[16] = {'e', 'l', 'i', 't', 'e', '-', 'b', 'o', 't', 't', 'l', 'e', '-', '0', '0', '1'};

#define THISCALL __attribute__((thiscall))
#define ALIGNED __attribute__((aligned(16)))
#define FROM_GAME __attribute__((force_align_arg_pointer)) /* it keeps the stack aligned to 4 only */
#define U32(p, o) (*(volatile uint32_t *)((char *)(p) + (o)))
#define F32(p, o) (*(volatile float *)((char *)(p) + (o)))
#define U8(p, o) (*(volatile uint8_t *)((char *)(p) + (o)))
#define METHOD(p, o) (*(void **)(*(char **)(p) + (o)))
#define OF_HANDLE(h) ((h) > 0x48 ? (char *)(uintptr_t)((h)-0x48) : NULL)

#define NPC_VTABLE 0x00D626D8u
#define THROWABLE_VTABLE 0x00D61640u
#define SIM_NPC 0xD7E44D6Au /* classes: sdbm of the name */
#define CORLEONE 0x0637B907u
#define ELITE 0x45CC4BB9u /* sdbm("elite_guard"), SimNpc 6 */
#define NOW (*(volatile uint32_t *)0x01205224) /* ms of game time, stands in the pause */

static const DoctorApi *api;

typedef struct {
    uint32_t at;
    uint8_t bytes[12];
} Place;

/* The start of everything used, as in the edition. */
static const Place PLACES[] = {
    {0x006B2C91, {0xE8, 0x6A, 0xFC, 0x0D, 0x00, 0x8B, 0xF0, 0x85, 0xF6, 0x74, 0x11, 0x6A}},
    {0x00792860, {0x53, 0x8B, 0x5C, 0x24, 0x08, 0x55, 0x56, 0x8B, 0x74, 0x24, 0x14, 0x56}},
    {0x00792560, {0x51, 0x55, 0x56, 0x57, 0x8B, 0x7C, 0x24, 0x14, 0x8B, 0xE9, 0x8B, 0xCF}},
    {0x009C8F10, {0x56, 0x8B, 0x74, 0x24, 0x08, 0x56, 0xE8, 0x95, 0x17, 0x00, 0x00, 0x83}},
    {0x00446100, {0x8B, 0x44, 0x24, 0x08, 0x8B, 0x54, 0x24, 0x04, 0x56, 0x50, 0x52, 0x33}},
    {0x00714F90, {0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0x14, 0x01, 0x00, 0x00}},
    {0x00800800, {0x6A, 0x00, 0x6A, 0x00, 0x8B, 0xC1, 0x8B, 0x0D, 0x10, 0x34, 0x22, 0x01}},
    {0x00737940, {0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x8B, 0x45, 0x08, 0x81, 0xEC, 0x14}},
    {0x0072D290, {0x56, 0x8B, 0xF1, 0x80, 0xBE, 0x1C, 0x21, 0x00, 0x00, 0x00, 0x57, 0x74}},
    {0x0094CF40, {0x8B, 0x44, 0x24, 0x14, 0x53, 0x55, 0x56, 0x57, 0x50, 0x8B, 0xF1, 0xE8}},
    {0x0094B0E0, {0x56, 0x8D, 0x71, 0x60, 0x8D, 0x44, 0x24, 0x08, 0x50, 0x8B, 0xCE, 0xE8}},
    {0x00460340, {0x8B, 0x81, 0x18, 0x02, 0x00, 0x00, 0x85, 0xC0, 0x74, 0x39, 0x8B, 0x54}},
    {0x0045F0C0, {0x57, 0x8B, 0xF9, 0x8B, 0x87, 0x18, 0x02, 0x00, 0x00, 0x32, 0xC9, 0x85}},
    {0x0072D210, {0x56, 0x57, 0x8B, 0x7C, 0x24, 0x0C, 0x85, 0xFF, 0x8B, 0xF1, 0x74, 0x13}},
    {0x0072B9E0, {0x83, 0xEC, 0x10, 0x56, 0x8B, 0xF1, 0x8B, 0x86, 0xC4, 0x24, 0x00, 0x00}},
};
/* Methods of NPC, by the place in its table. */
static const uint32_t METHODS[][2] = {{0x90, 0x0045F720}, {0x24C, 0x0072D210}, {0x264, 0x0072B9E0}};

static void say(const char *format, uint32_t a, uint32_t b) {
    char line[200];
    snprintf(line, sizeof line, format, (unsigned)a, (unsigned)b);
    api->log(line);
}

static uint32_t between(uint32_t from, uint32_t to) {
    static uint32_t state;
    if (!state)
        state = NOW | 1;
    state ^= state << 13;
    state ^= state >> 17;
    state ^= state << 5;
    return from + state % (to - from);
}

/* --- The limit of a venue ------------------------------------------------ */

typedef void *(THISCALL *PickFn)(void *manager, uint32_t *filter);
static PickFn game_pick;

/* A free man the filter lets through, at random, and no change to anything:
 * the first half of 0x00792900. The second takes him out of the free ones. */
static char *look_for(void *manager, uint32_t *filter) {
    uint32_t lists[3] = {0, 0, 0}, list = 0;
    int place = -1;
    char *man = NULL;
    char found = ((char(THISCALL *)(void *, uint32_t *, uint32_t *, uint32_t *, int *, char **))0x00792860)(
        manager, filter, lists, &list, &place, &man);
    if (lists[0])
        ((void(__cdecl *)(uint32_t))0x009C8F10)(lists[0]);
    return found && place >= 0 ? man : NULL;
}

/* 0x006B2C70 takes a free man of rank 1 of the owner. When the venue has its
 * elites, the filter also gets "nobody with this tag" (GenomeFilter 6). Until
 * then there is a draw more: with the limit alone the elites would be a tenth
 * of the guards and not the sixth they are among the free men. */
__attribute__((used)) FROM_GAME static void *pick(char *venue, void *manager, uint32_t *filter) {
    uint32_t count = U32(venue, 0xAC), elites = 0;
    uint32_t *people = (uint32_t *)U32(venue, 0xA8);
    for (uint32_t i = 0; people && i < count; i++)
        elites += people[i] && U32(people[i], 0xD8) == ELITE;
    if (filter[4] || filter[5])
        return game_pick(manager, filter);
    if (elites >= MOST_IN_VENUE) {
        filter[5] = ELITE;
        return game_pick(manager, filter);
    }
    char *man = look_for(manager, filter);
    if (!man || U32(man, 0xD8) != ELITE)
        return game_pick(manager, filter);
    ((void(THISCALL *)(void *, void *))0x00792560)(manager, man);
    return man;
}

/* The call at 0x006B2C91: manager in ECX, filter on the stack, venue in EDI. */
__attribute__((naked)) static void pick_entry(void) {
    __asm__("push 4(%esp)\n push %ecx\n push %edi\n call _pick\n add $12, %esp\n ret $4");
}

/* --- What the module asks the game --------------------------------------- */

static char *player(void) {
    uint32_t a = *(volatile uint32_t *)0x012233A0;
    uint32_t b = a ? U32(a, 4) : 0;
    uint32_t c = b ? U32(b, 0) : 0;
    return c > 0x1F30 ? (char *)(uintptr_t)(c - 0x1F30) : NULL;
}

/* The SimNpc with this GUID, NULL when it is not loaded. */
static char *sim_npc(const uint8_t guid[16]) {
    void *objects = *(void *volatile *)0x01223410;
    if (!objects)
        return NULL;
    void *object = ((void *(THISCALL *)(void *, const uint8_t *, int))0x00446100)(objects, guid, 0);
    char *out = NULL;
    if (!object || !((char(THISCALL *)(void *, uint32_t, char **))METHOD(object, 0x10))(object, SIM_NPC, &out))
        return NULL;
    return out;
}

static int alive(const char *npc) {
    uint32_t body = U32(npc, 0x5F4);
    return body && F32(body, 0x10) > 0;
}

static float distance(const char *a, const char *b) {
    float x = F32(a, 0x100) - F32(b, 0x100), y = F32(a, 0x104) - F32(b, 0x104), z = F32(a, 0x108) - F32(b, 0x108);
    return __builtin_sqrtf(x * x + y * y + z * z);
}

/* --- The bottle ---------------------------------------------------------- */

typedef struct {
    float x, y, z, w;
} Vec;

/* Things that stop a bottle, by collision group (docs/formats/havok.md 3.3):
 * walls, 5, things, glass, cover, doors; and people. */
#define THINGS 0x00060322u
#define PEOPLE 0x00000010u

/* Is the straight way free? The ray of the game that tells whether an NPC sees
 * his enemy, asked about more groups. The target does not count. */
static int clear(char *npc, char *target, const Vec *from, const Vec *to, uint32_t groups) {
    uint32_t perception[5] = {0, 0, 0, 0, (uint32_t)(uintptr_t)npc};
    return ((char(THISCALL *)(void *, const Vec *, const Vec *, uint32_t, uint32_t, void *, uint32_t))0x00714F90)(
        perception, from, to, groups, 0, target, 0);
}

static Vec hand(char *npc) {
    float m[16] ALIGNED;
    ((void(THISCALL *)(void *, float *, const void *, int))METHOD(npc, 0x90))(npc, m, npc + 0x710, 1);
    return (Vec){m[12], m[13], m[14], 1};
}

/* The way of a bottle: an arc in three pieces, and at the start a little to
 * the sides, where the wall or the car he stands at is. The thrower's own body
 * is among the people, so they count from a step ahead. */
static int way_is_free(char *npc, char *target) {
    Vec from = hand(npc);
    if (from.y < F32(npc, 0x104) + 1.2f)
        from.y = F32(npc, 0x104) + 1.2f; /* the hand is down until the swing */
    Vec to = {F32(target, 0x100), F32(target, 0x104) + 1.0f, F32(target, 0x108), 1};
    float dx = to.x - from.x, dy = to.y - from.y, dz = to.z - from.z;
    float across = __builtin_sqrtf(dx * dx + dz * dz);
    if (across < 1)
        return 0;
    float time = across / BOTTLE_SPEED, side_x = -dz / across * 0.35f, side_z = dx / across * 0.35f;
    Vec last = from;
    for (int i = 1; i <= 3; i++) {
        float s = i / 3.0f, step = i == 1 ? 1.0f / across : 0;
        Vec next = {from.x + dx * s, from.y + dy * s + 4.9f * time * time * s * (1 - s), from.z + dz * s, 1};
        Vec ahead = {last.x + dx * step, last.y + dy * step, last.z + dz * step, 1};
        if (!clear(npc, target, &last, &next, THINGS) || !clear(npc, target, &ahead, &next, PEOPLE))
            return 0;
        for (int side = -1; i == 1 && side <= 1; side += 2) {
            Vec a = {last.x + side * side_x, last.y, last.z + side * side_z, 1};
            Vec b = {next.x + side * side_x, next.y, next.z + side * side_z, 1};
            if (!clear(npc, target, &a, &b, THINGS))
                return 0;
        }
        last = next;
    }
    return 1;
}

/* Whom he fights, when it is the player or one of his people. */
static char *enemy(char *npc) {
    char *target = OF_HANDLE(U32(npc, 0x24C4));
    if (!target || target == player())
        return target;
    if (U32(target, 0) != NPC_VTABLE || !alive(target))
        return NULL;
    char *sim = OF_HANDLE(U32(target, 0x2178));
    return sim && U32(sim, 0xC8) == CORLEONE ? target : NULL;
}

/* On his feet, free, with the gun in his hand. An NPC with a thing in place of
 * the gun crashes the game when he shoots (0x0076C515), so the gun has to be
 * there to come back in the same frame. */
static int can_throw(char *npc) {
    uint32_t flags = U32(npc, 0x8E0);
    uint8_t pose = U8(npc, 0x1B8C);
    char *gun = OF_HANDLE(U32(npc, 0x74C));
    return (pose == 0 || pose == 4) && (flags & (1u << 10)) && !(flags & (1u << 4 | 1u << 6 | 1u << 23)) && gun &&
           U8(gun, 0x1A8) == 1;
}

/* The whole throw in one frame: docs/analysis/game-bench.md 150.1. */
static int throw_bottle(char *npc) {
    char *gun = OF_HANDLE(U32(npc, 0x74C));
    void *bottle = ((void *(THISCALL *)(void *, const uint8_t *))0x00800800)(npc, BOTTLE);
    if (!bottle || U32(bottle, 0) != THROWABLE_VTABLE)
        return 0;
    ((void(THISCALL *)(void *, void *))METHOD(npc, 0x24C))(npc, bottle);
    ((void(THISCALL *)(void *))METHOD(npc, 0x264))(npc);
    ((void(THISCALL *)(void *, void *))METHOD(npc, 0x24C))(npc, gun);
    return 1;
}

/* The player's own swing, over the upper body. */
static void swing(char *npc) {
    ((void(THISCALL *)(void *, int, float))0x00460340)(npc, 0, 1.0f);
    ((char(THISCALL *)(void *, uint32_t, int, int, int, int, int, int))0x0045F0C0)(
        npc, 0x834CA389, 0, (int)(U32(npc, 0x6E8) >> 2), 1, 0, 0, 1);
}

/* --- The elites who are in the world ------------------------------------- */

typedef struct {
    char *npc;       /* NULL: not in the world */
    uint32_t marker; /* on the radar */
    uint32_t next;   /* when to throw, 0: no enemy */
    uint32_t swung;  /* when the swing began, 0: none */
    uint8_t badge;
} Elite;
static Elite elites[TYPES][FAMILIES][EACH];

static void show_marker(Elite *e, char *sim) {
    static const Vec nowhere ALIGNED;
    static const uint32_t none[3];
    void *map = *(void *volatile *)0x0112A680;
    if (!map)
        return;
    /* icon, whom, no fixed place, offset, group 5, 0, 0, 0, the colour of his
     * family, both maps, and the rest as UIHudMiniMapMarker leaves it */
    e->marker = ((uint32_t(THISCALL *)(void *, uint32_t, void *, void *, const void *, uint32_t, uint32_t, uint32_t,
                                       uint32_t, uint32_t, uint32_t, const void *, float, float, void *))0x0094CF40)(
        map, RADAR_ICON, sim, NULL, &nowhere, 5, 0, 0, 0, 1, 2, none, 0, 0, NULL);
}

static void hide_marker(Elite *e) {
    void *map = *(void *volatile *)0x0112A680;
    if (map && e->marker)
        ((void(THISCALL *)(void *, uint32_t))0x0094B0E0)(map, e->marker);
    e->marker = 0;
}

static void look_at(Elite *e, char *sim, int family) {
    char *npc = sim ? OF_HANDLE(U32(sim, 0x9C)) : NULL, *me = player();
    if (npc && (U32(npc, 0) != NPC_VTABLE || !me))
        npc = NULL;
    if (npc != e->npc) {
        hide_marker(e);
        memset(e, 0, sizeof *e);
        e->npc = npc;
    }
    if (!npc)
        return;
    int up = alive(npc) && !(U32(npc, 0x8E0) & (1u << 23));
    int near_player = up && distance(npc, me) < RADAR;
    if (near_player && !e->marker)
        show_marker(e, sim);
    else if (!near_player)
        hide_marker(e);
    if (up) {
        /* kind 17: an effect by its name. The game takes the place for its own
         * signs (whom to talk to, whom to kill); then the crest gives way. */
        uint32_t kind = U32(npc, 0x2104);
        if (kind == 0 || kind == 17 || !U8(npc, 0x211C)) {
            char name[] = "eg_0";
            name[3] = (char)('0' + family);
            ((void(THISCALL *)(void *, int, const char *))0x00737940)(npc, 17, name);
            e->badge = 1;
        }
    } else if (e->badge) {
        if (U32(npc, 0x2104) == 17)
            ((void(THISCALL *)(void *))0x0072D290)(npc);
        e->badge = 0;
    }
}

static void fight(Elite *e, uint32_t now) {
    char *npc = e->npc, *target = alive(npc) ? enemy(npc) : NULL;
    if (!target) {
        e->next = e->swung = 0;
        return;
    }
    if (!e->next)
        e->next = now + between(FIRST_FROM, FIRST_TO);
    if ((int32_t)(now - e->next) < 0 || (e->swung && now - e->swung < SWING))
        return;
    float far = distance(npc, target);
    if (!can_throw(npc) || far < NEAREST || far > FARTHEST || !way_is_free(npc, target)) {
        e->swung = 0;
        e->next = now + RETRY;
        return;
    }
    if (!e->swung) {
        swing(npc);
        e->swung = now;
        return;
    }
    static uint32_t thrown;
    if (throw_bottle(npc) && (++thrown <= 20 || thrown % 50 == 0))
        say("elite guards: bottle %u, %u m", thrown, (uint32_t)far);
    e->swung = 0;
    e->next = now + between(THROW_FROM, THROW_TO);
}

FROM_GAME static void tick(void *user, uint32_t mode) {
    static uint32_t looked;
    uint32_t now = NOW;
    (void)user;
    if (mode != 2)
        return;
    int look = now - looked >= SCAN;
    if (look)
        looked = now;
    for (int type = 0; type < TYPES; type++)
        for (int family = 0; family < FAMILIES; family++)
            for (int n = 0; n < EACH; n++) {
                Elite *e = &elites[type][family][n];
                if (!look && !(type == 3 && e->swung))
                    continue;
                uint8_t guid[16] = "elite-guard";
                guid[11] = (uint8_t)type;
                guid[12] = (uint8_t)family;
                guid[13] = (uint8_t)n;
                char *sim = sim_npc(guid);
                look_at(e, sim, family);
                if (e->npc && type == 3)
                    fight(e, now);
                if (!sim)
                    break;
            }
}

int doctor_mod_init(const DoctorApi *given) {
    api = given;
    if (api->abi != DOCTOR_ABI_VERSION || api->size < offsetof(DoctorApi, tick_unlisten) ||
        strcmp(api->edition(), "PC 1.0.789.0 (build of 2009-10-05)"))
        return DOCTOR_ERR_ARGUMENT;
    for (unsigned i = 0; i < sizeof PLACES / sizeof *PLACES; i++)
        if (memcmp((const void *)(uintptr_t)PLACES[i].at, PLACES[i].bytes, sizeof PLACES[i].bytes)) {
            say("elite guards: other code at %08x, nothing is changed", PLACES[i].at, 0);
            return DOCTOR_ERR_ENGINE;
        }
    for (unsigned i = 0; i < sizeof METHODS / sizeof *METHODS; i++)
        if (U32(NPC_VTABLE, METHODS[i][0]) != METHODS[i][1]) {
            say("elite guards: other method %03x of NPC, nothing is changed", METHODS[i][0], 0);
            return DOCTOR_ERR_ENGINE;
        }
    if (api->hook_call(0x006B2C91, pick_entry, (const void **)&game_pick) != DOCTOR_OK)
        return DOCTOR_ERR_ENGINE;
    if (api->tick_listen(tick, NULL) <= 0)
        return DOCTOR_ERR_ENGINE; /* the limit of a venue works all the same */
    api->log("elite guards: ready");
    return DOCTOR_OK;
}
