"""Render moving portal controls on two cameras. Match 24 and 60 Hz shutter times."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil

from project import ScopedClient, ROOT, SDK, key, write


def record(c, build, out):
    scheduled = [(1, {"narrow":1}), (96, {}), (138, {"warm":1}),
                 (161, {"warm":1,"wide":1}), (228, {"warm":1}), (270, {"narrow":1}),
                 (311, {}), (346, {"wide":1}), (398, {})]
    target = out / "take.json"
    if target.exists():
        take = json.loads(target.read_bytes())
        assert [(i["tick"],i["input"]) for i in take["inputs"]] == scheduled
        return take
    run = c("run.start", build=build, seat=0, requestKey=key())["run"]
    for tick, value in scheduled:
        command = dict(id=f"cue-{tick}", action="input", tick=tick, input=value)
        c("run.input", run=run, command=command, expectedTick=0, requestKey=key())
    commits = []
    tick = 0
    for end in range(30, 451, 30):
        step = c("run.step", run=run, ticks=end-tick, expectedTick=tick, requestKey=key())
        state = c("play.inspect", run=run)
        tick = step["tick"]
        if tick != end or step.get("error"):
            write(out / "failure.json", dict(step=step,state=state))
            raise ValueError(f"Replay interrupted at tick {tick}")
        observation = state["state"]["observed"]
        assert observation["errors"] == observation["losses"] == 0
        commits.append(dict(tick=tick, state=state["state"], digest=step["digest"],
                            extension=state["extensions"]["vfx"]))
    assert len({item["state"]["handle"] for item in commits}) == 1
    write(out / "commits.json", commits)
    take = c("run.recording", run=run)["recording"]
    c("run.stop", run=run, expectedTick=tick, requestKey=key())
    return write(target, take)


def sequence(fps):
    # Both frame clocks start at the same central source pose. Exposure is
    # always 1/120 s at 3 * fps degrees, with three centered time samples.
    shots = []
    for i, (name, first, last, lens) in enumerate([
            ("awaken", [-1.51,.23,3.24], [.18,.14,4.35], 24.1),
            ("answer", [1.65,.39,3.41], [-.22,-.21,4.19], 22.6)]):
        start, end = 3*i*fps, 3*(i+1)*fps
        eye = dict(interpolation="cubic", keys=[
            dict(frame=start,value=first), dict(frame=end,value=last)])
        shots.append(dict(id=name, range=[start,end], muteEvents=True,
                          tracks=dict(eye=eye, target=[0,-.04,0], focalMm=lens, exposure=1)))
    return dict(version=1, title="Through the Iris", startTick=62-30/fps, sensorMm=36,
                aspect=[16,9], fps=[fps,1], shutter=3*fps, shots=shots)


def clock(c, out, auth, take, fps, frames, render, video):
    source = dict(sequence=sequence(fps), build=auth["build"], revision=auth["revision"], recording=take)
    settings = dict(width=960,height=540,temporal=3,spatial=1,rays=16,warmup=1,
                    preset="review",outputs=["png"],passes=[])
    if fps == 60:
        settings["frames"] = frames
    plan = c("film.plan", **source, **settings, requestKey=key())
    folder = Path(auth["project"]) / plan["root"]
    handle = plan["id"]
    result = dict(settings=settings,sequence=source["sequence"],root=plan["root"],plan=handle)
    print("Planned", fps, handle, flush=True)
    previous = out / f"plan-{fps}.json"
    if previous.exists():
        cached = json.loads(previous.read_bytes())
        if (cached["plan"] == handle and "exposures" in cached and
                [r["frame"] for r in cached["exposures"]] == frames):
            result["exposures"] = cached["exposures"]
    if render:
        if not (folder / "manifest.json").exists():
            job = c("film.render", plan=handle, requestKey=key())
            while job["state"] in ("queued", "running"):
                job = c("job.wait", job=job["id"], timeoutMs=60000)
            if job["state"] != "succeeded":
                write(out / "render-error.json", job)
                raise RuntimeError(str(job)[:1200])
        check = c("film.verify", plan=handle)
        replay = c("film.replay", plan=handle, limit=0)
        assert check["valid"] and replay["valid"] and replay["matchesPlan"]
        result.update(verification=check, replay=replay,
                      manifest=hashlib.sha256((folder/"manifest.json").read_bytes()).hexdigest())
        print("Verified", fps, handle, flush=True)
        if fps == 24 and video:
            media = c("film.encode", plan=handle, format="mp4", requestKey=key())
            if not media["verified"] or media["decoded"] != 6 * fps:
                raise RuntimeError(str(media)[:800])
            shutil.copyfile(folder/"delivery.mp4", out/"iris.mp4")
            result["delivery"] = media
    if "exposures" not in result:
        result["exposures"] = [c("film.schedule",plan=handle,frame=frame) for frame in frames]
    if render:
        for row in result["exposures"]:
            file = folder / "frames" / (str(row["frame"]).zfill(6) + ".json")
            receipt = json.loads(file.read_bytes())
            assert receipt["schedule"]["beauty"] == row["schedule"]
        result["receiptsMatched"] = len(frames)
    return write(out / f"plan-{fps}.json", result)


def verify(plans, out, take):
    rows = []
    for a,b in zip(*(plan["exposures"] for plan in plans)):
        assert a["take"] == b["take"] == take["integrity"]
        assert a["total"] == b["total"] == 3
        centers = [r["center"]["views"][0]["camera"] for r in (a,b)]
        for field in ("takeTick","eye","target","exposure","focalMm"):
            assert centers[0][field] == centers[1][field]
        for x,y in zip(a["rows"], b["rows"]):
            assert x["state"] == y["state"]
            assert x["shot"] == y["shot"] and x["tick"] == y["tick"]
            assert x["weight"] == y["weight"]
            diff = abs(x["takeTick"] - y["takeTick"])
            assert diff < 1.e-9
            rows.append(dict(shot=x["shot"],frame24=a["frame"],frame60=b["frame"],index=x["index"],
                             tick=x["tick"],time=x["takeTick"],state=x["state"],deltaTicks=diff))
    assert len(rows) == 72
    assert len(set(row["shot"] for row in rows)) == 2
    return write(out / "clock.json", dict(take=take["integrity"],rows=rows,
                maxDeltaTicks=max(r["deltaTicks"] for r in rows)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="portal.py output with pinned project and take")
    parser.add_argument("--engine", type=Path, default=ROOT/"target/release/engine")
    parser.add_argument("--plan-only", action="store_true")
    parser.add_argument("--no-video", action="store_true")
    args = parser.parse_args()
    source = args.source.resolve()
    pins = json.loads((source/"pins.json").read_bytes())
    auth = json.loads((source/"author.json").read_bytes())
    assert hashlib.sha256(args.engine.read_bytes()).hexdigest() == pins["engine"]
    c = ScopedClient(args.engine.resolve(), source/"state")
    assert pins.get("scope","")==c.prefix,"Use the controller that sealed this project"
    if SDK:
        assert hashlib.sha256((SDK/"sdk.json").read_bytes()).hexdigest()==pins["sdk"]
        assert hashlib.sha256((SDK/"target/client/player_bg.wasm").read_bytes()).hexdigest()==pins["player"]
        c.env["ENGINE_HOME"]=str(SDK)
    c.env.pop("ENGINE_SOCKET", None)
    c.session = pins["session"]
    assert c("session.attach")["revision"] == auth["revision"]
    assert auth["release"] == pins["release"]
    assert c("build.verify", build=auth["build"])["verified"] >= 8
    out = source/"motion"
    out.mkdir(exist_ok=True)
    write(out/"identity.json",dict(build=auth["build"],revision=auth["revision"],plugin=auth["release"],
                                   effect=auth["source"]["effect"],player=auth["playerSha256"]))
    take = record(c, auth["build"], out)
    plans = []
    for fps in (24,60):
        frames = [i*fps//4 for i in range(24)]
        plans.append(clock(c, out, auth, take, fps, frames, not args.plan_only, not args.no_video))
    verify(plans, out, take)


if __name__ == "__main__":
    main()
