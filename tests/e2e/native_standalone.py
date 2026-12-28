"""Prove a native typed game can run and replay with no development tools.

    scripts/with-env python3 -B tests/e2e/native_standalone.py [--engine FILE]

Run after scripts/native.sh. ENGINE_NATIVE_PLAYER can name another stock
player with its matching receipt. Both historical and current exports run
outside the project tree, with an empty home and an unavailable compiler.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import fixture


def source(n):
    return """@derive(std.Json)
pub struct State { pub n: i64 = 0i64 }
pub fn step(mut s: State, mut f: pe.Frame) {
    s.n += """ + str(n) + """i64
    f.event("advanced",s.n)
}
"""


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def mac_imports(game, packed):
    """Resolve every non-system Mach-O dependency within the exported game and its ZIP."""
    todo, seen = [game], set()
    while todo:
        binary = todo.pop()
        if binary in seen:
            continue
        seen.add(binary)
        imports = subprocess.check_output(["/usr/bin/otool", "-L", binary], text=True)
        for line in imports.splitlines()[1:]:
            name = line.strip().partition(" (compatibility version")[0]
            if name.startswith(("/System/Library/", "/usr/lib/")):
                continue
            if binary != game and name == "@rpath/" + binary.name:
                continue  # the library's own install name
            assert name == "@loader_path/" + Path(name).name, (binary, name)
            lib = game.with_name(Path(name).name)
            assert lib.is_file() and not lib.is_symlink()
            member, = [path for path in packed.namelist() if Path(path).name == lib.name]
            assert packed.read(member) == lib.read_bytes()
            todo.append(lib)


def authoring(p, revision, label, route):
    run = p.call("run.start", revision=revision, seat=route["seat"], seed=route["seed"],
                 requestKey=f"start-{label}")["run"]
    live = p.call("run.step", run=run, ticks=route["ticks"], expectedTick=0, requestKey=f"end-{label}")
    assert live["tick"] == route["ticks"], live
    return live["digest"]


def packaged(p, out, label, route, other_content=None):
    game = Path(out["executable"])
    assert digest(game) == out["playerSha256"]
    binding = out["gameLibrary"]
    lib = game.with_name(binding["file"])
    assert digest(lib) == binding["sha256"]
    if sys.platform == "darwin":
        subprocess.run(["/usr/bin/codesign", "--verify", "--strict", out.get("app") or game], check=True)
    zip_path = p.root / "dist" / f"{label}.zip"
    with zipfile.ZipFile(zip_path) as packed:
        member, = [s for s in packed.namelist() if Path(s).name == lib.name]
        assert packed.read(member) == lib.read_bytes()
        if sys.platform == "darwin":
            mac_imports(game, packed)
    # The launch folder has neither the original project nor the authoring
    # binary. Every invocation starts its own process and guest.
    dest = p.temp / f"moved-{label}"
    shutil.copytree(Path(out["path"]), dest)
    game = dest / game.relative_to(Path(out["path"]))
    guest = game.with_name(lib.name)
    work = p.temp / f"empty-home-{label}"
    work.mkdir()
    placeholder = work / "cache-disabled"
    placeholder.write_text("regular file")
    missing = work / "missing"
    env = dict(
        HOME=str(work), USERPROFILE=str(work), PATH=str(missing),
        VENOM_BIN=str(missing / "venom"), BLOOD_STD_STORE=str(missing / "std-store"),
        PE_SCRIPT_CACHE=str(placeholder), ENGINE_HOME=str(missing / "engine"),
    )
    for key in ("SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR"):
        if key in os.environ:
            env[key] = os.environ[key]
    instructions = work / "route.json"
    report = work / "report.json"

    def run(body, *args, reject=None):
        instructions.write_text(json.dumps(body))
        report.unlink(missing_ok=True)
        result = subprocess.run(
            [game, *args, "--route", instructions, "--report", report, "--data", work / "data"],
            cwd=work, env=env, capture_output=True, text=True, timeout=90,
        )
        if reject:
            assert result.returncode and reject in (result.stdout + result.stderr), result
            assert not report.exists()
            return
        assert result.returncode == 0, (result.stdout[-1200:], result.stderr[-1200:])
        replay = json.loads(report.read_text())
        assert replay["verdict"] == "pass" and replay["restored"], replay
        assert replay["tick"] == body["ticks"]
        assert replay["digest"] == replay["recording"]["digest"], replay
        assert len(replay["checkpoints"]) == 3 and all(cp["match"] for cp in replay["checkpoints"])
        return replay

    direct = run(route)
    replay = run({**route, "recording": direct["recording"]})
    assert replay["digest"] == direct["digest"]
    if other_content is not None:
        # Project files now name the second program. They cannot select a
        # different native library or trigger a fallback native compilation.
        run(route, other_content, reject="native game source differs")
    real = guest.read_bytes()
    guest.unlink()
    run(route, reject="Missing native game library")
    if os.name != "nt":
        guest.symlink_to(lib)
        run(route, reject="Invalid native game library")
        guest.unlink()
    other = real[:-1] + bytes([real[-1] ^ 1])
    guest.write_bytes(other)
    run(route, reject="native game library differs")
    guest.write_bytes(real)
    assert run(route)["digest"] == direct["digest"]
    assert not missing.exists() and placeholder.read_text() == "regular file"

    lib.write_bytes(other)
    try:
        p.call("export.zip", path=f"dist/{label}", output=f"dist/bad-{label}.zip",
               requestKey=f"bad-{label}", reject="does not belong")
        assert not (p.root / f"dist/bad-{label}.zip").exists()
    finally:
        lib.write_bytes(real)
    print(f"{label} replayed {route['ticks']} ticks without a compiler", flush=True)
    return direct["digest"]


def test(p):
    base = p.call("session.attach")["revision"]
    play = dict(state=dict(n=0), sdk=dict(version=1), controls=dict(move=False, actions=[]))
    first = p.call("scene.patch", base=base, requestKey="one", ops=[
        dict(op="game.set", field="play", value=play), dict(op="script.set", id="game", source=source(1)),
    ])["revision"]
    route = dict(id="standalone", ticks=12, seed=1923, seat=0, commands=[])
    p.export(first)
    before = authoring(p, first, "archive", route)
    second = p.call("scene.patch", base=first, requestKey="seven",
                    ops=[dict(op="script.set", id="game", source=source(7))])["revision"]
    after = authoring(p, second, "current", route)
    assert before != after
    archive = p.call("export.native", build=p.build, path="dist/archive", zip="dist/archive.zip",
                     requestKey="archive")
    current = p.call("export.native", path="dist/current", zip="dist/current.zip",
                     app=sys.platform == "darwin", requestKey="current")
    assert current["gameLibrary"] != archive["gameLibrary"]
    different = (Path(current["app"]) / "Contents/Resources" if current.get("app") else Path(current["path"])) / "content"
    actual_first = packaged(p, archive, "archive", route, different)
    actual_second = packaged(p, current, "current", route)
    assert actual_first != actual_second
    assert (actual_first,actual_second) == (before,after), (actual_first,actual_second,before,after)


if __name__ == "__main__":
    with fixture("standalone-native") as (project, _):
        test(project)
