"""Check static and network distribution from one disposable blank project."""
import gzip
import hashlib
import json
import shutil
from urllib.request import urlopen

from engine_fixture import ROOT, fixture

NAME = "THIRD-PARTY-NOTICES.txt"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def check(p):
    # Keep the real installation, client and all previous builds untouched.
    home = p.temp / "notice-fixture"
    shutil.copytree(ROOT / "web", home / "web", ignore=shutil.ignore_patterns(NAME))
    player = home / "target/client"
    player.mkdir(parents=True)
    if p.client:
        for name in ["player.js", "player_bg.wasm"]:
            shutil.copyfile(p.client / name, player / name)
    else:
        # This test exercises delivery without instantiating a GPU or Wasm.
        (player / "player.js").write_bytes(b"export {}")
        (player / "player_bg.wasm").write_bytes(b"\0asm\1\0\0\0")
    p.env["ENGINE_HOME"] = str(home)
    source = home / "web" / NAME
    p.call("build.plan", reject=NAME)
    original = (ROOT / "web" / NAME).read_bytes()
    assert (ROOT / "LICENSE").read_bytes() in original
    assert b"Copyright (c) 2026 John Osman-Short" in original
    source.write_bytes(original)
    plan = p.call("build.plan")
    app = p.export(plan["revision"])
    entry = json.loads((app / "manifest.json").read_bytes())["files"][NAME]
    assert entry["startup"] is False and "brotli" not in entry
    assert entry["type"] == "text/plain; charset=utf-8"
    assert entry["path"] == f"app-{p.build}/{NAME}"
    assert f'<link rel="license" href="{entry["path"]}">' in (p.dist / "index.html").read_text()
    assert (app / NAME).read_bytes() == original and entry["sha256"] == sha(original)
    compressed = (app / (NAME + ".gz")).read_bytes()
    assert sha(compressed) == entry["gzipSha256"] and gzip.decompress(compressed) == original
    assert entry in p.call("publish.plan", build=p.build)["files"]

    # Identical byte counts and an unchanged project must not mask a new notice.
    revised = original.replace(b"PsychoEngine", b"PSYCHOENGINE", 1)
    assert revised != original and len(revised) == len(original)
    source.write_bytes(revised)
    assert p.call("build.plan")["fingerprint"] != plan["fingerprint"]
    result = p.wait_job(p.call("build.create", requestKey="rebuild")["id"])
    assert result["state"] == "succeeded" and result["build"] != p.build, result
    assert result["result"]["reuse"]["source"] == p.build
    current = p.call("publish.plan", build=result["build"])
    assert any(f["path"].endswith("/" + NAME) and f["sha256"] == sha(revised) for f in current["files"])

    # Network exports use the pinned build, even after a different frontend is installed.
    network = p.call("network.open", build=p.build, requestKey="open-room")["network"]
    try:
        p.call("network.join", network=network, client="alice", seat=0, requestKey="join")
        target = "dist/network"
        p.call("network.export", network=network, path=target, requestKey="network")
        net = p.root / target
        rows = json.loads((net / "manifest.json").read_bytes())["files"]
        for name in [NAME, "ubuntu-font-license.txt", "hack-font-license.txt"]:
            assert rows[name]["sha256"] == sha((app / name).read_bytes())
        for key, options in [("peer", {}), ("game", {"package": target})]:
            host = p.call("network.listen", network=network, clients=["alice"],
                          ttlSeconds=15, requestKey=key, **options)
            with urlopen(host["url"], timeout=5) as page:
                assert f'<link rel="license" href="./{NAME}">' in page.read().decode()
            with urlopen(host["url"] + NAME, timeout=5) as response:
                assert response.headers.get_content_type() == "text/plain" and response.read() == original
        (net / NAME).unlink()
        p.call("network.verify", network=network, path=target, reject=NAME)
    finally:
        p.call("network.close", network=network, requestKey="close-room")

    # Neither a stale same-sized sidecar nor a missing one permits a fresh delivery.
    sealed = p.root / ".engine/builds" / p.build / ("app-" + p.build) / NAME
    sealed.write_bytes(revised)
    p.call("build.verify", build=p.build, reject=NAME)
    sealed.unlink()
    p.call("export.web", build=p.build, path="dist/stale", requestKey="missing", reject=NAME)
    assert not (p.root / "dist/stale").exists()
    print("Browser notices verified", p.build, result["build"])


if __name__ == "__main__":
    with fixture("notices") as (project, _):
        check(project)
