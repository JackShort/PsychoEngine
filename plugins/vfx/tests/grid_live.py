"""Pair live presentation field readback with guest values and a capture.

Use a public SDK with runtime draw measurement. Run stage PACKAGE OUT
without a browser, then live PACKAGE OUT standard or compact.
"""
import argparse
import json
from pathlib import Path

from birth import save_image, script, workflow
from project import Project, build, key, with_libraries, write

GAME = """return {step(f){
  const s=f.state
  const v=f.extension("vfx").methods
  if(f.tick===1){
    v.play("left",{request:1,seed:7,position:[-.95,0,0],owner:null})
    v.play("right",{request:2,seed:9,position:[.95,0,0],owner:null})
  }
  for(const key of ["left","right","hold","raise","reduce"]){
    if(f.results[key]&&f.results[key].status!==1)throw Error("Rejected "+key)
  }
  if(f.results.left)s.a=f.results.left.handle
  if(f.results.right){
    s.b=f.results.right.handle
    v.comfort("reduce",{handle:s.b,reducedFlash:true})
  }
  if(f.tick===10)v.set("raise",{handle:s.a,param:s.height,value:[.34,0,0,0]})
  if(f.tick===13)v.pause("hold",{handle:s.a})
}}"""


def stage(p):
    example = script(p, workflow(p,"grid","grid.psy"), {})
    effect = example["effect"]
    # Permit slow and busy devices to probe the same fixed-time subject.
    init = effect["emitters"][0]["init"]
    init.update(life=60,velocity=[0,0,0])
    scene = script(p, with_libraries(p.package/"examples/display.psy"),
                   dict(gameplay=GAME,enabled=True,effect=effect))
    p.rev = scene["revision"]
    reference = p.cook("previewDisplay",dict(effect=effect,particle={},emitter="foam",
                       instanceTick=12,params=dict(height=.34)))["report"]
    assert reference["digest"] == scene["digest"]
    public = build(p.client,p.path,p.rev,p.client("plugin.inspect"))
    if p.sdk:
        assert public["playerSha256"] == p.sdk["player"]
    write(p.out/"build.json",dict(release=p.release,source=scene["digest"],
          reference=reference["displaySample"]["grid"]["cells"],**public,**p.sdk))


def live(p,profile):
    game = json.loads((p.out/"build.json").read_bytes())
    assert game["revision"] == p.rev and game["release"] == p.release
    code = (p.package/"examples/probe-live.psy").read_text()
    c = p.client
    def act(op,**args):
        return c("runtime."+op,requestKey=key(),**args)
    instance = act("open",build=game["build"],profile=profile,controls=True,width=640,height=360)["instance"]
    try:
        reader = act("attach",instance=instance)["attachment"]
        ctrl = act("attach",instance=instance,access="control")["attachment"]
        act("input",attachment=ctrl,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=480)])
        for _ in range(20):
            state = c("runtime.query",attachment=reader,parts=["gameplay"])
            if state["stamp"]["tick"] >= 16:
                break
            act("input",attachment=ctrl,actions=[dict(type="wait",ms=140)])
        else:
            raise AssertionError("No live player ticks")
        act("detach",attachment=ctrl)
        controls = state["gameplay"]["state"]
        results = []
        for label,slot,capture in [("paused","a",True),("reduced","b",False)]:
            handle = controls[slot]
            args = dict(document="surf",grid="foam",handle=handle,parameters=["height"],
                        attachment=reader,capture=capture)
            if capture:
                args["measureDraw"] = "glow"
            sample = script(p,code,args)
            write(p.out/f"{profile}-{label}.json",sample)
            d,stamp = sample["profile"],sample["stamp"]
            assert d["instance"] == instance and d["inputBuild"] == game["build"]
            assert d["inputRevision"] == game["revision"] and sample["source"] == game["source"]
            grid = d["grid"]
            assert grid["handle"] == handle and grid["emitter"] == "foam"
            assert grid["tick"] == stamp["tick"] == d["tick"]
            assert grid["frame"] == stamp["gpuFrame"] == d["frame"]
            item = dict(label=label,tick=grid["tick"],frame=grid["frame"],applied=grid["applied"])
            if capture:
                assert grid["applied"] and grid["instanceTick"] == 12 and len(grid["cells"]) == 64
                error = max(abs(a-b) for pair in zip(game["reference"],grid["cells"]) for a,b in zip(*pair))
                assert error < 2e-5
                assert abs(d["observed"]["parameters"]["height"]["value"]["value"][0]-.34) < 1e-6
                coverage = d["drawCoverage"]
                assert coverage["pass"] == "glow" and coverage["positiveWeight"]["pixels"] > 0
                assert coverage["frame"] == grid["frame"] and coverage["tick"] == grid["tick"]
                mask = coverage["image"]
                link = c("artifact.read",id=mask,bytes=1)["metadata"]
                assert link["output"] == sample["artifact"] and link["presentation"]["gpuFrame"] == grid["frame"]
                save_image(p,f"{profile}-coverage.png",mask,coverage["sha256"])
                save_image(p,f"{profile}-color.png",sample["artifact"],link["color"])
                # Coverage belongs to the entire glow draw including both instances.
                item.update(cellMaxAbs=error,wholeGlow=coverage["positiveWeight"])
            else:
                assert not grid["applied"] and grid["reason"] == "reducedFlash" and "cells" not in grid
            results.append(item)
        assert c("session.attach")["revision"] == p.rev
        write(p.out/f"{profile}-results.json",dict(build=game["build"],instance=instance,results=results))
        print(profile,results,flush=True)
    finally:
        act("close",instance=instance)


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("mode",choices=["stage","live"])
    ap.add_argument("package",type=Path)
    ap.add_argument("out",type=Path)
    ap.add_argument("profile",choices=["standard","compact"],nargs="?",default="standard")
    ap.add_argument("--engine",type=Path)
    args = ap.parse_args()
    p = Project(args.package,args.out,args.engine)
    if args.mode == "stage":
        stage(p)
    else:
        live(p,args.profile)
