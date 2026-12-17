"""Export the same free-motion sailing example with or without a weather guest."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
HERE=Path(__file__).resolve().parent
PLUGIN=HERE.parents[1]/"plugins"/"ocean"
sys.path.insert(0,str(PLUGIN/"tests"))
from scenes import passage,native,input_path
import guestbuild as gb
import assemble

def sources():
    body=passage()
    first=body.index("const installed=await")
    last=body.index("const result=await",first)
    body=body[:first]+"""
let installed=stage
for(const item of ctx.input.releases){
 installed=await call("plugin.package.install",{...item,base:installed.revision,
                       requestKey:ctx.task+"/add/"+item.id})
}
"""+body[last:]
    script=(PLUGIN/"examples/passage.game.psy").read_text()
    script=script[:script.index("return {step}")].replace("function step(f)","function crossing(f)")
    return body,script+(HERE/"bank.psy").read_text()
def build(out, weather, quick):
    out.mkdir(parents=True)
    selected=["ocean"]+["atmosphere"]*weather
    with gb.sandbox() as p:
        rev=assemble.script(p, selected,*sources())
        order=p.call("plugin.inspect",revision=rev)["gpuOrder"]
        if weather:
            passes=order["passes"]
            assert passes.index("atmosphere.stormResolve")<passes.index("ocean.surfaceDraw")
            assert passes.index("ocean.sprayDraw")<passes.index("atmosphere.stormDraw")
        if quick:
            r=p.call("run.start",revision=rev,requestKey="begin")
            step=p.call("run.step",run=r["run"],expectedTick=0,ticks=26,requestKey="advance")
            assert step["tick"]==26, step.get("failure")
            state=p.call("play.inspect",run=r["run"])["state"]
            print(state)
            return
        dist=p.export(rev)
        commands,marks=input_path("passage")
        marks=sorted(set(marks+[242,253]))
        states=native(p,"passage",commands,marks,"passage")
        for s in states:
            row=s["state"]
            assert row["rejected"]==0,row
            assert row["weatherOwner"]==("atmosphere" if weather else "script")
            if weather:assert row["sourceTick"]==s["tick"]-1 and row["sourceActive"]
        if weather:
            assert states[0]["state"]["localRain"]==0
            assert states[-1]["state"]["localRain"]>.6
        data=dict(build=p.build,gpuOrder=order,commands=commands,checkpoints=states,routes={},
             weather=weather,lock=p.call("plugin.package.list")["lock"],revision=rev)
        gb.write(out/"route.json",data)
        shutil.copytree(dist,out/"web")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--quick",action="store_true")
    parser.add_argument("--control",action="store_true")
    parser.add_argument("--browser",action="store_true")
    args=parser.parse_args()
    build(args.output,not args.control,args.quick)
    if args.browser and not args.quick:
        subprocess.run(["node",PLUGIN/"tests/scenes.mjs",args.output],check=True)
