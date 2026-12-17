/* OENG process ABI 1. No host compiler layout or pointer crosses a frame.
 * The guest reads binary stdin, writes binary stdout and closes on CLOSE.
 * Compiled callbacks see their own native words after endian conversion. */
#ifndef OE_NATIVE_GUEST_H
#define OE_NATIVE_GUEST_H
#include <stdint.h>
#include <stdio.h>
#include <string.h>

enum {
    OE_OK = 0, OE_PROTOCOL = 1, OE_METHOD = 2, OE_SHAPE = 3,
    OE_REFUSED = 4, OE_FAILED = 5
};
enum { OE_OPEN = 1, OE_CALL = 2, OE_RESET = 3, OE_CLOSE = 4 };
enum { OE_WORDS = 4096, OE_METHODS = 16, OE_HEADER = 7 };

typedef struct {
    const char *name;
    uint32_t input_words, output_words;
} oe_method;

typedef uint32_t (*oe_query)(const oe_method *, const uint32_t *, uint32_t *);
typedef uint32_t (*oe_lifecycle)(uint32_t);

static inline uint32_t oe_key(const char *s) {
    uint32_t h = UINT32_C(2166136261);
    while (*s) h = (h ^ (uint8_t)*s++) * UINT32_C(16777619);
    return h;
}

static inline float oe_float(uint32_t n) {
    float x;
    memcpy(&x, &n, sizeof x);
    return x;
}

static inline uint32_t oe_word(float x) {
    uint32_t n;
    memcpy(&n, &x, sizeof n);
    return n;
}

static inline int oe_read_words(uint32_t *p, uint32_t n) {
    for (uint32_t i = 0; i < n; ++i) {
        uint8_t b[4];
        if (fread(b, 1, 4, stdin) != 4) return 0;
        p[i] = (uint32_t)b[0] | ((uint32_t)b[1] << 8) |
               ((uint32_t)b[2] << 16) | ((uint32_t)b[3] << 24);
    }
    return 1;
}

static inline int oe_write_words(const uint32_t *p, uint32_t n) {
    for (uint32_t i = 0; i < n; ++i) {
        uint8_t b[4];
        for (uint32_t k = 0; k < 4; ++k) b[k] = (uint8_t)(p[i] >> (k * 8));
        if (fwrite(b, 1, 4, stdout) != 4) return 0;
    }
    return 1;
}

static inline int oe_guest_main(const char *id, const oe_method *methods,
                                uint32_t count, oe_query call, oe_lifecycle event) {
    if (!count || count > OE_METHODS || sizeof(float) != 4) return 1;
    unsigned char enabled[OE_METHODS] = {0};
    uint32_t seq = 0, phase = OE_OPEN;
    uint32_t header[OE_HEADER], input[OE_WORDS], output[OE_WORDS];
    for (;;) {
        if (!oe_read_words(header, OE_HEADER)) return 2;
        const uint32_t op = header[2], token = header[4], words = header[5];
        if (header[0] != UINT32_C(0x474e454f) || header[1] != 1 ||
            header[3] != seq++ || header[6] || words > OE_WORDS) return 2;
        if (!oe_read_words(input, words)) return 2;
        uint32_t status = OE_OK, n = 0;
        if ((op != phase && !(op == OE_CLOSE && phase == OE_RESET)) ||
            (op != OE_CALL && token)) {
            status = OE_PROTOCOL;
        } else if (op == OE_OPEN) {
            if (words < 2 || input[0] != oe_key(id) || input[1] > count ||
                words != 2 + input[1] * 3) status = OE_PROTOCOL;
            for (uint32_t k = 0; status == OE_OK && k < input[1]; ++k) {
                const uint32_t *entry = input + 2 + 3 * k;
                uint32_t i = 0;
                while (i < count && oe_key(methods[i].name) != entry[0]) ++i;
                if (i == count || enabled[i]) status = OE_METHOD;
                else if (entry[1] != methods[i].input_words ||
                         entry[2] != methods[i].output_words ||
                         entry[1] > OE_WORDS || entry[2] > OE_WORDS) status = OE_SHAPE;
                else enabled[i] = 1;
            }
            phase = OE_CALL;
        } else if (op == OE_CALL) {
            uint32_t i = 0;
            while (i < count && oe_key(methods[i].name) != token) ++i;
            if (i == count || !enabled[i]) status = OE_METHOD;
            else if (words != methods[i].input_words) status = OE_SHAPE;
            else {
                n = methods[i].output_words;
                memset(output, 0, n * sizeof *output);
                status = call(methods + i, input, output);
            }
            phase = OE_RESET;
        } else {
            if (words) status = OE_SHAPE;
            phase = OE_CALL;
        }
        if (status == OE_OK && event && op != OE_CALL) status = event(op);
        header[2] = op | UINT32_C(0x80000000);
        header[5] = status == OE_OK ? n : 0;
        header[6] = status;
        if (!oe_write_words(header, OE_HEADER) ||
            !oe_write_words(output, header[5]) || fflush(stdout)) return 2;
        if (status != OE_OK) return 1;
        if (op == OE_CLOSE) return 0;
    }
}
#endif
