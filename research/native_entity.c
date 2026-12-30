/* A world entity made by a native mod: a complete small example.
 *
 * Class DoctorMarker is an Entity of the game (matrix, model, components)
 * with its own message handler, its own data and a saved state. Several
 * may live at once. PC 1.0.789.0 only. How and why:
 * docs/analysis/game-bench.md section 148.
 *
 *   i686-w64-mingw32-gcc -std=c11 -O2 -Wall -Wextra -Werror -shared -s \
 *     -static-libgcc -I crates/doctor-toolkit-sdk/include \
 *     research/native_entity.c -o marker.asi
 *
 * The objects come from a SimGroup: add an Entity with simgroup-add and
 * give it the class (research/entity_class.py). In the game:
 *   DoctorMarkerHit    every marker counts it. send_to gives it to one.
 *   DoctorMarkerCount  the answer. Its data point to the marker.
 *   DoctorMarkerList   every marker writes its state to the platform log.
 * After three hits a marker removes itself and stays removed in the save.
 *
 * Bench only: -DALL_TABLES=1 takes all six destructor entries and logs
 * which one was called, -DLEAK=1 leaves the subscriptions behind.
 */
#include "doctor_sdk.h"
#include <stdio.h>
#include <string.h>

DOCTOR_EXPORT_ABI

/* The engine of this one build. The platform refuses any other. */
#define ENTITY_FACTORY 0x00683550u /* what the registry holds for Entity */
#define ENTITY_SIZE 0x180u
#define ENTITY_HANDLER 0x0046EFC0u /* listener table, slot 1 */
#define ENTITY_DESTRUCTOR 0x0046E890u
#define LISTENER 0x3Cu

typedef struct {
    uint32_t hash;
    void *factory;
    const char *name;
    uint32_t size;
} ClassRecord;
#define CLASSES (*(const ClassRecord *volatile *)0x012239BC)
#define CLASS_COUNT (*(volatile uint32_t *)0x012239C0)
#define register_class ((void (*)(uint32_t, const char *, void *, uint32_t))0x004833A0)

/* A named message: hash, subscriptions, uses. One serves every marker. */
typedef struct {
    uint32_t hash;
    uint16_t subscriptions, uses;
} Handle;
#define name_message ((void (*)(Handle *, uint32_t))0x00408260)
#define listen ((void (*)(void *, Handle *, uint32_t))0x00408900)
#define unlisten ((void(__thiscall *)(void *, Handle *))0x004086D0)
/* Switches the listener off. The game deletes the object after the tick. */
#define delete_later ((void (*)(void *))0x004088C0)

/* The store of object states, part of every save. */
typedef struct {
    uint32_t size, flags, kind, hits;
} Record;
#define STORE (*(void *volatile *)0x01223418)
#define find_record ((Record * (__thiscall *)(void *, const uint8_t *, uint32_t, int))0x0043D0D0)
#define make_record ((Record * (__thiscall *)(void *, uint32_t, const uint8_t *, uint32_t, int))0x0043D020)
#define keep_in_save ((void(__thiscall *)(Record *, int))0x0043D5C0)
#define KIND 0xD0C71748u /* any number no other mod and class uses */

/* Own data of one marker, right after the Entity. The game frees it with
 * the object. A multiple of 16 keeps the components aligned. */
typedef struct {
    uint32_t hits, serial, removed, spare;
} Marker;
_Static_assert(sizeof(void *) == 4 && sizeof(Marker) % 16 == 0, "layout");

static const DoctorApi *sdk;
static const char class_name[] = "DoctorMarker";
static Handle hit, list, restore, ready;
static Handle *const messages[] = {&hit, &list, &restore};
static uint32_t count_message, serial, alive;
static uint32_t listener_table[4];

static Marker *data_of(uint8_t *object) {
    return (Marker *)(object + ENTITY_SIZE);
}

static void say(const char *event, uint8_t *object, uint32_t detail) {
    const Marker *m = data_of(object);
    uint8_t guid[16];
    char key[33], text[192];
    if (sdk->object_guid((DoctorObject *)object, guid) != DOCTOR_OK)
        return;
    for (unsigned i = 0; i < 16; ++i)
        snprintf(key + i * 2, 3, "%02x", guid[i]);
    snprintf(text, sizeof text, "Marker %s serial=%u object=%08x guid=%s hits=%u alive=%u detail=%08x",
             event, (unsigned)m->serial, (unsigned)(uintptr_t)object, key,
             (unsigned)m->hits, (unsigned)alive, (unsigned)detail);
    sdk->log(text);
}

static void load_state(uint8_t *object) {
    uint8_t guid[16];
    void *states = STORE;
    if (!states || sdk->object_guid((DoctorObject *)object, guid) != DOCTOR_OK)
        return;
    const Record *r = find_record(states, guid, KIND, -1);
    data_of(object)->hits = r && r->size == sizeof r->hits ? r->hits : 0;
}

/* At every change, so that neither an unloaded zone nor a save loses it. */
static void save_state(uint8_t *object) {
    uint8_t guid[16];
    void *states = STORE;
    if (!states || sdk->object_guid((DoctorObject *)object, guid) != DOCTOR_OK)
        return;
    Record *r = find_record(states, guid, KIND, -1);
    if (!r)
        r = make_record(states, sizeof r->hits, guid, KIND, -1);
    if (r && r->size == sizeof r->hits) {
        r->hits = data_of(object)->hits;
        keep_in_save(r, 1);
    }
}

static void remove_marker(uint8_t *object) {
    Marker *m = data_of(object);
    if (m->removed)
        return;
    m->removed = 1;
    say("removing", object, 0);
    delete_later(object + LISTENER);
}

/* The handler of the entity itself. The game's one must run too: it starts
 * the entity, passes messages to its components and takes them away. */
static void __thiscall handler(uint8_t *listener, const DoctorMessage *message) {
    uint8_t *object = listener - LISTENER;
    Marker *m = data_of(object);
    uint32_t what = message->hash;
    ((void(__thiscall *)(void *, const DoctorMessage *))ENTITY_HANDLER)(listener, message);
    if (what == hit.hash && !m->removed) {
        ++m->hits;
        save_state(object);
        say("hit", object, message->delivering);
        sdk->send_object(count_message, (DoctorObject *)object, 0);
        if (m->hits >= 3)
            remove_marker(object);
    } else if (what == list.hash) {
        say("state", object, message->delivering);
    } else if (what == restore.hash || what == ready.hash) {
        /* The save may be read before the object exists or after it. */
        load_state(object);
        if (what == ready.hash)
            say("ready", object, 0);
        if (m->hits >= 3)
            remove_marker(object);
    }
}

/* Without unlisten the bus would keep the address of the freed object. */
static void *destroy(uint8_t *object, uint32_t flags, unsigned entry, void *caller) {
    --alive;
    char event[24];
    snprintf(event, sizeof event, "deleted+%02x", entry);
    say(event, object, (uint32_t)(uintptr_t)caller);
#if !LEAK
    for (unsigned i = 0; i < sizeof messages / sizeof *messages; ++i)
        unlisten(object + LISTENER, messages[i]);
#endif
    return ((void *(__thiscall *)(void *, uint32_t))ENTITY_DESTRUCTOR)(object, flags);
}
#define ENTRY(offset)                                                        \
    static void *__thiscall destroy_##offset(uint8_t *part, uint32_t flags) { \
        return destroy(part - offset, flags, offset, __builtin_return_address(0)); \
    }
ENTRY(0x3C) /* the game deletes through the listener */

#if ALL_TABLES
ENTRY(0x00)
ENTRY(0x48)
ENTRY(0x50)
ENTRY(0x54)
ENTRY(0x58)
static struct {
    unsigned offset, words;
    void *entry;
    uint32_t copy[83];
} tables[] = {{0x00, 83, destroy_0x00, {0}}, {0x48, 1, destroy_0x48, {0}},
              {0x50, 1, destroy_0x50, {0}},  {0x54, 24, destroy_0x54, {0}},
              {0x58, 38, destroy_0x58, {0}}};
#endif

/* The game calls it for every object of the class in a loaded SimGroup:
 * the record and the bytes its components need after the object. */
static void *create(const void *record, uint32_t extra) {
    typedef uint8_t *(*Factory)(const void *, uint32_t);
    uint8_t *object = ((Factory)ENTITY_FACTORY)(record, extra + sizeof(Marker));
    if (!object)
        return NULL;
    Marker *m = data_of(object);
    memset(m, 0, sizeof *m);
    m->serial = ++serial;
    ++alive;
    *(uint32_t **)(object + LISTENER) = listener_table;
#if ALL_TABLES
    for (unsigned i = 0; i < sizeof tables / sizeof *tables; ++i) {
        uint32_t **table = (uint32_t **)(object + tables[i].offset);
        memcpy(tables[i].copy, *table, tables[i].words * 4);
        tables[i].copy[0] = (uint32_t)(uintptr_t)tables[i].entry;
        *table = tables[i].copy;
    }
#endif
    for (unsigned i = 0; i < sizeof messages / sizeof *messages; ++i)
        listen(object + LISTENER, messages[i], DOCTOR_PRIORITY_DEFAULT);
    say("created", object, extra);
    return object;
}

static const ClassRecord *find_class(uint32_t hash) {
    for (uint32_t i = 0; CLASSES && i < CLASS_COUNT; ++i)
        if (CLASSES[i].hash == hash)
            return &CLASSES[i];
    return NULL;
}

int doctor_mod_init(const DoctorApi *api) {
    if (!api || api->abi != DOCTOR_ABI_VERSION || api->size < DOCTOR_API_SIZE_V1 ||
        strcmp(api->edition(), "PC 1.0.789.0 (build of 2009-10-05)"))
        return DOCTOR_ERR_ARGUMENT;
    sdk = api;
    const ClassRecord *entity = find_class(api->hash("Entity"));
    if (!entity || entity->size != ENTITY_SIZE ||
        (uintptr_t)entity->factory != ENTITY_FACTORY)
        return DOCTOR_ERR_ENGINE;
    if (find_class(api->hash(class_name)))
        return DOCTOR_ERR_TAKEN;

    name_message(&hit, api->hash("DoctorMarkerHit"));
    name_message(&list, api->hash("DoctorMarkerList"));
    name_message(&restore, api->hash("iMsgRestoreEntity"));
    /* Entity already listens to this one. */
    name_message(&ready, api->hash("iMsgPostSpawnInitialize"));
    count_message = api->hash("DoctorMarkerCount");

    memcpy(listener_table, (const void *)0x00E329A4, sizeof listener_table);
    if (listener_table[1] != ENTITY_HANDLER)
        return DOCTOR_ERR_ENGINE;
    listener_table[0] = (uint32_t)(uintptr_t)destroy_0x3C;
    listener_table[1] = (uint32_t)(uintptr_t)handler;

    /* The size says where the components start: after our data. */
    register_class(api->hash(class_name), class_name, create, ENTITY_SIZE + sizeof(Marker));
    return find_class(api->hash(class_name)) ? DOCTOR_OK : DOCTOR_ERR_ENGINE;
}
