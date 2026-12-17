"""Observe 32 seconds of close approaches with no gameplay forces on either skiff."""
from pathlib import Path
import json
from pressure_transfer import LENGTH, HEIGHT, BEAM, MASS
from hydro_proof import CALM, craft
from build import ROOT, guestbuild as gb

CONTROL = Path(__file__).with_name("fleet.game.psy").read_text()
PLOT="""
begin("Passing lanes","Free skiffs meet turning vessels.",
 {waterY:0,sun:[.5,.32,-.6],vegetation:0},
 {sdk:{version:1},controls:{move:false,look:false,actions:[]},state:ctx.input.start,ui:{title:"Fleet"}},
 [0,14,30],[0,0,0],48,{form:"flat",elevation:-12,water:"dry"})
for(const item of ctx.input.rows){
 const size=item.body.shape.halfExtents.map(q=>q*2)
 shape(item.id,item.at,{kind:"box",size,color:"#708090"},
  {Transform:{rotation:item.rotation},Body:item.body,Extensions:{ocean:item.components}})
}
const patch=ops.flatMap(op=>op.op==='game.set'&&op.field==='play'?
 Object.keys(op.value).map(k=>({op:'game.set',field:'play.'+k,value:op.value[k]})):[op])
const result=await call('scene.patch',{base:ctx.revision,ops:patch,requestKey:ctx.task+'/set'})
return {revision:result.revision}
"""

def scene(p, n, *, solo=False, emitting=True, receiver=True):
    tugs = 0 if solo else (2 if n == 4 else 1)
    opt = dict(free=n-tugs, tugs=tugs, stop=1200, conditions=CALM, mass=MASS, solo=solo)
    rows = []
    for i in range(tugs):
        row = craft("tow"+str(i), z=-26*i, kind="kinematic", dims=[6, 2.2, 1.95],
                    hull={"wake": int(emitting)})
        if i:
            row["rotation"] = [0, 1, 0, 0]
        rows.append(row)
    for i in range(n-tugs):
        rows.append(craft("skip"+str(i), kind="dynamic", z=0 if solo else 4.8*(-1)**i,
                          mass=MASS, dims=[LENGTH, HEIGHT, BEAM], hull={"wake": int(receiver)}))
    start = dict(samples=0, track=[], clearance=1.e4)
    for phase in ["live", "tail", "quiet"]:
        start[phase] = dict(heave=0, roll=0, pitch=0, spin=0, vy=0, water=0, current=0, surge=0)
    game = "const opt=" + json.dumps(opt) + "\n" + CONTROL
    lib = p.binary.parent / "examples/programs/lib/scene.psy"
    command = dict(source=lib.read_text()+"\n"+PLOT, requestKey="scene",
                   input=dict(gameplay=game, rows=rows, start=start))
    return p.call("script.run", **command)["result"]["revision"]


def run(n, **options):
    with gb.sandbox() as p:
        pkg = p.call("plugin.package.inspect", path=str(ROOT))["release"]
        p.call("plugin.package.install", id="ocean", base=p.base, path=str(ROOT),
               version=pkg["version"], sha256=pkg["sha256"], requestKey="install",
               allow={"ocean": sorted(pkg["permissions"])})
        revision = scene(p, n, **options)
        run = p.call("run.start", revision=revision, requestKey="start")["run"]
        step = p.call("run.step", run=run, ticks=1920, expectedTick=0, requestKey="pass")
        assert step["tick"] == 1920
        result = p.call("play.inspect", run=run)
        state = result["state"]
        assert state["samples"] == 1920 and not result["contacts"]
        end = [a for a in p.call("play.actors", run=run)["rows"] if a["id"].startswith("skip")]
        state["end"] = [[a[k] for k in ["translation", "rotation", "velocity", "angularVelocity"]] for a in end]
        p.call("run.stop", run=run, expectedTick=1920, requestKey="stop")
        return state


if __name__ == "__main__":
    cases = {name: run(n) for n, name in enumerate(("pair", "trio", "quad"), 2)}
    for trial in cases.values():
        assert trial["clearance"] > .25
        assert .04 < trial["live"]["heave"] < .55
        assert .5 < trial["live"]["roll"] < 25
        assert trial["live"]["current"] > .1
        assert trial["quiet"]["water"] == trial["quiet"]["current"] == 0
        assert trial["quiet"]["heave"] < .01 and trial["quiet"]["roll"] < 3
    quiet = run(4, emitting=False)
    assert quiet["live"]["heave"] == 0 and quiet["live"]["roll"] == 0
    a = run(1, solo=True)
    b = run(1, solo=True, receiver=False)
    assert a["live"]["current"] > 0 and b["live"]["current"] == 0
    assert a["end"] == b["end"] and len(a["track"]) == len(b["track"]) == 32
    assert all(x[5:] == y[5:] for x, y in zip(a["track"], b["track"]))
    print(json.dumps(dict(noContact=True, noSelfFeed=True, cases=cases), allow_nan=False))
