/* One-object experiment for PC 1.0.789.0, game-bench section 117.3.
 * Build with i686-w64-mingw32-gcc -std=c11 -O2 -Wall -Wextra -Werror
 * -I crates/doctor-toolkit-sdk/include -static-libgcc -shared -s
 * research/bench_object_state.c -o state.asi
 * -DSDK_BASE=1 uses a platform Base instead of the delegated Entity.
 * -DENTITY_TRACE=1 samples the delegated Entity (section 132).
 * -DENTITY_HEAP=1 keeps its counter in one DLL allocation (section 132).
 * -DSAVE_FLAG=0 keeps the record out of the save. Research only: the
 * store calls and the Entity delegation are private to this executable.
 */
#include "doctor_sdk.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifndef SDK_BASE
#define SDK_BASE 0
#endif
#if ENTITY_HEAP && SDK_BASE
#error "Only use ENTITY_HEAP with the delegated Entity"
#endif
#ifndef SAVE_FLAG
#define SAVE_FLAG 1
#endif

DOCTOR_EXPORT_ABI

typedef struct {
    uint32_t size, flags, category;
    uint32_t count;
} Record;
typedef Record *(__thiscall *Find)(void *, const uint8_t *, uint32_t, int);
typedef Record *(__thiscall *Make)(void *, uint32_t, const uint8_t *, uint32_t, int);
typedef void (__thiscall *Mark)(Record *, int);
_Static_assert(sizeof(void *) == 4 && sizeof(Record) == 16, "PC 32-bit");

static const DoctorApi *sdk;
static const char name[] = "DoctorBenchEntity";
static const uint32_t kind = 0xd0c71703;
static uint32_t store, restore, bump, report, deleted;
static uint8_t guid[16];
static unsigned serial;
static DoctorObject *active;
static uint32_t *value;

#if ENTITY_TRACE && !SDK_BASE
static unsigned requested;

static uint32_t field(uintptr_t base, unsigned offset) {
    uint32_t v;
    memcpy(&v, (const void *)(base + offset), sizeof v);
    return v;
}

/* Called only for this known class, after stream load and inside the
 * listener destructor. Never follow pointers during teardown. */
static void parts(int ending) {
    uintptr_t obj = (uintptr_t)active;
    uintptr_t model = field(obj, 0x130);
    uintptr_t descriptor = field(obj, 0x34);
    uintptr_t slots = field(obj, 0x38);
    unsigned vt = 0, n = 0, needed = 0, count = 0, component = 0;
    unsigned owner = 0, health = 0, maximum = 0;
    int tail = slots == obj + 0x180;
    if (!ending && model) {
        vt = field(model, 0);
        if (vt == 0x00e35378)
            n = field(model, 0x6c);
    }
    if (!ending && descriptor && tail && requested >= 8) {
        needed = field(descriptor, 8);
        count = field(descriptor, 12) & 0xffff;
        if (count && needed == requested) {
            uintptr_t first = field(slots, 4);
            if (first)
                component = field(first, 0);
            if (component == 0x00d93518) {
                owner = field(first, 0x0c) == obj && field(first, 0x28) == obj;
                health = field(first, 0x10);
                maximum = field(first, 0x14);
            }
        }
    }
    char text[224];
    snprintf(text, sizeof text,
             "Parts %s serial=%u extra=%u model=%d bits=%u desc=%d tail=%d"
             " vt=%08x parts=%u need=%u count=%u first=%08x"
             " owner=%u hp=%08x max=%08x",
             ending ? "end" : "report", serial, requested, model != 0,
             (unsigned)(field(obj, 0x160) & 3), descriptor != 0, tail,
             vt, n, needed, count, component, owner, health, maximum);
    sdk->log(text);
}
#endif

static void trace(const char *event, const Record *record) {
    char text[224], key[33];
    for (unsigned i = 0; i < 16; ++i)
        snprintf(key + i * 2, 3, "%02x", guid[i]);
    snprintf(text, sizeof text,
             "State %s serial=%u guid=%s value=%u found=%d flags=%u category=%u",
             event, serial, key, (unsigned)*value, record != NULL,
             record ? (unsigned)record->flags : 0, record ? (unsigned)record->category : 0);
    sdk->log(text);
}

/* Never retain a store pointer or a record between callbacks. */
static void transfer(const char *event, int write) {
    void *state = *(void *volatile *)0x01223418;
    if (!state) {
        sdk->log("State missing store");
        return;
    }
    Record *record = ((Find)0x0043D0D0)(state, guid, kind, -1);
    if (record && record->size != sizeof(uint32_t)) {
        sdk->log("State wrong record size");
        return;
    }
    if (write) {
        if (!record)
            record = ((Make)0x0043D020)(state, sizeof(uint32_t), guid, kind, -1);
        if (!record) {
            sdk->log("State allocation failed");
            return;
        }
        record->count = *value;
        ((Mark)0x0043D5C0)(record, SAVE_FLAG);
    } else {
        *value = record ? record->count : 17;
    }
    trace(event, record);
}

static void begin(DoctorObject *object, void *data) {
    if (active || !data || sdk->object_guid(object, guid) != DOCTOR_OK ||
        !memcmp(guid, (const uint8_t[16]){0}, 16)) {
        sdk->log("State unexpected object");
        return;
    }
    active = object;
    value = data;
    ++serial;
    *value = 17;
    trace("begin", NULL);
    transfer("lookup", 0);
}

static void finish(DoctorObject *object, void *data) {
#if !ENTITY_HEAP
    (void)data;
#endif
    if (active && object == active) {
#if ENTITY_TRACE && !SDK_BASE
        parts(1);
#endif
        trace("end", NULL);
        *value = 0;
        active = NULL;
        value = NULL;
#if ENTITY_HEAP
        free(data);
        sdk->log("Heap freed");
#endif
    }
}

static void message(void *unused, uint32_t msg, uint32_t word) {
    (void)unused;
    if (!active) {
#if ENTITY_HEAP
        if (msg == bump || msg == report)
            sdk->log("Heap absent");
#endif
        if (msg == store || msg == restore)
            sdk->log(msg == store ? "State store absent" : "State restore absent");
        return;
    }
    if (msg == deleted && word == (uintptr_t)active + 0x3c && !SDK_BASE)
        finish(active, value);
    else if (msg == bump) {
        ++*value;
        trace("bump", NULL);
    } else if (msg == report) {
#if ENTITY_TRACE && !SDK_BASE
        parts(0);
#endif
        trace("report", NULL);
    } else if (msg == store)
        transfer("store", 1);
    else if (msg == restore)
        transfer("restore", 0);
}

#if SDK_BASE
static const DoctorClass cls = {
    sizeof(DoctorClass), name, sizeof(uint32_t), NULL, NULL, begin, NULL, finish
};
static int install(void) {
    return sdk->register_class(&cls);
}
#else
/* The factory in bench_entity.c delegates to Entity. Leave all its
 * memory alone: for this single-instance probe keep the count in the DLL. */
typedef void *(*Factory)(const void *, uint32_t);
typedef void (*Register)(uint32_t, const char *, Factory, uint32_t);
typedef struct {
    uint32_t hash;
    Factory factory;
    const char *name;
    uint32_t size;
} Class;

static Factory entity;
#if !ENTITY_HEAP
static uint32_t count;
#endif
static void *create(const void *record, uint32_t extra) {
    void *object = entity(record, extra);
    if (object) {
#if ENTITY_TRACE
        if (!active)
            requested = extra;
#endif
#if ENTITY_HEAP
        if (active) {
            sdk->log("State unexpected object");
            return object;
        }
        uint32_t *owned = malloc(sizeof *owned);
        if (!owned) {
            sdk->log("State allocation failed");
            return object;
        }
        begin(object, owned);
        if (active == object)
            sdk->log("Heap allocated");
        else
            free(owned);
#else
        begin(object, &count);
#endif
    }
    return object;
}

static const Class *lookup(uint32_t hash) {
    const Class *entries = *(const Class *volatile *)0x012239BC;
    uint32_t n = *(volatile uint32_t *)0x012239C0;
    if (entries && n <= 4096) {
        for (uint32_t i = 0; i < n; ++i)
            if (entries[i].hash == hash)
                return &entries[i];
    }
    return NULL;
}

static int install(void) {
    uint32_t hash = sdk->hash(name);
    if (lookup(hash))
        return DOCTOR_ERR_TAKEN;
    const Class *base = lookup(sdk->hash("Entity"));
    if (!base || base->size != 0x180 || (uintptr_t)base->factory != 0x00683550)
        return DOCTOR_ERR_ENGINE;
    entity = base->factory;
    ((Register)0x004833A0)(hash, name, create, base->size);
    const Class *added = lookup(hash);
    return added && added->factory == create && added->size == 0x180 ? DOCTOR_OK : DOCTOR_ERR_ENGINE;
}
#endif

int doctor_mod_init(const DoctorApi *api) {
    if (!api || api->abi != DOCTOR_ABI_VERSION || api->size < DOCTOR_API_SIZE_V1 ||
        strcmp(api->edition(), "PC 1.0.789.0 (build of 2009-10-05)"))
        return DOCTOR_ERR_ARGUMENT;
    sdk = api;
    store = api->hash("iMsgStoreEntity");
    restore = api->hash("iMsgRestoreEntity");
    deleted = api->hash("iMsgOnDeleteEntity");
    bump = api->hash("DoctorStateBump");
    report = api->hash("DoctorStateReport");
    const uint32_t messages[] = {store, restore, deleted, bump, report};
    for (unsigned i = 0; i < sizeof messages / sizeof(*messages); ++i)
        if (api->subscribe(messages[i], DOCTOR_PRIORITY_DEFAULT, message, NULL) <= 0)
            return DOCTOR_ERR_ENGINE;
    api->log(SDK_BASE ? "State registering Base" : "State registering Entity");
    api->log(SAVE_FLAG ? "State flag on" : "State flag off");
    return install();
}
