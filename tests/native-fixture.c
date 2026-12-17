/* Explicitly trusted local test double, never deployed. It exercises
 * bounded reply, lifecycle and transaction failure handling only. */
#define _POSIX_C_SOURCE 200809L
#include <time.h>
#include "guest.h"

static int fault;
static unsigned calls, resets;
static uint32_t lifecycle(uint32_t op) {
    if (op == OE_RESET) ++resets;
    if (op == OE_CLOSE && fault == 5) return OE_FAILED;
    return OE_OK;
}

static uint32_t query(const oe_method *method, const uint32_t *in, uint32_t *out) {
    (void)method;
    fault = (int)in[0];
    ++calls;
    if (fault == 1) {
        /* Exceeds this test manifest's 700 ms budget. */
        struct timespec duration = {2, 0};
        nanosleep(&duration, NULL);
    }
    if (fault == 2) return OE_REFUSED;
    if (fault == 3) {
        /* Wrong-sized payload. The host should reject the header alone. */
        const uint32_t bad[] = {0x474e454f, 1, 0x80000002, 1, oe_key("probe"), 4096, 0};
        if (!oe_write_words(bad, OE_HEADER) || fflush(stdout)) return OE_FAILED;
    }
    if (fault == 4) out[0] = UINT32_C(0x7fc00000); /* invalid f32 */
    if (fault == 6) out[0] = oe_word((float)calls); /* different on repeat */
    if (fault == 7) out[0] = oe_word(99); /* outside declared maximum */
    out[1] = oe_word(2);
    out[2] = oe_word((float)(calls - resets));
    return OE_OK;
}

int main(void) {
    const oe_method fields[] = {{"probe", 1, 3}};
    int code = oe_guest_main("garden.probe", fields, 1, query, lifecycle);
    if (fault == 8) fputc(42, stdout);
    if (fault == 9) return 9;
    return code;
}
