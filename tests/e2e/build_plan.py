"""Check per-scene texture pooling and browser admission through the real packer."""
import argparse
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(ROOT / "tests/fixtures"))
from author import Client, await_build, root, workplace  # noqa: E402
from material_depth_assets import tilt_surface  # noqa: E402


def run(engine, out):
    folder = out / "project"
    c = Client(engine, out / "state")
    c("project.create", id="pools", template="blank", path=str(folder), requestKey="new")
    c.session = c("session.open", project=str(folder), branch="main", requestKey="open")["session"]

    def head():
        return c("session.attach")["revision"]

    def plan(name):
        revision = head()
        value = c("build.plan", revision=revision, usage=True)
        (out / f"{name}.json").write_text(json.dumps(value, indent=2, sort_keys=True))
        plain = c("build.plan", revision=revision)
        assert "usage" not in plain and plain["fingerprint"] == value["fingerprint"]
        assert value["revision"] == head() == revision
        assert value["deliverable"] and value["rightsError"] is None
        assert value["target"] == value["budgets"]["target"] == "any"
        assert value["inputs"]["target"] == "webgpu" and value["inputs"]["api"] == 1
        for key in ["player_bg.wasm", "player.js", "transfer.mjs", "transfer.wasm", "arcade.html", "platform.html", "THIRD-PARTY-NOTICES.txt"]:
            assert len(value["inputs"]["client"][key]) == 64
        assert value["limits"]["sceneryVertices"] == value["budgets"]["geometry"]["vertices"] - 500000
        assert value["sourceBytes"] == value["usage"]["source"]["bytes"]
        return value

    first = plan("blank")
    assert first["usage"]["source"] == dict(assets=0, bytes=0, limit=None, over=0, largest=[])
    assert first["usage"]["textures"]["browser"] == dict(needs=0, limit=256)
    assert first["webPortabilityWarnings"] == []

    source = folder / "assets/in/brick.zip"
    source.parent.mkdir(parents=True, exist_ok=True)
    source.write_bytes(tilt_surface())
    grant = dict(author="Fixture", license="CC0-1.0", distribute=True)
    for model in ("tower", "wall"):
        c("models.prepare", base=head(), id=model, requestKey=model,
          geometry=dict(parts=[
              dict(kind="box", translation=[-.55, 0, 0], color="#d09552", roughness=.2, metallic=.9),
              dict(kind="box", translation=[.55, 0, 0], color="#205090", roughness=.7, metallic=.1),
          ]), settings=dict(uv=dict(mode="atlas", padding=4, bake=True)), **grant)
    c("asset.import", base=head(), id="stone", path="assets/in/brick.zip", requestKey="material",
      settings=dict(kind="surface", slot=2015), **grant)
    hidden = plan("unused")
    assert hidden["usage"]["textures"]["unique"] == 1 and not hidden["usage"]["textures"]["models"]
    assert hidden["usage"]["source"]["assets"] == 3
    assert hidden["usage"]["textures"]["browser"] == dict(needs=2016, limit=256)
    c("scene.patch", base=head(), requestKey="show", ops=[
        dict(op="create", id="pair", components=dict(Visual=dict(parts=[
            dict(kind="model", asset="tower"), dict(kind="model", asset="wall"),
        ])))])
    shown = plan("shown")
    assert len({first["fingerprint"], hidden["fingerprint"], shown["fingerprint"]}) == 3
    usage = shown["usage"]
    assert {r["asset"]: r["users"] for r in usage["source"]["largest"]} == {"stone": 1, "tower": 1, "wall": 1}
    t = usage["textures"]
    assert t["unique"] == 2 and t["stored"] == 3 and t["over"] == 0 and t["free"] == 2014, t
    assert t["surfaces"] == dict(assets=["stone"], layers=1)
    assert t["models"] == [dict(asset=x, layers=1, onlyHere=0) for x in ["tower", "wall"]]
    assert t["shared"] == [dict(copies=2, models=["tower", "wall"], layer="tower/0", modelCount=2)]
    assert t["memory"]["texturePoolBytes"] == shown["budgets"]["rendering"]["texturePoolMiB"] * 1048576
    warning, = shown["webPortabilityWarnings"]
    assert "2016 material layers" in warning and "surfaces such as stone (1), tower (1), wall (1)" in warning

    job = await_build(c, c("build.create", revision=head(), requestKey="build"), 1200)
    (out / "build.json").write_text(json.dumps(job, indent=2))
    assert job["state"] == "succeeded", job
    fresh = job["result"]
    sealed = c("export.web", build=fresh["build"], path="dist/existing", requestKey="copy")
    (out / "sealed.json").write_text(json.dumps(sealed, indent=2))
    for result in [fresh, sealed]:
        notice, = (w for w in result["warnings"] if isinstance(w, dict) and w["kind"] == "browser_material_layers")
        assert notice["limit"] == 256 and notice["scenes"] == [dict(scene="initial", layers=2016)]
        assert ("come from" in notice["message"]) == (result is fresh)
    print("Verified whole-project budgets, sparse slots, pooled maps and both export warnings.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "build-plan-") as path:
        run(args.engine, path)
