"""Public agent proof. All writes go to the private clone created by cinema.py."""
import argparse
from base64 import b64decode
from hashlib import sha256
from pathlib import Path
import sys
from cinema import read, write, key

HERE = Path(__file__).resolve().parent


def artifact(client, desc):
    parts = bytearray()
    while len(parts) < desc["bytes"]:
        row = client("artifact.read", id=desc["id"], bytes=262144, offset=len(parts))
        chunk = b64decode(row["data"], validate=True)
        assert chunk and row["offset"] == len(parts)
        parts.extend(chunk)
    assert len(parts) == desc["bytes"]
    if "sha256" in desc.get("metadata", {}):
        assert sha256(parts).hexdigest() == desc["metadata"]["sha256"]
    return bytes(parts)


def atlas(c, folder, receipt, take, seal):
    controls = dict(build=receipt["build"], seed=take["seed"], commands=take["inputs"],
                    sourceDigest=receipt["source"]["effect"], document="falls",
                    player=receipt["playerSha256"], buildSeal=seal["manifestSha256"],
                    release=receipt["release"], params=dict(flow=2), requiredPasses=["sprite"],
                    asset=dict(id="atlassix", author="VFX study", license="Local proof only"),
                    atlas=dict(camera=dict(eye=[0,1.62,3.4], target=[0,1.48,0], fov=56),
                               width=256, height=144, firstCenter=121, fps=12, frameCount=6,
                               columns=3, padding=3, anchor=[.5,.9], alpha="opaque", loop=[0,6]))
    try:
        program = (HERE / "atlas.psy").read_text()
        try:
            negative = {**controls, "requiredPasses":["absent"],
                        "atlas":{**controls["atlas"], "frameCount":1, "columns":1, "loop":[0,1]}}
            c("script.run", source=program, input=negative, requestKey=key())
        except RuntimeError as err:
            assert "Required VFX pass unavailable" in str(err), err
        else:
            raise AssertionError("required pass was missing")
        assert c("session.attach")["revision"] == receipt["revision"]
        config = controls["atlas"]
        samples = [dict(tick=t, camera=config["camera"], label=f"Tick {t}") for t in range(121,147,5)]
        control = c("render.sweep", build=receipt["build"], revision=receipt["revision"],
                    profile="standard", jitter=False, warmup=2, resolution=[256,144], columns=3,
                    gpuRanges=[dict(plugin="vfx",resource="counters",offset=0,bytes=96)],
                    series=[dict(seed=take["seed"], seat=0, samples=samples,
                                 commands=[dict(action="input",tick=1,input=dict(close=1))])],
                    requestKey=key())
        result = c("script.run", source=program, input=controls, requestKey=key())["result"]
    finally:
        c("render.close")
    assert result["asset"]["revision"] != receipt["revision"]
    assert result["asset"]["details"]["asset"]["distribute"] is False
    assert result["revision"] == receipt["revision"]
    meta = result["metadata"]
    assert meta["cameraDependent"] and meta["frameCount"] == 6
    assert meta["source"]["document"] == receipt["source"]["effect"]
    assert meta["source"]["dependencies"]["buildSeal"] == seal["manifestSha256"]
    assert meta == c("artifact.read", id=result["files"]["metadata"]["id"])["data"]
    (folder / "atlas-manifest.json").write_bytes(artifact(c, result["files"]["metadata"]))
    png = artifact(c, result["files"]["atlas"])
    assert sha256(png).hexdigest() == meta["sha256"]
    (folder / "agent-atlas.png").write_bytes(png)
    write(folder / "agent-atlas.json", result)
    write(folder / "agent-control.json", control)
    for index, tile in enumerate(result["tiles"]):
        blob = artifact(c, c("artifact.read", id=tile["image"], bytes=1))
        assert sha256(blob).hexdigest() == meta["frames"][index]["sha256"] == tile["sha256"]
        assert tile["tick"] == meta["frames"][index]["takeTick"]
        (folder / f"agent-source-{index}.png").write_bytes(blob)
        closed = control["tiles"][index]
        assert closed["checks"][0]["words"][2] == 0
        assert closed["tick"] == tile["tick"] and closed["lens"] == tile["lens"]
        empty = artifact(c, c("artifact.read", id=closed["image"], bytes=1))
        assert sha256(empty).hexdigest() == closed["sha256"]
        (folder / f"agent-closed-{index}.png").write_bytes(empty)
    print("agent atlas", meta["size"], result["cost"], flush=True)


def compare_cache(c, folder, receipt, take, seal):
    reference = folder / "capture-standard"
    compact = folder / "capture-compact"
    live = (reference / "cache.bin").read_bytes()
    assert live == (compact / "cache.bin").read_bytes()
    manifest = read(reference / "cache.json")
    assert manifest["sha256"] == sha256(live).hexdigest()
    assert manifest["source"]["release"] == receipt["release"]
    dependencies = dict(release=receipt["release"], recording=take["integrity"],
                        player=receipt["playerSha256"], buildSeal=seal["manifestSha256"])
    opts = dict(expected=receipt["source"]["effect"], seconds=(take["ticks"]-1)/60, params=dict(flow=2),
                dependencies=dependencies, cache=dict(tickOffset=1))
    def cook(a):
        return c("plugin.cook", id="vfx", method="bake", sha256=receipt["release"],
                 args=a, revision=receipt["revision"], files=[dict(id="source", document="falls")],
                 requestKey=key())

    pages = []
    first = 2  # The initial handle request occupies tick 1.
    while opts["cache"] is not None:
        result = cook(opts)
        page = result["report"]["bake"]
        assert not page["cameraDependent"] and page["stride"] == 80
        assert page["source"]["dependencies"] == dependencies
        data = artifact(c, result["files"]["cache"])
        assert sha256(data).hexdigest() == page["sha256"]
        for frame in page["rows"]:
            assert frame["tick"] == first
            committed = manifest["rows"][first-1]
            assert committed["tick"] == first and committed["length"] == frame["length"]
            s, d, n = frame["offset"], committed["offset"], frame["length"]
            assert data[s:s+n] == live[d:d+n], f"guest vs GPU rows differ at tick {first}"
            first += 1
        print("verified page", page["startStep"], page["count"], result["cost"]["fuel"], flush=True)
        pages.append({k:page[k] for k in ["startStep","count","sha256","bytes","bounds","digest"]}
                     | dict(fuel=result["cost"]["fuel"],artifact=result["files"]["cache"]["id"]))
        if page["next"] is None:
            break
        opts["cache"] = page["next"]
    assert first == take["ticks"]+1
    opts["expectedBake"] = pages[-1]["digest"]
    opts["dependencies"] = {**dependencies, "recording":"0"*64}
    try:
        cook(opts)
    except RuntimeError as err:
        assert "stale" in str(err), err
    else:
        raise AssertionError("changed dependency was accepted")
    write(folder / "agent-cache.json", dict(source=dependencies, pages=pages, staleRejected=True,
         firstTick=2, lastTick=first-1, matchedBytes=len(live), sha256=manifest["sha256"]))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("sdk", type=Path)
    parser.add_argument("folder", type=Path, help="private cinema output directory")
    parser.add_argument("--engine", type=Path)
    parser.add_argument("--only", choices=["cache","atlas"])
    args = parser.parse_args()
    sys.path.insert(0, str(args.sdk.resolve() / "scripts"))
    from author import Client
    folder = args.folder.resolve()
    c = Client((args.engine or args.sdk / "engine").resolve(), folder / "state")
    c.env.pop("ENGINE_SOCKET", None)
    receipt = read(folder / "author.json")
    take = read(folder / "recording.json")
    seal = c_session(c, folder, receipt)
    if args.only != "atlas":
        compare_cache(c, folder, receipt, take, seal)
    if args.only != "cache":
        atlas(c, folder, receipt, take, seal)


def c_session(c, folder, receipt):
    opened = c("session.open", project=str(folder / "project"), revision=receipt["revision"],
               capabilities=["read","stage","commit","execute"], requestKey=key())
    c.session = opened["session"]
    assert opened["revision"] == receipt["revision"] and opened["branch"] != "main"
    seal = c("build.verify", build=receipt["build"])
    assert seal["manifestSha256"] == read(folder / "build-verify.json")["manifestSha256"]
    return seal


if __name__ == "__main__":
    main()
