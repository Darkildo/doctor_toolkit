/* Research only, PC 1.0.789.0. The SDK's register_class makes a Base.
 * Here a new SimGroup class delegates to the game's full Entity factory.
 * It keeps all six method tables and the engine's object size intact. */
#include "doctor_sdk.h"
#include <stdio.h>
#include <string.h>

DOCTOR_EXPORT_ABI

typedef void *(*Factory)(const void *record, uint32_t extra);
typedef void (*Register)(uint32_t hash, const char *name, Factory new_object, uint32_t size);
typedef struct {
    uint32_t hash;
    Factory factory;
    const char *name;
    uint32_t size;
} Class;

_Static_assert(sizeof(Class) == 16, "build a 32-bit module");

static const DoctorApi *sdk;
static Factory entity;
/* The test zone contains one object of this class at a time. */
static unsigned created;
static uint32_t listener;

static void on_delete(void *user, uint32_t msg, uint32_t word) {
    (void)user;
    (void)msg;
    if (listener && word == listener) {
        char line[128];
        snprintf(line, sizeof line, "DoctorBenchEntity deleting=%u listener=%08x",
                 created, (unsigned)word);
        sdk->log(line);
        listener = 0;
    }
}

static const Class *lookup(uint32_t hash) {
    const Class *entries = *(const Class *volatile *)0x012239BC;
    uint32_t count = *(volatile uint32_t *)0x012239C0;
    if (entries && count <= 4096) {
        for (uint32_t i = 0; i < count; ++i)
            if (entries[i].hash == hash)
                return &entries[i];
    }
    return NULL;
}

static void *create(const void *record, uint32_t extra) {
    void *object = entity(record, extra);
    if (object) {
        if (listener)
            sdk->log("DoctorBenchEntity previous listener still present");
        listener = (uintptr_t)object + 0x3c;
        char line[128];
        snprintf(line, sizeof line, "DoctorBenchEntity created=%u object=%p extra=%u",
                 ++created, object, (unsigned)extra);
        sdk->log(line);
    }
    return object;
}

int doctor_mod_init(const DoctorApi *api) {
    if (api->abi != DOCTOR_ABI_VERSION || api->size < DOCTOR_API_SIZE_V1 ||
        strcmp(api->edition(), "PC 1.0.789.0 (build of 2009-10-05)"))
        return DOCTOR_ERR_ARGUMENT;
    static const char name[] = "DoctorBenchEntity";
    uint32_t hash = api->hash(name);
    if (lookup(hash))
        return DOCTOR_ERR_TAKEN;
    const Class *base = lookup(api->hash("Entity"));
    if (!base || base->size != 0x180 || (uintptr_t)base->factory != 0x00683550)
        return DOCTOR_ERR_ENGINE;
    /* Register may relocate the table. Copy the factory before the call. */
    sdk = api;
    entity = base->factory;
    if (api->subscribe(api->hash("iMsgOnDeleteEntity"), DOCTOR_PRIORITY_DEFAULT,
                       on_delete, NULL) <= 0)
        return DOCTOR_ERR_ENGINE;
    ((Register)0x004833A0)(hash, name, create, base->size);
    const Class *added = lookup(hash);
    if (!added || added->factory != create || added->size != 0x180)
        return DOCTOR_ERR_ENGINE;
    api->log("DoctorBenchEntity registered");
    return DOCTOR_OK;
}
