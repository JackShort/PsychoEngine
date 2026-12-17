"""Build and measure the same small scene before, during and after a field override."""
import hashlib
import json
import math
import os
import struct
from pathlib import Path
from engine_fixture import ROOT, fixture, sample

OUT = Path(os.getenv("ATMOSPHERE_PROOF",ROOT / "target/atmosphere-proof")).resolve()
EYE = [0,2.7,8]
FOCUS = [0,2.4,-5]
SUN = [-.58,.88,-.39]
ENV = dict(sun=SUN, sunStrength=3.8, exposure=1.27, fog=.58, clouds=.14,
           wind=.3, vegetation=0, atmosphere=dict(sight=True,
           optics=dict(aerosolDepth=.082,moonLux=.25,nightGain=18000),
           volumes=[
              dict(id="high", center=[-16,9,-23], radii=[12,5,6], density=.88, seed=47,
                   erosion=.51, scale=4,velocity=[.04,0,0]),
              dict(id="bank", kind="mist", center=[0,.82,-15],radii=[28,1.7,6],
                   density=.13,seed=66,scale=2.4,erosion=.76)
           ]), reflectionProbes=[dict(id="terrace",center=[0,2,2],halfExtents=[6,4,6],fade=.75)])
TERRAIN = dict(form="void",water="dry",waterColor="#235358",hydrology={
    "bodies":[dict(id="openSea",kind="ocean",height=0,
             waves=[dict(direction=[1,.7],amplitude=.055,wavelength=3,speed=.67)])]})
LINES = [dict(**{"from":EYE},to=[0,2.7,8-d]) for d in (0,4,9,22,50,140)]
LINES += [{"from":[0,.65,4],"to":[0,.65,-28]},
          {"from":[38,2.7,8],"to":[38,2.7,-14]}]


def build_scene(p):
    source = (ROOT/"tests/fixtures/atmosphere.psy").read_text()
    ops = [dict(op="game.set",field="play.sdk",value={"version":1}),
           dict(op="game.set",field="environment",value=ENV),
           dict(op="terrain.configure",value=TERRAIN),
           dict(op="script.set",id="game",source=source),
           dict(op="set",entity="camera",component="Transform",field="translation",value=EYE),
           dict(op="set",entity="camera",component="Camera",field="target",value=FOCUS),
           dict(op="set",entity="camera",component="Camera",field="fov",value=54)]
    def shape(name,pos,size,color="#b29e82",kind="box",**properties):
        visual=dict(kind=kind,size=size,color=color,roughness=.67,bevel=.035)
        if kind!="box":
            visual.pop("bevel")
            visual["segments"]=48
        visual.update(properties)
        ops.append(dict(op="create",id=name,at=pos,components={"Visual":visual}))
    ops.append(dict(op="create",id="uplight",at=[3.5,1.4,-14],
                    components={"Light":dict(color="#ffa474",lumens=96,radius=4,scattering=1.2)}))
    for i in range(7):
        shape(f"paver{i}",[-5.4+1.8*i,.075,4.85],[1.795,.45,7.3],"#938678")
    shape("ring",[0,.28,1.16],[12.62,.1,.22],"#605341")
    for i in range(6):
        h=2.7+1.4*(i%3)
        x=-11.4+2.3*i
        shape(f"pillar{i}",[x,h/2-.2,-7],[.65,h,.65],kind="cylinder")
        shape(f"cap{i}",[x,h-.13,-7],[.86,.22,.86],"#dfccab")
    for i in range(5):
        shape(f"depth{i}",[6.9+i*6,1.1,-18-i*8],[2,3,2],"#635040")
    shape("plaster",[-2.4,1.03,2.55],[1.46]*3,"#dad9d2","sphere")
    shape("mirror",[1.8,1.06,2.42],[1.52]*3,"#dbdfe1","sphere",roughness=.087,metallic=.98)
    shape("occluder",[-3.6,2.4,3.4],[.61,4.8,.61],"#98564a")
    shape("beam",[-2.9,4.47,3.4],[2.5,.25,.86],"#ab7462")
    base=p.call("session.attach")["revision"]
    return p.call("scene.patch",base=base,ops=ops,requestKey="author")["revision"]


def packet(density=2.5):
    # Cells vary along X. Modulate only density, extinction, clouds and lighting.
    payload=struct.pack("<4I3fI4f",1,2,1,1,-23,-4,-26,203,23,16,12,1.5)
    for gain in (.15,.55):
        payload+=struct.pack("<8f",density,.015,0,.86,0,0,gain,.56)
    return "".join(f"\\{v:02x}" for v in payload)


def install(p,base,density=2.5,raw=None,**kw):
    data = packet(density) if raw is None else ''.join(f'\\{v:02x}' for v in raw)
    count = len(data)//3
    key=2166136261
    for c in b"field":
        key=((key^c)*16777619)&0xffffffff
    manifest=json.loads(sample("atmosphere","json"))
    manifest["simulation"]["stateBytes"]=4
    # An inert publisher of test numbers. No environmental simulation code.
    wat=f'''(module
      (import "psy_v2" "publish" (func $publish (param i32 i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 256) "{data}")
      (func (export "state_ptr") (result i32) i32.const 128)
      (func (export "step") (param i32) (result i32) (local $n i32)
        i32.const 128 i32.load i32.const 1 i32.add local.set $n
        i32.const 128 local.get $n i32.store
        local.get $n i32.const 1 i32.eq local.get $n i32.const 5 i32.eq i32.or
        if
          i32.const {key} i32.const 256
          i32.const {count} i32.const 0 local.get $n i32.const 1 i32.eq select
          i32.const 0 i32.const 0 call $publish drop
        end i32.const 0))'''
    kw.setdefault("grants",manifest["capabilities"])
    kw.setdefault("id","constant")
    return p.call("plugin.install",base=base,wat=wat,manifest=manifest,**kw)


def inspect(p,revision,key):
    c=p.call
    start=c("run.start",revision=revision,seat=0,requestKey=key+"-run")
    run=start["run"]
    previous=0
    rows={}
    for tick in (2,6,12,22,32,42,52):
        data=c("run.step",run=run,ticks=tick-previous,expectedTick=previous,
               requestKey=f"{key}-step-{tick}")
        assert data["tick"]==tick,data
        previous=tick
        info=(p.mcp if tick==2 else c)("play.inspect",run=run,sightLines=LINES)
        state=info["state"]
        air=info["air"]
        eye=air["optics"]
        lines=air["lines"]
        assert all(math.isclose(v,state["sample"][k],abs_tol=1e-7) for k,v in eye["sample"].items())
        assert state["primary"]==eye["primary"]
        assert all(math.isclose(v,state["outside"][k],abs_tol=1e-7) for k,v in lines[-1]["sample"].items())
        assert state["outside"]["weight"]==0
        assert abs(state["transmission"]-lines[3]["transmittance"])<.00002
        assert all(a["clearDepth"]<b["clearDepth"] and a["transmittance"]>b["transmittance"]
                   for a,b in zip(lines[:5],lines[1:6]))
        assert lines[-2]["transmittance"]<lines[-2]["clearTransmittance"]
        assert lines[0]["clearDepth"]==0 and lines[0]["transmittance"]==1
        rows[tick]=dict(digest=info["digest"],state=state,eye=eye,weather=info["weather"],
                        transmission=[v["transmittance"] for v in lines])
    for t in (32,2):
        c("run.seek",run=run,expectedTick=52,tick=t,requestKey=f"{key}-seek-{t}")
        assert c("play.inspect",run=run)["digest"]==rows[t]["digest"]
        after=c("run.step",run=run,expectedTick=t,ticks=52-t,requestKey=f"{key}-replay-{t}")
        assert after["digest"]==rows[52]["digest"]
    assert rows[12]["eye"]["direct"][0]>2*rows[12]["eye"]["direct"][2]
    assert rows[22]["eye"]["solarVisibility"]==0 and rows[32]["eye"]["primary"]=="moon"
    assert rows[42]["transmission"][3]<rows[52]["transmission"][3]
    return run,rows


def diagnostics(c,run,build):
    data=c("view.diagnose",build=build,run=run,tick=2,profile="compact",
        width=320,height=180,warmup=3,entity="plaster",passes=["airVisibility","shadow"],
        isolate=False,overlays=[],requestKey="air-channels")
    assert data["verdict"]=="pass" and data["summary"]["unchanged"]
    measured=data["buffers"]["context"]
    sample=dict(selection="subject",samples=True,limit=32)
    rows=c("view.buffer",artifact=measured["airVisibility"],**sample)["rows"]
    values=c("view.buffer",artifact=measured["shadow"],**sample)["rows"]
    assert len(rows)==len(values)>0
    for row,shadow in zip(rows,values):
        v=row["values"]
        assert v["shadow"]==shadow["values"]["red"]
        assert 0<v["cloud"]<=1 and 0<v["clearAir"]<1 and v["coverage"]>0
    return dict(frame=data["frameStamp"],first=rows[0],count=len(rows))


def web(p,revision,key,run,browser):
    c=p.call
    job=c("build.create",revision=revision,requestKey=key+"-build")
    ready=c("job.wait",job=job["id"],timeoutMs=90000)
    assert ready["state"]=="succeeded",ready
    build=ready["build"]
    assert c("build.verify",build=build)["verified"]>8
    folder=f"dist/{key}"
    c("export.web",build=build,path=folder,requestKey=key+"-web")
    p.base=next((p.root/folder).rglob("world.json")).parent
    ledger=p.compare(run)
    print(key,ledger[-130:],flush=True)
    if browser:
        OUT.mkdir(exist_ok=True,parents=True)
        report=p.node("atmosphere.mjs",p.base,OUT,key)
        print(report[-200:],flush=True)
    output=dict(build=build,ledger=ledger[-130:])
    if browser and key=="baseline":
        output["surface"]=diagnostics(c,run,build)
    return output


def check_sky(p,base):
    params=dict(revision=base,eye=EYE,seconds=2/60,directions=[[0,1,0],[1,0,0],[0,0,-1]])
    sky={}
    for profile,expected in (("standard",27648),("compact",12288),("offline",27648)):
        stats=sky[profile]=p.call("sky.inspect",profile=profile,**params)
        assert stats["mode"]=="procedural" and stats["lookup"]["bytes"]==expected
        assert stats["rows"][0]["transmittance"]>stats["rows"][1]["transmittance"]
        assert min(stats["rows"][0]["diffuse"])>0
    assert p.mcp("sky.inspect",profile="standard",**params)==sky["standard"]
    script=p.call("script.run",input=params,requestKey="lighting",
                  source='return await call("sky.inspect",ctx.input)')
    assert script["result"]==sky["standard"]
    p.call("sky.inspect",profile="absent",reject="expected standard")
    p.call("sky.inspect",eye=[-200000,0,0],reject="eye expects")
    p.call("sky.inspect",seconds=-1,reject="seconds outside")
    return sky


def run():
    with fixture("atmosphere") as (p,browser):
        blank=p.call("sky.inspect")
        assert blank["mode"]=="procedural" and len(blank["rows"])==6
        example=p.call("script.run",source=sample("atmosphere","js"),requestKey="example")
        assert example["result"]["lookup"]["bytes"]==12288
        base=build_scene(p)
        sky=check_sky(p,base)
        stages={}
        def check(name,revision):
            print("Measuring",name,revision,flush=True)
            playback,rows=inspect(p,revision,name)
            proof=dict(revision=revision,samples=rows)
            if p.client:
                exported=web(p,revision,name,playback,browser)
                proof.update(exported)
            stages[name]=proof
            return rows
        before=check("baseline",base)
        assert sky["standard"]["direct"]==before[2]["eye"]["direct"]
        install(p,base,grants=["channel.write"],dryRun=True,reject="atmosphere.write")
        active=install(p,base,requestKey="install")["revision"]
        install(p,active,id="duplicate",dryRun=True,reject="provider conflict")
        during=check("provider",active)
        a=during[2]["eye"]
        assert a["provider"]["active"] and a["provider"]["tick"]==1
        assert abs(a["sample"]["direct"]-.35)<1e-5
        assert a["sample"]["density"]==2.5
        assert during[2]["transmission"][3]<before[2]["transmission"][3]-.2
        assert during[2]["weather"]==before[2]["weather"]
        assert during[6]["eye"]["provider"]["active"] is False
        assert during[6]["state"]==before[6]["state"]
        restored=p.call("plugin.remove",base=active,id="constant",requestKey="remove")["revision"]
        after=check("removed",restored)
        assert before==after
        if browser:
            for profile in ("standard","compact"):
                frame=json.loads((OUT/"baseline"/profile/"report.json").read_text())
                observed=frame["samples"]["day"]["optics"]
                def signatures(tag):
                    return {path.name:hashlib.sha256(path.read_bytes()).hexdigest()
                        for path in (OUT/tag/profile).glob("*.png")}
                baseline=signatures("baseline")
                recovered=signatures("removed")
                assert set(baseline)==set(recovered)
                stages["removed"][profile]=dict(images=len(baseline),
                   byteMatches=sum(baseline[k]==recovered[k] for k in baseline))
                expected=sky[profile]["rows"][0]["background"]
                assert math.dist(observed["lookup"]["zenith"][:3],expected)<1e-5
                assert math.dist(observed["direct"][:3],sky[profile]["direct"])<1e-5
        broken=install(p,restored,density=7,requestKey="invalid")["revision"]
        p.call("plugin.run",id="constant",case={"ticks":1},reject="density")
        p.call("plugin.remove",base=broken,id="constant",requestKey="clean")
        OUT.mkdir(exist_ok=True,parents=True)
        (OUT/"inspection.json").write_text(json.dumps(sky,indent=2))
        (OUT/"runs.json").write_text(json.dumps(stages,indent=2))
        print("Matched",len(before),"scripted samples after provider removal",after[52]["digest"])


if __name__=="__main__":
    run()
