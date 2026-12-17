"""Render both camera angles from an immutable fixture through the public agent API."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import shutil
import subprocess
import sys
import uuid


def read(path):
    return json.loads(path.read_bytes())


def write(path, data):
    path.write_text(json.dumps(data, indent=2, allow_nan=False) + "\n")


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def key():
    return "vfx-bake-" + uuid.uuid4().hex


def clone(source, out):
    if out == source or source in out.parents or out in source.parents:
        raise ValueError("use an independent output directory")
    out.mkdir(parents=True, exist_ok=True)
    if not (out / "project").exists():
        if sys.platform == "darwin":
            subprocess.run(["cp", "-cR", source / "project", out / "project"], check=True)
        else:
            shutil.copytree(source / "project", out / "project")
    for name in ("author.json", "recording.json", "commits.json"):
        dest = out / name
        if dest.exists():
            if sha(dest) != sha(source / name):
                raise ValueError("stale source metadata, choose a fresh output directory")
        else:
            shutil.copyfile(source / name, dest)


def sequence(fps, center=121):
    shots = []
    for index, (name, eye) in enumerate([
            ("front", [0, 1.62, 3.4]), ("angle", [-2.7, 1.7, 3.5]),
            ("return", [0, 1.62, 3.4])]):
        # The first frame center of each shot is an identical source time.
        shots.append(dict(id=name, range=[index * fps, index * fps + (1 if index == 2 else fps)],
                          startTick=center - 30 / fps, speed=1, muteEvents=True,
                          tracks=dict(eye=eye, target=[0, 1.48, 0],
                                      focalMm=36*9/32/math.tan(math.radians(28)))))
    return dict(version=1, title="Gravity study", sensorMm=36, aspect=[16, 9],
                fps=[fps, 1], shutter=3*fps, shots=shots)


def clip_request(client, out, receipt, recording, fps):
    shots = []
    for s in sequence(fps)["shots"]:
        shots.append(dict(id=s["id"], frames=s["range"][1]-s["range"][0],
                          firstCenter=121, eye=s["tracks"]["eye"], target=s["tracks"]["target"],
                          fov=56, muteEvents=True))
    args = dict(expected=receipt["source"]["effect"], params=dict(flow=2),
                dependencies=dict(recording=recording["integrity"], player=receipt["playerSha256"],
                                  release=receipt["release"], plugin=receipt["manifests"]["vfx"]),
                clip=dict(title="Gravity study", fps=fps, shots=shots))
    request = client("plugin.cook", id="vfx", sha256=receipt["release"], method="clip",
                     revision=receipt["revision"], args=args, files=[dict(id="source", document="falls")],
                     requestKey=key())
    clip = request["report"]["clip"]
    if clip["minimumTakeTicks"] > recording["ticks"]:
        raise RuntimeError("clip exceeds take duration")
    if clip["source"]["document"] != receipt["source"]["effect"]:
        raise RuntimeError("editable document mismatch")
    write(out / f"clip-{fps}.json", request)
    return clip["filmPlan"]


def plan_render(client, out, receipt, recording, fps, plan_only, video, authored):
    if authored:
        film = clip_request(client, out, receipt, recording, fps)
    else:
        film = dict(sequence=sequence(fps), preset="review", width=512, height=288,
                    outputs=["png"], passes=[], temporal=3, spatial=1, warmup=2)
    seq = film["sequence"]
    plan = client("film.plan", **film, build=receipt["build"], revision=receipt["revision"],
                  recording=recording, requestKey=key())
    path = out / "project" / plan["root"]
    handle = plan["id"]
    entry = dict(plan=handle, root=plan["root"], sequence=seq, settings=read(path / "plan.json")["settings"])
    write(out / f"plan-{fps}.json", entry)
    print(f"planned {fps} fps at {handle}", flush=True)
    if plan_only:
        return entry
    if not (path / "manifest.json").exists():
        job = client("film.render", plan=handle, requestKey=key())
        while job["state"] in ("queued", "running"):
            job = client("job.wait", job=job["id"], timeoutMs=60000)
        if job["state"] != "succeeded":
            raise RuntimeError(str(job)[:1500])
    verified = client("film.verify", plan=handle)
    replay = client("film.replay", plan=handle, limit=0)
    if not verified["valid"] or not replay["valid"] or not replay["matchesPlan"]:
        raise RuntimeError("verify or sealed replay mismatch")
    entry.update(replay=replay, verification=verified, manifest=sha(path / "manifest.json"))
    if video:
        movie = client("film.encode", plan=handle, format="webm", requestKey=key())
        if not movie["verified"] or movie["decoded"] != 2*fps+1:
            raise RuntimeError(f"movie verification failed {movie}")
        entry.update(movie=movie)
    write(out / f"receipt-{fps}.json", entry)
    print(f"verified {fps} fps with sealed playback", flush=True)
    return entry


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("sdk", type=Path, help="SDK root with scripts/author.py")
    parser.add_argument("source", type=Path, help="folder with project and author.json")
    parser.add_argument("destination", type=Path)
    parser.add_argument("--engine", type=Path)
    parser.add_argument("--fps", nargs="+", type=int, choices=(24, 60), default=[24, 60])
    parser.add_argument("--plan-only", action="store_true")
    parser.add_argument("--from-plugin", action="store_true", help="require installed clip tool")
    parser.add_argument("--package", type=Path, help="local source of the already pinned release")
    parser.add_argument("--no-video", action="store_true")
    args = parser.parse_args()
    src, out = args.source.resolve(), args.destination.resolve()
    clone(src, out)
    sys.path.insert(0, str(args.sdk.resolve() / "scripts"))
    from author import Client
    binary = (args.engine or args.sdk / "engine").resolve()
    client = Client(binary, out / "state")
    client.env.pop("ENGINE_SOCKET", None)
    receipt = read(out / "author.json")
    if args.package:
        package = str(args.package.resolve())
        release = client("plugin.package.inspect", path=package)["release"]
        if release["sha256"] != receipt["release"]:
            raise RuntimeError("package changed after this take was authored")
        client("registry.add", id="source", source=package, requestKey="vfx-bake-registry")
    client.session = client("session.open", project=str(out / "project"),
                            requestKey="open-vfx-cinema")["session"]
    revision = client("session.attach")["revision"]
    if receipt["revision"] != revision:
        raise RuntimeError("expected the authored project revision")
    verified = client("build.verify", build=receipt["build"])
    write(out / "build-verify.json", verified)
    recording = read(out / "recording.json")
    for fps in args.fps:
        plan_render(client, out, receipt, recording, fps, args.plan_only, not args.no_video, args.from_plugin)


if __name__ == "__main__":
    main()
