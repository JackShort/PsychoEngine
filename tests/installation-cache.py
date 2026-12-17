"""Compare first-time exports from a sealed kit with and without its prepared player."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from types import SimpleNamespace

from engine_fixture import Project


def digest(data):
    return hashlib.sha256(data).hexdigest()


def measure(base, source, prepared):
    stage = base / ("installed" if prepared else "unprepared")
    stage.mkdir()
    home = stage / "kit"
    # Never patch the source installation or reuse a previous controller.
    def exclude(path, names):
        if Path(path) == source / "target/client" and not prepared:
            return ["player.transfer"]
        return []
    shutil.copytree(source, home, ignore=exclude, symlinks=True)
    launcher = home / "pe"
    p = Project(SimpleNamespace(engine=launcher, client=None, trace=launcher), stage)
    record = source / "target/client/player.transfer"
    installed = home / "target/client/player.transfer"
    cache = stage / "sessions/transfer-cache/player.bin"
    assert installed.exists() == prepared and not cache.exists()
    rev = p.call("session.attach")["revision"]
    start = time.monotonic()
    p.export(rev)
    export_ms = round((time.monotonic() - start) * 1000, 3)
    assert cache.exists() != prepared
    assert (installed if prepared else cache).read_bytes() == record.read_bytes()
    entries = {f.relative_to(p.dist).as_posix(): digest(f.read_bytes())
               for f in sorted(p.dist.rglob("*")) if f.is_file()}
    assert not any(name.endswith("player.transfer") for name in entries)

    def warm(path):
        begin = time.monotonic()
        answer = subprocess.check_output(
            [launcher, "cache", "warm"], cwd=stage, env=dict(p.env, ENGINE_STATE=str(path)), timeout=300)
        return json.loads(answer), round((time.monotonic() - begin) * 1000, 3)

    cold, first_ms = warm(stage / "independent")
    held, second_ms = warm(stage / "independent")
    assert cold["origin"] == ("installation" if prepared else "encoder")
    assert held == dict(cold, origin="installation" if prepared else "controller")
    assert (stage / "independent/transfer-cache/player.bin").exists() != prepared
    compressed = next(p.dist.rglob("player_bg.wasm.br"))
    assert record.read_bytes()[-cold["streamBytes"]:] == compressed.read_bytes()
    assert cold["playerSha256"] == digest(compressed.with_suffix("").read_bytes())
    assert cold["streamSha256"] == digest(compressed.read_bytes())
    return dict(revision=rev, build=p.build, files=len(entries), firstExportMs=export_ms,
                independentMs=[first_ms, second_ms], origins=[cold["origin"], held["origin"]],
                player={k: v for k, v in cold.items() if k != "origin"}), entries
def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sdk", type=Path)
    args = parser.parse_args()
    sdk = args.sdk.resolve(strict=True)
    assert __debug__ and (sdk / "sdk.json").is_file() and (sdk / "target/client/player.transfer").is_file()
    with tempfile.TemporaryDirectory(prefix="first build ") as base:
        left, a = measure(Path(base), sdk, True)
        right, b = measure(Path(base), sdk, False)
        for key in ["revision", "build", "player"]:
            assert left[key] == right[key], (key, left[key], right[key])
        assert a == b, [k for k in set(a) | set(b) if a.get(k) != b.get(k)]
        print(json.dumps(dict(sdk=digest((sdk / "sdk.json").read_bytes()),
                              installed=left, unprepared=right, identicalFiles=len(a),
                              filesDigest=digest(json.dumps(a, sort_keys=True).encode()),
                              note="One local cold comparison. Times include process launch and shared load."), indent=2))


if __name__ == "__main__":
    main()
