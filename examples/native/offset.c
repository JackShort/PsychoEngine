/* Compile this fixture from the engine root with
 * cc -std=c11 -O2 -I sdk/native examples/native/offset.c -o offset
 * The same query appears in offset.wat for a simulation-v2 web build. */
#include "guest.h"

static uint32_t move_point(const oe_method *method, const uint32_t *in, uint32_t *out) {
    (void)method;
    /* params in lexical order: delta.xyz, point.xyz. result: position.xyz */
    for (int k = 0; k < 3; ++k) out[k] = oe_word(oe_float(in[k]) + oe_float(in[3+k]));
    return OE_OK;
}

int main(void) {
    const oe_method methods[] = {{"offset", 6, 3}};
    return oe_guest_main("garden.offset", methods, 1, move_point, NULL);
}
