"""Compare PEWALK04 output with Rust and prove warm and cold runs agree."""
from argparse import ArgumentParser
import hashlib
import json
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
import zlib

from levels_stream import ROOT, stream_operations
from engine_fixture import Project


def authored(project):
    ops = stream_operations(goal=[4, 0, 0])
    plan = next(op["value"] for op in ops if op["op"] == "level.configure")
    cells = plan["cells"]
    cells["stream"]["budget"]["navigationCacheKib"] = 512
    cells["stream"]["extent"] = {"min": [-6, 0, -3], "max": [6, 0, 3]}
    for x in range(1, 5):
        plan["scenes"][f"east{x}"] = {}
        cells["origins"][f"east{x}"] = [x, 0, 0]
    call = project.call
    rev = call("scene.patch", base=call("session.attach")["revision"], ops=ops, requestKey="cells")["revision"]
    assert call("level.inspect")["opening"]["budget"]["navigationCacheKib"] == 512
    return rev


def verify_tiles(base):
    data = (base / "navigation.tiles").read_bytes()
    seal = json.loads((base / "manifest.json").read_text())["files"]["navigation.tiles"]
    assert seal["bytes"] == len(data) == 95594
    assert hashlib.sha256(data).hexdigest() == seal["sha256"]
    assert data[:8] == b"PEWALK04"
    # The source key binds to the player's own simulation identity. Compare
    # every other byte, including the checksum, with the Rust export.
    assert hashlib.sha256(data[72:]).hexdigest() == "1e89de530e67dee9c3f0f1b16ee0f0aa177cbfc775132f061eee1321959428cb"
    at = 136
    for x, count in enumerate([1024, 1009, 1019, 1015, 1018]):
        i, j, k, size, n = struct.unpack_from("<iiiII", data, at)
        at += 20
        assert (i, j, k) == (x, 0, 0)
        raw = zlib.decompress(data[at:at + n], -15)
        assert len(raw) == size
        assert len(json.loads(raw)["layers"]["walk"]["columns"]) == count
        at += n
    assert at == len(data)


def route(project, binary, digest):
    root, base = project.temp, project.base
    commands = root / "route.json"
    commands.write_text(json.dumps({"id": "walk", "ticks": 18, "seat": 0, "commands": []}))
    report = root / "report.json"
    argv = [binary, base, "--route", commands, "--report", report, "--data", root / "saves"]
    subprocess.run(argv, env=project.env, check=True, timeout=120)
    result = json.loads(report.read_text())
    assert result["verdict"] == "pass" and result["restored"]
    assert result["status"]["digest"] == digest
    # The outer seal still governs delivery. A byte edit in a sealed game
    # is a packaging failure even though a stale simulation key is harmless.
    path = base / "navigation.tiles"
    original = path.read_bytes()
    try:
        path.write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
        bad = subprocess.run(argv, env=project.env, capture_output=True, text=True, timeout=120)
        assert bad.returncode and "navigation.tiles" in bad.stderr, bad
    finally:
        path.write_bytes(original)


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=ROOT / "target/release/engine")
    parser.add_argument("--client", type=Path, default=ROOT / "target/client")
    parser.add_argument("--native", type=Path)
    args = parser.parse_args()
    args.trace = args.engine
    with TemporaryDirectory(prefix="cooked-navigation-") as scratch:
        project = Project(args, Path(scratch))
        rev = authored(project)
        base = project.export(rev)
        verify_tiles(base)
        digest = project.node(str(ROOT / "tests/e2e/stream-navigation.mjs"), base)
        run = project.call("run.start", revision=rev, seat=0, requestKey="walk")["run"]
        project.call("run.step", run=run, expectedTick=0, ticks=18, requestKey="move")
        rec = project.call("run.recording", run=run)["recording"]
        assert rec["digest"] == digest, (rec["digest"], digest)
        if args.native:
            route(project, args.native.resolve(), digest)
        print("PEWALK04 matched five Rust tiles and replayed 18 ticks", digest)


if __name__ == "__main__":
    main()
