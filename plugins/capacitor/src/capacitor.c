/* Public simulation-v2 ABI. This guest has no libc or platform dependencies. */
#include "psy_v2.h"

typedef struct { uint32_t ticks, total; } Meter;
static Meter meter;
_Static_assert(sizeof(Meter) == 8, "persistent meter must occupy two words");

uintptr_t state_ptr(void) {
    return (uintptr_t)&meter;
}

static uint32_t field(uint32_t id, const char *name) {
    uint32_t value = 0;
    psy_v2_get(id, psy_key("Cell"), psy_key(name), (uintptr_t)&value, 1);
    return value;
}

int32_t step(uint32_t token) {
    if (token == psy_key("summary")) {
        psy_v2_result(psy_key("ticks"), (uintptr_t)&meter.ticks, 1, 0, 0);
        psy_v2_result(psy_key("total"), (uintptr_t)&meter.total, 1, 0, 0);
        return 0;
    }
    if (token != PSY_POST_PHYSICS) return 1;

    /* One extra slot detects overflow before committing a partial update. */
    uint32_t members[65];
    int count = psy_v2_members(psy_key("Cell"), (uintptr_t)members, 65, 0, 0);
    if (count < 0 || count > 64) return 2;
    uint32_t total = 0;
    for (int i = 0; i < count; ++i) {
        uint32_t id = members[i];
        uint32_t cap = field(id, "capacity");
        uint32_t value = field(id, "charge") + field(id, "gain");
        if (value > cap) value = cap;
        psy_v2_set(id, psy_key("Cell"), psy_key("charge"), (uintptr_t)&value, 1);
        total += value;
    }
    meter.ticks += 1;
    meter.total = total;
    psy_v2_publish(psy_key("meter"), (uintptr_t)&meter, sizeof(meter), 0, 0);
    return 0;
}
