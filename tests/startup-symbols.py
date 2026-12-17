"""Reproduce a shipped Wasm from its linker output and keep a developer symbols copy.

Usage: python3 -B tests/startup-symbols.py PLAYER.WASM CLIENT PRIVATE_OUTPUT
Typical inputs are target/wasm32-unknown-unknown/web/player.wasm and target/client.
The private directory may contain demangled source identifiers. Keep it out of exports.
"""
from pathlib import Path
import argparse
import hashlib
import json
import subprocess


def digest(data):
    return hashlib.sha256(data).hexdigest()


def sections(data):
    if data[:8] != b"\0asm\1\0\0\0":
        raise ValueError("invalid WebAssembly header")

    def read_length(start, end):
        value = 0
        for pos in range(start, min(end, start+5)):
            b = data[pos]
            value |= (b & 127) << (7*(pos-start))
            if b < 128 and value <= 0xffffffff:
                return value, pos+1
        raise ValueError("invalid section length")

    pos = 8
    while pos < len(data):
        start = pos
        kind = data[start]
        length, pos = read_length(start+1, len(data))
        end = pos+length
        if end > len(data):
            raise ValueError("truncated section")
        name = None
        if not kind:
            n, payload = read_length(pos, end)
            if n > end-payload:
                raise ValueError("truncated custom section")
            name = data[payload:payload+n].decode("utf8")
        yield kind, name, data[start:end]
        pos = end


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("linker_output", type=Path)
    p.add_argument("client", type=Path)
    p.add_argument("private", type=Path)
    a = p.parse_args()
    a.private.mkdir(exist_ok=False, parents=True)
    binary = "player_bg.wasm"
    command = ["wasm-bindgen", "--target", "web", "--no-typescript", "--out-name", "player"]
    subprocess.run([*command, "--out-dir", a.private, a.linker_output], check=True)
    full = (a.private/binary).read_bytes()
    shipped = (a.client/binary).read_bytes()
    if (a.private/"player.js").read_bytes() != (a.client/"player.js").read_bytes():
        raise ValueError("the JavaScript bindings changed")
    rows = list(sections(full))
    stripped = full[:8] + b"".join(raw for _, name, raw in rows if name != "name")
    if shipped != stripped or len(full) == len(shipped):
        raise ValueError("expected only a non-empty name section to have been removed")
    result = {
        "bindgen": subprocess.check_output(["wasm-bindgen", "--version"], text=True).strip(),
        "linkerSha256": digest(a.linker_output.read_bytes()), "symbolsSha256": digest(full),
        "shippedSha256": digest(shipped), "bindingsSha256": digest((a.client/"player.js").read_bytes()),
        "symbolsBytes": len(full), "shippedBytes": len(shipped), "removedBytes": len(full)-len(shipped),
        "unchangedSections": [
            {"kind": kind, "name": name, "bytes": len(raw), "sha256": digest(raw)}
            for kind, name, raw in rows if name != "name"
        ],
    }
    (a.private/"symbols.json").write_text(json.dumps(result, indent=2)+"\n")
    print("Names only:", result["removedBytes"], "B; release SHA-256", digest(shipped))


if __name__ == "__main__":
    main()
