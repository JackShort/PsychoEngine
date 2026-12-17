"""Author two independent packages and compare the public field at 12 probes."""
import json
import os
import shutil
import struct
from pathlib import Path
from engine_fixture import ROOT, fixture
from atmosphere import build_scene, install

POINTS=[[0,3,4],[-3,3,4],[3,3,4],[-5,3,4],[6,3,4],[7,3,4],[4.5,1.5,7],
        [1,5.5,6],[-4,2,-1.5],[2,2,8.5],[.125,1.25,3.75],[-6.5,6,10]]
MASK=251  # Omit wind. An unrelated renderer must see the script value.
OUT=Path(os.getenv("AIR_PROOF",ROOT/"target/air-field")).resolve()


def publication():
    packet=struct.pack("<4I3fI4f",1,3,2,2,-6,0,-2,MASK,6,6,10,2)
    for z in range(2):
        for y in range(2):
            for x in range(3):
                scale=(1.5 if x==0 else 0 if x==1 else .625)*(1+.25*y+.125*z)
                packet+=struct.pack("<8f",.5+x*.2+z,.02*y+.03*z,-7,
                                   .3*x+.05*y,.375*y+.25*z,.0625*x+.5*z,scale,.5*scale)
    return packet


def main():
    out=OUT
    out.mkdir(parents=True)
    with fixture("station") as (p,browser):
        c=p.call
        base=build_scene(p)
        program="""return {step(f){
          const points=POINTS
          const rows=f.scene(points.map(point=>({type:"atmosphere",point,to:[0,3,-10]})))
          return {state:{observed:rows.map(row=>({v:row.sample,direct:row.direct,ambient:row.ambientGain}))}}
        }}""".replace("POINTS",json.dumps(POINTS))
        rev=c("scene.patch",base=base,requestKey="script",ops=[dict(op="script.set",id="game",source=program)])["revision"]
        rev=install(p,rev,raw=publication(),id="weather",requestKey="climate")["revision"]
        source=(ROOT/"tests/fixtures/field-sampler.wgsl").read_text()
        vectors=",".join("vec3f("+",".join(map(str,pt))+")" for pt in POINTS)
        viewer=json.loads((ROOT/"tests/fixtures/extension-grid.data.json").read_text())
        caps=viewer["capabilities"]=["gpu.frame","gpu.scene","gpu.render"]
        draw=dict(id="station",stage="draw",vertices=3,instances=1,blend="replace",
                  depth="none",lighting=dict(version=1,atmosphere=True),
                  bindings=[],source=source.replace("POINTS",vectors))
        budget=dict(bytes=400+1200+8272,invocations=0,vertices=3)
        viewer["gpu"]=dict(abi=1,resources={},budget=budget,passes=[draw])
        def add(grants,**kwargs):
            return c("plugin.install",base=rev,id="observer",manifest=viewer,wasm="",grants=grants,**kwargs)
        add(["gpu.frame","gpu.render"],dryRun=True,reject="gpu.scene")
        budget["bytes"]-=1
        add(caps,dryRun=True,reject="over budget")
        budget["bytes"]+=1
        rev=add(caps,requestKey="observer")["revision"]
        run=c("run.start",revision=rev,seat=0,requestKey="measure")["run"]
        rows={}
        for past,tick in [(0,2),(2,4),(4,6)]:
            c("run.step",run=run,ticks=tick-past,expectedTick=past,requestKey="step-"+str(tick))
            s=c("play.inspect",run=run)
            rows[tick]=dict(digest=s["digest"],field=s["state"]["observed"])
        assert rows[2]['field'][0]['v']['direct']==0 and rows[2]['field'][1]['v']['direct']>0
        assert rows[2]['field'][3]['v']['weight']==.5
        assert rows[6]['field'][1]['v']['direct']==1
        data=dict(points=POINTS,mask=MASK,rows=rows,deniedGrant=True,deniedShort=True)
        if p.client or os.getenv("ENGINE_HOME"):
            b=c("build.create",revision=rev,requestKey="web")
            job=c("job.wait",job=b["id"],timeoutMs=100000)
            assert job["state"]=="succeeded",job
            data["build"]=job["build"]
            c("build.verify",build=data["build"])
            c("export.web",build=data["build"],path="dist/field",requestKey="field")
            shutil.copytree(p.root/"dist/field",out/"web")
        (out/"native.json").write_text(json.dumps(data,indent=2))
        print(out, "native passed")
        if browser:
            print(p.node("field-sampler.mjs",out))


if __name__=="__main__":
    main()
