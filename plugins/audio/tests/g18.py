#!/usr/bin/env python3
"""Qualify a packaged Audio release with one public CLI and matching web client.

The test uses fresh blank games, game-only muted Web Audio and the sealed player.
It never compiles Rust, loads sample packs, listens to the microphone or changes
shared state. See ../verification.md for the expected evidence and commands.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]
STAGES = ("game","audition","score","events","edit","pulse")


def parse():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--sdk",type=Path,default=os.environ.get("ENGINE_SDK"),
                     help="Sealed SDK root containing sdk.json")
    cli.add_argument("--engine",type=Path,default=os.environ.get("HOST"))
    cli.add_argument("--client",type=Path,default=os.environ.get("CLIENT"))
    cli.add_argument("--package",type=Path,
                     default=os.environ.get("AUDIO_PACKAGE",ROOT/"target/audio-package-09"))
    cli.add_argument("--out",type=Path,required=True,help="New private evidence directory")
    cli.add_argument("--resume",action="store_true",
                     help="Reuse completed phases when software and test fingerprints still match")
    cli.add_argument("--stage",choices=STAGES,help="Run one phase as a diagnostic, never a full pass")
    args = cli.parse_args()
    if not __debug__:
        cli.error("Python assertions are required")
    if not args.sdk and args.engine:
        p = args.engine.resolve()
        for x in (p.parent,p.parent.parent,p.parent.parent.parent):
            if (x/"sdk.json").is_file() and p in (x/"engine",x/"pe",x/"bin/pe",x/"bin/outer-engine",x/"target/release/engine"):
                args.sdk = x
                break
    root = args.sdk.resolve() if args.sdk else Path(os.environ.get("AUDIO_TEST_HOME",ROOT)).resolve()
    if args.sdk:
        if not (root/"sdk.json").is_file():
            cli.error("--sdk must identify a sealed SDK")
        args.engine = root/("pe" if (root/"pe").is_file() else "engine")
        args.client = root/"target/client"
    else:
        args.engine = (args.engine or ROOT/"target/release/engine").resolve()
        args.client = (args.client or ROOT/"target/client").resolve()
    args.out, args.package = args.out.resolve(), args.package.resolve()
    if not args.engine.is_file() or not (args.client/"player_bg.wasm").is_file():
        cli.error("supply an installed host and compatible web client")
    if not (args.package/"plugin.json").is_file():
        cli.error("supply the built Audio package, not its development directory")
    if args.out.is_relative_to(args.package) or (args.sdk and args.out.is_relative_to(root)):
        cli.error("outputs belong outside immutable software roots")
    if args.out.exists() and not args.resume:
        cli.error("choose a fresh --out or --resume the same inputs")
    if args.resume and not (args.out/"progress.json").is_file():
        cli.error("--resume needs a progress.json")
    os.environ["AUDIO_TEST_HOME"] = str(root)
    return args


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def fingerprint(args):
    from agent import fingerprint as binary, HOME, read, PLUGIN
    catalog = read(args.package/"plugin.json")
    assert catalog["id"] == "audio" and catalog["permissions"] == ["audio.dsp"]
    hashes = lambda root, paths: {
        str(x.relative_to(root)):sha(x) for x in sorted(paths) if x.is_file()}
    release = hashes(args.package,args.package.rglob("*"))
    runner = hashes(PLUGIN, [q for q in (PLUGIN/"tests").glob("*")
                             if q.suffix in (".py",".mjs") or q.name == "evidence.json"])
    # Include loose JS and Python in development runs. A sealed run also
    # verifies the SDK's own inventory of the runtime files it consumes.
    resources = hashes(HOME, [
        *list((HOME/"web").rglob("*.mjs")),*list((HOME/"tools/live").rglob("*.mjs")),
        HOME/"scripts/author.py",
        *(HOME/"tests/runtime"/f for f in ("harness.mjs","cinema-mix.mjs")),
        *(HOME/"tests/plugins"/f for f in ("audio.py","gpu_fixture.py","engine_fixture.py",
            "sound-events.mjs","sound-events.py","navigation_sdk.mjs"))])
    identity = dict(engine=binary(args.engine),player=sha(args.client/"player_bg.wasm"),
                    glue=sha(args.client/"player.js"),packageFiles=release,resourceFiles=resources,
                    testFiles=runner,version=catalog["version"])
    if args.sdk:
        sdk = read(HOME/"sdk.json")
        for relative, digest in dict(resources,**{
            ("bin/pe" if "bin/pe" in sdk["files"] else "bin/outer-engine"):identity["engine"],"target/client/player_bg.wasm":identity["player"],
            "target/client/player.js":identity["glue"]}).items():
            assert sdk["files"][relative]["sha256"] == digest, ("unsealed runtime",relative)
        identity.update(sdk=sdk["release"],manifest=sha(HOME/"sdk.json"))
    return identity


def stage(name,args,temp):
    from agent import Project, PLUGIN
    # Host fixtures import their own tools and also provide tests/live.py.
    # Resolve the Audio tests explicitly after loading those helpers.
    local = str(PLUGIN/"tests")
    if local in sys.path:
        sys.path.remove(local)
    sys.path.insert(0,local)
    import checks, pulse, audition, arrange, live
    assert Path(live.__file__).resolve() == PLUGIN/"tests/live.py"
    if name=="events":
        checks.events(temp,args.engine,args.client)
        return
    p = Project(temp,package=args.package,binary=args.engine)
    if name=="edit":
        checks.edit(p,args.client)
    elif name=="pulse":
        pulse.play(p)
    elif name=="audition":
        audition.check(p,args.client)
    elif name=="score":
        arrange.check(p,args.client,browser=True,use_samples=True)
    elif name=="game":
        live.live(p,live.create(p,args.client))
    else:
        raise ValueError(name)


def size(folder):
    total = 0
    for directory,_,files in os.walk(folder,followlinks=False):
        for name in files:
            path = Path(directory)/name
            if path.is_file() and not path.is_symlink():
                total += path.stat().st_size
    return total


def execute(args):
    from agent import read, save
    identity = fingerprint(args)
    path = args.out/"progress.json"
    progress = read(path) if args.resume else dict(inputs=identity,steps={})
    if progress["inputs"] != identity:
        raise ValueError("Inputs changed, choose a new evidence directory")
    save(path,progress)
    for name in ((args.stage,) if args.stage else STAGES):
        if name in progress["steps"]:
            for rel,digest in progress["steps"][name]["files"].items():
                assert sha(args.out/name/rel) == digest, ("changed evidence",name,rel)
            continue
        print("start",name,flush=True)
        start = time.monotonic()
        with tempfile.TemporaryDirectory(prefix=name+"-",dir=args.out) as root:
            temp = Path(root)
            try:
                stage(name,args,temp)
                report = read(temp/"report.json")
                assert report["engineSha256"] == identity["engine"]
                player = report.get("playerSha256") or report.get("stream",{}).get("playerSha256")
                if name=="score":
                    player = report["portable"]["playerSha256"]
                if name!="pulse":
                    assert player == identity["player"]
                if name!="events":
                    assert progress.setdefault("package",report["package"]) == report["package"]
                assert fingerprint(args) == identity, "runtime changed during qualification"
            except BaseException:
                # Preserve a bounded set of failed receipts and their source
                # WAVs for comparison. Never count them as a completed take.
                save_as = Path(tempfile.mkdtemp(prefix=name+"-incomplete-",dir=args.out))
                remaining = 6 * 2**20
                for pattern in ("*.json","*.wav","*.png"):
                    for entry in sorted(temp.glob(pattern)):
                        count = entry.stat().st_size
                        if count <= min(remaining,2**20):
                            shutil.copyfile(entry,save_as/entry.name)
                            remaining -= count
                print("incomplete",name,save_as,file=sys.stderr)
                raise
            evidence = args.out/name
            evidence.mkdir()
            paths = {}
            for entry in sorted(temp.iterdir()):
                if not entry.is_file() or entry.suffix not in {".png",".wav",".json"}:
                    continue
                if entry.name in {"layout.json","graph.json","states.json","listener.json","ended.json"}:
                    continue
                shutil.copyfile(entry,evidence/entry.name)
                paths[entry.name] = sha(entry)
            progress["steps"][name] = dict(seconds=round(time.monotonic()-start,3),
                temporaryBytes=size(temp),files=paths)
            save(path,progress)
        print("verified",name,progress["steps"][name]["seconds"],"s",flush=True)
    if args.stage:
        print("single-stage diagnostic",name)
        return
    assert set(progress["steps"]) == set(STAGES)
    from receipt import summarize
    summary = summarize(args.out,progress)
    save(args.out/"report.json",summary)
    print("G18 passed",args.out/"report.json",flush=True)


if __name__ == "__main__":
    sys.dont_write_bytecode = True
    execute(parse())

