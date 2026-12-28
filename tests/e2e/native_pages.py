"""Cook, photograph and play a scene with more geometry pages than a browser holds.

Dense sheets, each a model of its own, stand in two walls, one in front of the
camera and one behind it. Small pages take the scene past the 1,024 of a browser:

- With `target: "web"`, some sheets keep conventional levels. The build must name each
  of them, and say that a desktop game can lift the limit.
- For the desktop alone, every sheet has clusters and the build says nothing.
  The web export must refuse the build and name its target.
- The native preview worker photographs both walls with a pool that holds the
  scene, with one that holds a single wall, and with one too small for even that.
  The first two must give the same pictures. The last must be coarser and closed.
- The exported desktop game looks at both walls through the pool for one wall.
  It must show what the preview shows it can.

Needs scripts/native.sh and scripts/build.sh. Look at the pictures in the output
folder too.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, await_build, root  # noqa: E402
from dense_geometry import dense  # noqa: E402
from geometry_pool import BACK, FRONT, MIB, differ, look, platform, wait  # noqa: E402

BROWSER_PAGES = 1024
WALLS = dict(front=FRONT, back=BACK)


def sheets(c, stage, revision, count, density):
    """Import the sheets and place half of them on each side."""
    (stage / "assets").mkdir(exist_ok=True)
    names = [f"sheet{k}" for k in range(count)]
    # A few more columns each, so that no two models are the same.
    with ThreadPoolExecutor(6) as pool:
        list(pool.map(lambda k: dense(stage / f"assets/{names[k]}.glb", density + 2 * k, density * 4 // 5), range(count)))
    ops = []
    for k, name in enumerate(names):
        revision = c("asset.import", base=revision, id=name, path=f"assets/{name}.glb", author="Engine test",
                     license="Original generated fixture", distribute=True, requestKey="import-" + name,
                     settings=dict(visual=True, triangles=500000, clustered=dict(pageKiB=32)))["revision"]
        side = k % (count // 2)
        at = [(side % 4 - 1.5) * 8.1, .1 + side // 4 * 4.1, -14 if k < count // 2 else 26]
        ops.append(dict(op="create", id=name, at=at, components={"Visual": dict(kind="model", asset=name)}))
    return names, revision, ops


def budgets(pool, target=None):
    value = dict(rendering=dict(tier="high", texturePoolMiB=64, geometryPoolMiB=pool, shadowPoolMiB=512))
    return dict(op="game.set", field="budgets", value=dict(value, target=target) if target else value)


def build(c, revision, key):
    began = time.monotonic()
    done = await_build(c, c("build.create", revision=revision, requestKey=key), 900)
    assert done["state"] == "succeeded", done
    print(key, "built in", round(time.monotonic() - began), "s", flush=True)
    return done["result"]


def named(result):
    """The build's one warning about clusters, or None."""
    found = [w for w in result.get("warnings") or [] if w["kind"] == "models_not_clustered"]
    assert len(found) < 2, found
    return found[0] if found else None


def play(executable, steps, out, size):
    out.mkdir(parents=True, exist_ok=True)
    (out / "script.json").write_text(json.dumps([
        wait(20), platform("frameLimit", hz=60), platform("resolution", scale=1),
        platform("start"), {"wait": {"phase": "playing"}}, *steps, {"exit": True}]))
    run = subprocess.run([executable, "--profile", "standard", "--size", size, "--audio", "null",
                          "--data", str(out / "data"), "--script", str(out / "script.json")],
                         capture_output=True, text=True, timeout=300, cwd=out)
    assert not run.returncode, run.stderr[-3000:]
    rows = {}
    for name in [s["inspect"] for s in steps if "inspect" in s]:
        state = json.loads((out / name).read_text())
        assert not state["errors"], state["errors"]
        rows[Path(name).stem] = state["metrics"]["graphics"]
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--size", default="960x540")
    parser.add_argument("--sheets", type=int, default=16)
    parser.add_argument("--density", type=int, default=76, help="columns of each sheet's halves")
    args = parser.parse_args()
    out = args.out.resolve() if args.out else Path(tempfile.mkdtemp(dir=root / "target", prefix="native-pages-"))
    out.mkdir(parents=True, exist_ok=True)
    stage = out / "project"
    c = Client(args.engine.resolve(), out / "state")
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    names, revision, placed = sheets(c, stage, opened["revision"], args.sheets, args.density)
    patch = lambda base, key, *ops: c("scene.patch", base=base, ops=list(ops), requestKey=key)["revision"]
    revision = patch(
        revision, "scene",
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        budgets(512, "web"),
        dict(op="script.set", id="game", source='@deterministic\npub fn step(_state: str, input: str) -> Result<str, str> {\n    let ci = std.json.Cursor.new(input)\n    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }\n    .Ok("{\\"state\\":{\\"n\\":${tick}}}")\n}\n'),
        dict(op="ui.set", source=dict(version=1, css="", jsx="""
function view(u){return u.game.phase==="playing"?<screen/>:<screen><button id="begin" autofocus onPress="begin">Start</button></screen>}
function handle(e){if(e.action==="begin")command("start")}""")),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=FRONT["eye"])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=FRONT["target"], fov=FRONT["fov"])),
        *placed)

    # For browsers their page limit holds, and the build says who missed out.
    warning = named(build(c, revision, "web"))
    assert warning, "The scene fits a browser. Raise --density."
    missed = {row["asset"]: row for row in warning["models"]}
    print("For browsers:", warning["message"], flush=True)
    assert 0 < len(missed) == warning["count"] < len(names) and set(missed) < set(names), warning
    for row in missed.values():
        assert row["reason"] == "page budget" and str(BROWSER_PAGES) in row["message"] and row["scenes"] == ["initial"], row
        assert 'game.budgets.target to "native"' in row["hint"], row

    # The desktop alone.
    revision = patch(revision, "native", budgets(512, "native"))
    native = build(c, revision, "native")
    assert named(native) is None, named(native)
    try:
        c("export.web", build=native["build"], path="dist/web", requestKey="web")
        raise AssertionError("The web export took a build for the desktop alone")
    except RuntimeError as error:
        assert "export.native" in str(error), error

    shot = dict(views=[*WALLS.values()], profile="standard", resolution=[int(n) for n in args.size.split("x")], tick=0, backend="native")

    def capture(name, pool):
        nonlocal revision
        revision = patch(revision, "pool-" + name, budgets(pool, "native"))
        result = c("render.capture", revision=revision, requestKey="shot-" + name, **shot)
        assert result["backend"] == "native", result["backend"]
        return result, Path(result["previews"][0])

    whole, whole_picture = capture("whole", 512)
    assert "geometryPages" not in whole, whole["geometryPages"]

    # The export of the same scene tells how much it holds.
    exported = lambda key: c("export.native", build=build(c, revision, key)["build"], path="dist/" + key, requestKey="export-" + key)
    first = exported("roomy")
    scenery = json.loads(next(Path(first["path"]).rglob("scenery.json")).read_text())
    assert scenery["visuals"].get("hierarchy") and not scenery["visuals"].get("conventional"), scenery["visuals"].get("conventional")
    pages = [p for p in scenery["pages"] if p["id"] >= 32]
    # Blocks of 256 bytes, a word per triangle and one more for every 256 of them.
    held = sum(p["visualBlocks"] * 256 + p["visualIndices"] // 3 * 4 + -(-p["visualIndices"] // 768) * 4 for p in pages) / MIB
    print("For the desktop alone:", len(pages), "pages,", round(held), "MiB", flush=True)
    assert len(pages) > BROWSER_PAGES, len(pages)

    one, few = round(held * .62), max(1, round(held * .06))
    single, single_picture = capture("single", one)
    second = exported("single")
    tight, tight_picture = capture("tight", few)
    print("One wall fits:", json.dumps(single["geometryPages"]), "\nNone fits:", json.dumps(tight["geometryPages"]), flush=True)
    for row in single["geometryPages"]:
        assert row["settled"] and row["missingPages"] == 0 and row["errorScale"] == 1 and row["residentPages"] < len(pages), row
    assert any(row["pages"] > 0 for row in single["geometryPages"]), single["geometryPages"]
    assert all(row["errorScale"] > 1 for row in tight["geometryPages"]), tight["geometryPages"]
    change = dict(single=differ(whole_picture, single_picture), tight=differ(whole_picture, tight_picture))
    print("Pictures against the whole scene (mean difference, share of far pixels):", change, flush=True)
    assert change["single"][0] < .5 and change["single"][1] < .001, change
    assert change["single"][0] < change["tight"][0] and change["tight"][1] < .02, change

    rows = play(second["executable"], [s for name, lens in WALLS.items() for s in look(name, lens, 300, streamed=True)]
                + look("front-again", FRONT, 300, streamed=True), out / "played", args.size)
    for name, g in rows.items():
        pool, cut = g["memoryPools"]["geometry"], g["geometry"]["visuals"]["refinement"]["latest"]
        print(name, json.dumps(dict(limit=round(pool["limit"] / MIB), used=round(pool["used"] / MIB, 1), evictions=pool["evictions"],
              scale=pool["errorScale"], misses=cut["pageMisses"], triangles=cut["indices"] // 3)), flush=True)
        # After a cut the player waits ten seconds before it tries the last step to 1.
        assert pool["used"] <= pool["limit"] and pool["errorScale"] < 1.1 and cut["pageMisses"] == 0, (name, pool, cut)
    again = differ(out / "played/front.png", out / "played/front-again.png")
    assert rows["front-again"]["memoryPools"]["geometry"]["evictions"] > 0 and again[1] < .001, (again, rows["front-again"]["memoryPools"])
    (out / "report.json").write_text(json.dumps(dict(pages=len(pages), mib=held, missed=sorted(missed), change=change,
        single=single["geometryPages"], tight=tight["geometryPages"], played={k: g["memoryPools"]["geometry"] for k, g in rows.items()}), indent=1))
    print("Native pages passed:", out)


if __name__ == "__main__":
    main()
