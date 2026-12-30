/* A second mod that watches the markers of native_entity.c from outside.
 * docs/analysis/game-bench.md section 148. PC 1.0.789.0 only. Build it as
 * native_entity.c. Messages it takes:
 *   DoctorProbeOne   DoctorMarkerHit to the first marker only (send_to).
 *   DoctorProbePart  DoctorPartHit to every marker, first with the byte
 *                    "delivering" set as in a broadcast, then without.
 *   DoctorProbeDrop  forgets the markers.
 * Every 20 ticks it writes one line when something changed: weak
 * references of the engine alive and dead, listeners the bus keeps for the
 * two messages of the markers, and the objects of the SimManager.
 */
#include "doctor_sdk.h"
#include <stdio.h>
#include <string.h>

DOCTOR_EXPORT_ABI

#define SIM_MANAGER (*(uint8_t *volatile *)0x01223410)
#define MESSAGE_TABLE (*(uint8_t *volatile *)0x01162380)
#define name_message ((void (*)(uint32_t *, uint32_t))0x00408260)
#define point_at ((void *(__thiscall *)(void *, void *))0x0045CA00)
#define point_away ((void(__thiscall *)(void *))0x0045CAC0)

/* The engine's pointer to an object: table, object + 0x48, next one. The
 * destructor of the object clears the last two. */
typedef struct {
    uint32_t table, anchor, next;
} Weak;

static const DoctorApi *sdk;
static Weak weak[32];
static unsigned used, ticks;
static uint32_t hit, list, count, one, part, drop, part_hit;
static char last[256];

static uint32_t word(uint32_t at) {
    return *(const volatile uint32_t *)(uintptr_t)at;
}

/* Nodes of a message the bus would call, as 0x00408A00 walks them. */
static unsigned listeners(uint32_t hash) {
    unsigned n = 0;
    if (!MESSAGE_TABLE)
        return 0;
    uint32_t entry = word((uint32_t)(uintptr_t)MESSAGE_TABLE + (hash & 0xfff) * 4);
    while (entry && word(entry + 0x10) != hash)
        entry = word(entry);
    for (uint32_t block = entry ? word(entry + 4) : 0; block; block = word(block))
        for (uint32_t node = word(block + 8); node; node = word(node + 4))
            n += !(word(node + 0x14) & 0x8000);
    return n;
}

static DoctorObject *object_of(const Weak *w) {
    return w->anchor ? (DoctorObject *)(uintptr_t)(w->anchor - 0x48) : NULL;
}

static uint32_t component_of(uint32_t object) {
    uint32_t slots = word(object + 0x38);
    if (!word(object + 0x34) || !slots)
        return 0;
    uint32_t first = word(slots + 4);
    return first && word(first) == 0x00D93518 ? first : 0; /* StandardDamageComponent */
}

static void deliver_part(uint32_t object, uint8_t delivering) {
    uint32_t c = component_of(object);
    DoctorMessage m = {part_hit, 0, delivering};
    uint32_t before = c ? word(c + 0x10) : 0;
    if (delivering) /* what live send --to does for a subscriber */
        ((void(__thiscall *)(uint32_t, DoctorMessage *))(uintptr_t)word(word(object + 0x3C) + 4))(object + 0x3C, &m);
    else
        sdk->send_to(part_hit, 0, (DoctorObject *)(uintptr_t)object, 0);
    char text[160];
    snprintf(text, sizeof text, "Probe part object=%08x component=%d delivering=%u health %08x -> %08x",
             (unsigned)object, c != 0, delivering, (unsigned)before, c ? (unsigned)word(c + 0x10) : 0);
    sdk->log(text);
}

static void message(void *user, uint32_t msg, uint32_t data) {
    (void)user;
    if (msg == count) {
        DoctorObject *o = sdk->data_object(data);
        for (unsigned i = 0; i < used; ++i)
            if (object_of(&weak[i]) == o)
                return;
        if (o && used < sizeof weak / sizeof *weak)
            point_at(&weak[used++], o);
    } else if (msg == one) {
        for (unsigned i = 0; i < used; ++i)
            if (weak[i].anchor) {
                sdk->send_to(hit, 0, object_of(&weak[i]), 0);
                return;
            }
    } else if (msg == part) {
        for (unsigned i = 0; i < used; ++i)
            if (weak[i].anchor) {
                deliver_part(weak[i].anchor - 0x48, 1);
                deliver_part(weak[i].anchor - 0x48, 0);
            }
    } else if (msg == drop) {
        while (used)
            point_away(&weak[--used]);
    }
}

static void tick(void *user, uint32_t mode) {
    (void)user;
    (void)mode;
    if (++ticks % 20)
        return;
    unsigned alive = 0;
    for (unsigned i = 0; i < used; ++i)
        alive += weak[i].anchor != 0;
    char text[160];
    snprintf(text, sizeof text, "Probe refs alive=%u dead=%u listeners hit=%u list=%u",
             alive, used - alive, listeners(hit), listeners(list));
    if (strcmp(text, last)) {
        strcpy(last, text);
        char line[224];
        snprintf(line, sizeof line, "%s objects=%u", text,
                 SIM_MANAGER ? (unsigned)*(uint32_t *)(SIM_MANAGER + 0xCC) : 0);
        sdk->log(line);
    }
}

int doctor_mod_init(const DoctorApi *api) {
    if (!api || api->abi != DOCTOR_ABI_VERSION || api->size < sizeof *api ||
        strcmp(api->edition(), "PC 1.0.789.0 (build of 2009-10-05)"))
        return DOCTOR_ERR_ARGUMENT;
    sdk = api;
    hit = api->hash("DoctorMarkerHit");
    list = api->hash("DoctorMarkerList");
    count = api->hash("DoctorMarkerCount");
    one = api->hash("DoctorProbeOne");
    part = api->hash("DoctorProbePart");
    drop = api->hash("DoctorProbeDrop");
    part_hit = api->hash("DoctorPartHit");
    /* 0x00408BF0 (send_to) reads through NULL when no one has named the
     * message yet: run S1 of section 148 ended that way. */
    static uint32_t handle[2];
    name_message(handle, part_hit);
    const uint32_t wanted[] = {count, one, part, drop};
    for (unsigned i = 0; i < 4; ++i)
        if (api->subscribe(wanted[i], DOCTOR_PRIORITY_DEFAULT, message, NULL) <= 0)
            return DOCTOR_ERR_ENGINE;
    return api->tick_listen(tick, NULL) > 0 ? DOCTOR_OK : DOCTOR_ERR_ENGINE;
}
