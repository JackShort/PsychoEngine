"""Install the local release in a blank project, author a loop and export it.

python3 -B tests/showcase.py /new/path --browser
"""
from pathlib import Path
import argparse
import json
import os
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from build import ROOT, guestbuild, install
from assembly import resolve

SDK = Path(os.environ["ENGINE_HOME"])
sys.path.insert(0, str(SDK/"scripts"))
from author import with_libraries, engine_record


def launch(folder, wheel_presentation=False):
    p = guestbuild.Project(folder)
    revision = install(p)
    package = p.call("plugin.package.test", id="vehicles", examples=True)
    print("Verified local package", package["tests"][0]["passed"], "cases")
    scene = ROOT/"examples/drive.psy"
    source = with_libraries(scene)
    params = dict(gameplay=with_libraries(scene.with_suffix(".game.psy")), modules={})
    if wheel_presentation:
        params["wheelPresentation"]=True
    params["assembly"]=resolve(p,{"preset":"coupe"},"coupe")
    assert params["assembly"]["ok"]
    edit = p.call("script.run", source=source, input=params, requestKey="circuit")
    revision = edit["result"]["revision"]
    interface = scene.with_suffix(".ui")
    ui = json.loads((interface/"config.json").read_text())
    ui["jsx"] = with_libraries(interface/"game.jsx")
    ui["css"] = with_libraries(interface/"game.css")
    revision = p.call("ui.set", base=revision, source=ui, requestKey="gauges")["revision"]
    p.call("workspace.sync", base=revision, requestKey="sync")
    dist = p.export(revision)
    print("Exported", p.build, dist, flush=True)
    report = dict(build=p.build, revision=revision, session=p.session, project=str(p.root),
                  export=str(dist), package=package,
                  runtime=engine_record(p.binary, dist, source, params, ui))
    guestbuild.write(folder/"author.json", report)
    return p, report


def check(p, report):
    rev = report["revision"]
    run = p.call("run.start", revision=rev, seat=0, requestKey="start")["run"]
    rows = []
    t = 0
    route=[
        (20, {}), (120, {"moveY": 1}), (140, {"moveY": 1, "moveX": 0.32}),
        (166, {"moveY": 0.4, "moveX": -0.35}), (225, {"moveY": -1}),
        (255, {"view": 1}), (280, {}), (300, {"reset": 1}), (330, {})]
    for i,(end,levels) in enumerate(route):
        p.call("run.input", run=run, command=dict(action="input", id="input"+str(i), tick=t+1, input=levels),
               expectedTick=0, requestKey="controls"+str(i))
        t=end
    t=0
    for i,(end,levels) in enumerate(route):
        result = p.call("run.step", run=run, ticks=end-t, expectedTick=t, requestKey="step"+str(i))
        assert result["tick"] == end, result
        t = end
        if t==140:
            save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="checkpoint")["snapshot"]
        state = p.call("play.inspect", run=run)["state"]
        rows.append(dict(tick=t, state=state, digest=result["digest"]))
        print(t, str(state)[:240], flush=True)
    assert rows[1]["state"]["speed"]>25 and rows[2]["state"]["contacts"]==4
    assert rows[2]["state"]["roll"]>1 and rows[3]["state"]["roll"]<-1
    assert rows[4]["state"]["speed"]<10 and rows[5]["state"]["view"]==1
    assert rows[-1]["state"]["resets"]==1 and rows[-1]["state"]["speed"]==0
    recording = p.call("run.recording", run=run)["recording"]
    guestbuild.write(p.temp/"recording.json", recording)
    p.call("run.restore",run=run,expectedTick=t,snapshot=save,requestKey="restore")
    replay=p.call("run.step",run=run,ticks=t-140,expectedTick=140,requestKey="repeat")
    assert replay["digest"]==rows[-1]["digest"]
    base = next(p.dist.rglob("world.json")).parent
    env = dict(p.env, TRACE=str(SDK/"target/debug/examples/trace"), CLIENT=str(base))
    output = subprocess.run(["node", SDK/"tests/plugins/trace.mjs", base, p.temp/"recording.json"],
                            text=True, env=env, capture_output=True, timeout=120)
    assert output.returncode == 0, output.stderr[-2000:]
    assert rows[-1]["digest"] in output.stdout
    print(output.stdout)
    guestbuild.write(p.temp/"parity.json", dict(recording=recording["digest"], rows=rows,
                                                 trace=output.stdout.strip()))
    replay=subprocess.run(["node",ROOT/"tests/replay.mjs",base,p.temp/"recording.json",rows[-1]["digest"]],
        env=env,text=True,capture_output=True,timeout=150)
    print("presentation",replay.stdout)
    assert replay.returncode==0,replay.stderr[-1300:]
    guestbuild.write(p.temp/"wheels.json",json.loads(replay.stdout))
    network=p.call("script.run",requestKey="network",source=(ROOT/"tests/late.psy").read_text(),
                   input=dict(build=p.build))["result"]
    print("Network",network["converged"],network["corrections"])
    guestbuild.write(p.temp/"network.json",network)
    return rows


def browser(folder):
    env = dict(os.environ, REPORT=str(folder), FRAMES=str(folder/"captures"))
    subprocess.run([SDK/"scripts/with-env", "node", ROOT/"tests/drive.mjs"], cwd=folder,
                   env=env, timeout=160, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--wheel-presentation", action="store_true", help="Fit the lower body and project the close wheel rig")
    parser.add_argument("--browser", action="store_true")
    parser.add_argument("--reuse", action="store_true")
    parser.add_argument("--skip-trace", action="store_true")
    args = parser.parse_args()
    dest = args.folder.resolve()
    if not args.reuse:
        dest.mkdir(parents=True, exist_ok=True)
        proj, report = launch(dest, args.wheel_presentation)
        if not args.skip_trace:
            check(proj, report)
    if args.browser:
        browser(dest)
