"""Generate/check the public C header against the Rust guest and host layout."""
from pathlib import Path
import argparse, re

SDK = Path(__file__).resolve().parents[1] / "sdk/simulation"
HEAD = """/* Generated from sdk/simulation/types.rs and mod.rs by tests/extensions_header.py.
 * Portable C11 / C++11 simulation-v2 guest interface. All records use
 * little-endian four-byte words. Pointers address guest memory only. */
#ifndef PSY_V2_H
#define PSY_V2_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#define PSY_V2_ASSERT static_assert
#else
#define PSY_V2_ASSERT _Static_assert
#endif
#if defined(__wasm32__)
#define PSY_V2_IMPORT(n) __attribute__((import_module("psy_v2"), import_name(#n)))
#define PSY_V2_EXPORT(n) __attribute__((export_name(#n)))
#else
#define PSY_V2_IMPORT(n)
#define PSY_V2_EXPORT(n)
#endif

static inline uint32_t psy_key(const char *utf8) {
    uint32_t value = 2166136261u;
    for (; *utf8; ++utf8) value = (value ^ (uint8_t)*utf8) * 16777619u;
    return value;
}
"""
FOOT = """
/* The tag occupies the high byte. Offsets and lengths count complete
 * elements. Return an invalid tag on overflow so the host rejects it. */
static inline uint32_t psy_range(uint32_t kind, uint32_t start, uint32_t count) {
    if (kind < PSY_RANGE_F32 || kind > PSY_RANGE_ENTITY ||
        start > 1024u || count > 1024u - start) return UINT32_MAX;
    return (kind << 24) | (start << 12) | count;
}

/* Replace a declared array with count complete elements and a zero tail.
 * Use a readable packed payload of count * element-width words, or NULL
 * for count=0. Incompatible types, bounds or zero tails abort the call. */
static inline int32_t psy_set_prefix(uint32_t entity, uint32_t component, uint32_t field,
                                     uint32_t kind, const void *src, uint32_t count) {
    return psy_v2_set_prefix(entity, component, field, (uintptr_t)src, psy_range(kind, 0, count));
}

/* selection=0 denotes a full field. psy_range never returns zero. */
typedef PsyReadRequest PsyRead;
static inline uint32_t psy_get_batch(const PsyRead *rows, uint32_t count) {
    return (uint32_t)psy_v2_get_batch((uintptr_t)rows, count, 0, 0, 0);
}

/* Define step in the guest. Define state_ptr when stateBytes is nonzero. */
PSY_V2_EXPORT(step) int32_t step(uint32_t token);
PSY_V2_EXPORT(state_ptr) uintptr_t state_ptr(void);
#undef PSY_V2_IMPORT
#undef PSY_V2_ASSERT
#ifdef __cplusplus
}
#endif
#endif
"""

def header():
    src = (SDK / "types.rs").read_text()
    out = [HEAD]
    for n,v in re.findall(r"pub const (\w+)\s*:\s*u32\s*=\s*([^;]+);",src):
        out.append(f"#define PSY_{n} {v}u" if v.isdigit() else f'#define PSY_{n} (psy_key("@terrain"))')
    for name, body in re.findall(r"record!\((\w+)\s*\{([^}]+)\}\);",src,re.S):
        out.append(f"\ntypedef struct Psy{name} {{")
        size = 0
        for field in body.strip().strip(",").split(","):
            n,t = field.replace(" ","").strip().split(":")
            kind,*count = t.strip("[]").split(";")
            size += 4 * (int(count[0]) if count else 1)
            prefix = {"f32":"float","u32":"uint32_t","i32":"int32_t"}[kind]
            out.append(f"    {prefix} {n}" + (f"[{count[0]}]" if count else "") + ";")
        out.append(f"}} Psy{name};")
        out.append(f'PSY_V2_ASSERT(sizeof(Psy{name}) == {size}, "Psy{name} layout");')
    out.append("")
    names = re.findall(r'(\w+)\s*:\s*"psy_v2_\1"',(SDK/"mod.rs").read_text())
    assert len(names)>=18
    for name in names:
        out.append(f"PSY_V2_IMPORT({name}) int32_t psy_v2_{name}(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);")
    out.append(FOOT)
    return "\n".join(out)

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--write",action="store_true")
    args=parser.parse_args()
    path=SDK/"psy_v2.h"
    if args.write:
        path.write_text(header())
    assert path.read_text()==header(), "regenerate the C SDK header via --write"

