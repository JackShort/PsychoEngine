"""Provide a monotonic profiling clock to the freestanding WebGPU player.

The ordinary freestanding clock is zero. Only the explicitly marked clock leaf
of world.RuntimeMetrics may consult this optional table. No imported functions,
offset changes to existing tables, gameplay callbacks or debug names are needed.
Fail the build if the linker emits an unknown shape for that leaf.
"""
import sys
from pathlib import Path

HEADER = b"\0asm\x01\0\0\0"
TAG = int.from_bytes(b"PE_CLOCK", "big")
EXPORT = b"pe_profile_clock"


def leb(n, signed=False):
    if n < 0:
        raise ValueError("unsigned quantity expected")
    out = bytearray()
    while n >= (64 if signed else 128):
        out.append(128 | (n & 127))
        n >>= 7
    out.append(n)
    return bytes(out)


def number(data, pos=0):
    n = 0
    for shift in range(0, 35, 7):
        b = data[pos]
        pos += 1
        n |= (b & 127) << shift
        if b < 128:
            return n, pos
    raise ValueError("invalid Wasm section length")


def block(content):
    return leb(len(content)) + content


def sections(data):
    if not data.startswith(HEADER):
        raise ValueError("expected WebAssembly 1.0 binary")
    pos = len(HEADER)
    while pos < len(data):
        kind = data[pos]
        size, start = number(data, pos + 1)
        pos = start + size
        if pos > len(data):
            raise ValueError("truncated Wasm section")
        yield kind, data[start:pos]


def leaf(code):
    """Find the exact no-locals, no-arguments i64 clock leaf.

    Release LLVM folds the freestanding clock read to zero. With symbols
    and no optimization the read remains a direct call. In the latter
    case the caller which unmasks the result must not be patched too.
    """
    marker = b"\x42" + leb(TAG, signed=True)
    count, pos = number(code)
    exact = []
    unfolded = {}
    for i in range(count):
        size, begin = number(code, pos)
        end = begin + size
        if end > len(code):
            raise ValueError("truncated Wasm code")
        if size <= 32:
            body = code[begin:end]
            if body == b"\x00" + marker + b"\x0b":
                exact.append((i, pos, end))
            if body.startswith(b"\x00\x10"):
                target, tail = number(body, 2)
                if body[tail:] in (marker + b"\x85\x0b", marker + b"\x85\x0f\x0b"):
                    unfolded[i] = (target, pos, end)
        pos = end
    if pos != len(code):
        raise ValueError("unexpected trailing Wasm code")
    if not exact:
        exact = [(i, start, end) for i, (target, start, end) in unfolded.items()
                 if target not in unfolded]
    if len(exact) != 1:
        raise ValueError(f"expected one marked player profiling clock, found {len(exact)}")
    return exact[0]


def thread_pages(data):
    """The threaded player may import exactly one shared memory and no code."""
    section = dict(sections(data)).get(2, b"\x00")
    prefix = b"\x01\x03env\x06memory\x02\x03"
    if not section.startswith(prefix):
        raise ValueError("threaded player requires only env.memory with a shared maximum")
    minimum, pos = number(section, len(prefix))
    maximum, end = number(section, pos)
    if not minimum or maximum != 65536 or minimum > maximum or end != len(section):
        raise ValueError("invalid shared memory limits")
    return minimum


def with_clock(data, threaded=False):
    parts = list(sections(data))
    content = dict(parts)
    if threaded:
        thread_pages(data)
    elif number(content.get(2, b"\0"))[0] != 0:
        raise ValueError("profile support requires a zero-import player")
    code = content[10]
    index, start, end = leaf(code)
    types = content[3]
    count, pos = number(types)
    if index >= count:
        raise ValueError("missing type for profiling clock")
    for _ in range(index + 1):
        type_id, pos = number(types, pos)
    # A new table has one fixed nullable funcref slot. It never shares
    # function pointers, memory, or an index space with the gameplay module.
    tables = content.get(4, b"\0")
    table_id, pos = number(tables)
    table = leb(table_id)
    content[4] = leb(table_id + 1) + tables[pos:] + b"\x70\x01\x01\x01"
    if not any(k == 4 for k, _ in parts):
        here = next(i for i, (kind, _) in enumerate(parts) if kind == 3)
        parts.insert(here + 1, (4, b""))
    exports = content[7]
    n, tail = number(exports)
    if block(EXPORT) in exports:
        raise ValueError("duplicate profiling clock export")
    content[7] = leb(n + 1) + exports[tail:] + block(EXPORT) + b"\x01" + table
    # table.get 0, ref.is_null, if (result i64) zero else call_indirect
    # through slot 0. Keep the marker XOR paired with the ordinary caller.
    body = (b"\x00\x41\x00\x25" + table + b"\xd1\x04\x7e\x42\x00\x05\x41\x00\x11"
            + leb(type_id) + table + b"\x0b\x42" + leb(TAG, signed=True) + b"\x85\x0b")
    content[10] = code[:start] + block(body) + code[end:]
    return HEADER + b"".join(bytes([kind]) + block(content[kind] if kind else payload)
                             for kind, payload in parts)


if __name__ == "__main__":
    player = Path(sys.argv[1])
    player.write_bytes(with_clock(player.read_bytes(), "--threaded" in sys.argv[2:]))
