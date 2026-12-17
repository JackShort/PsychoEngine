"""Exercise ordinary Visual models, clip reuse and per-instance motion through public calls."""
import json

from engine_fixture import fixture
from visual_diagnostics import make_character


def scene(p):
    revision=p.call("session.attach")["revision"]
    for name,tint in [("waving","#ace2dc"),("greeting","#dce15e")]:
        asset=make_character()
        asset["id"]=name
        asset["geometry"]["parts"][0]["color"]=tint
        asset["settings"].update(triangles=3600,coarseTriangles=1000)
        if name=="greeting":
            asset["settings"]["animations"][0]["channels"][0]["values"][1][2]*=-1
        revision=p.call("models.prepare",base=revision,requestKey="prepare-"+name,**asset)["revision"]

    ids=[f"person{i:03}" for i in range(240)]
    source="const ids="+json.dumps(ids)+"\n"+"""
function step(f) {
  const actors={}
  if (f.tick===1 || f.tick===17 || f.tick===24) {
    for (let i=0;i<ids.length;i++) {
      const phase=f.tick===17 ? 0 : (i%8)*0.125
      actors[ids[i]]={seconds:phase,clip:"wave",animation:{rate:1}}
    }
  }
  if(f.tick===18)actors[ids[7]]={visible:false}
  if(f.tick===19)actors[ids[7]]={visible:true}
  return {actors,state:{tick:f.tick}}
}
return {step}
"""
    ops=[
        dict(op="terrain.configure",value=dict(form="flat",water="dry",turf="#455863")),
        dict(op="script.set", id="game",source=source),
        dict(op="component.set",entity="camera",component="Transform",value=dict(translation=[13,19,25])),
        dict(op="component.set",entity="camera",component="Camera",value=dict(target=[0,0,-4],fov=47))]
    for i,name in enumerate(ids):
        ops.append(dict(op="create",id=name,at=[(i%20-9.5)*1.14,0,2-(i//20)*1.31],
                        components={"Driver":{},"Visual":dict(kind="model",clip="wave",
                             asset="waving" if i<200 else "greeting")}))
    for start in range(0,len(ops),60):
        revision=p.call("scene.patch",base=revision,ops=ops[start:start+60],requestKey=f"add-{start}")["revision"]
    return revision


def main():
    with fixture("visual-samples") as (p,browser):
        revision=scene(p)
        if p.client:
            p.export(revision)
        ticks=[0,2,8,17,18,19,24,36,48]
        def controls(repetition):
            result=p.call("run.start",revision=revision,requestKey=f"start-{repetition}")
            run=result["run"]
            digests=[result["digest"]]
            for previous,now in zip(ticks,ticks[1:]):
                result=p.call("run.step",run=run,expectedTick=previous,ticks=now-previous,
                              requestKey=f"step-{repetition}-{now}")
                assert result["tick"]==now,result.get("error")
                digests.append(result["digest"])
            p.call("run.stop",run=run,expectedTick=ticks[-1],requestKey=f"end-{repetition}")
            return digests
        native=controls(0)
        assert controls(1)==native
        print("Native clocks",len(ticks),"snapshots",native[-1])
        if browser:
            out=p.temp/"proof"
            for compact,profile in enumerate(["standard","compact"]):
                p.node("visual_samples.mjs","--root="+str(p.base.parent),
                    "--client="+p.base.name,"--content="+p.base.name,"--out="+str(out),
                    "--actors=240","--ticks="+",".join(map(str,ticks)),"--compact="+str(compact))
                rows=json.loads((out/f"{profile}.json").read_text())[0]["rows"]
                assert [r["proof"]["state"] for r in rows]==native
                assert rows[0]["poseSamples"]==2 and rows[0]["sharedPalettes"]==238
                assert rows[1]["poseSamples"]==16 and rows[1]["sharedPalettes"]==224
                print(profile,"poses",rows[1]["poseSamples"],"uploaded",rows[1]["paletteUpload"],"bytes")


if __name__=="__main__":
    main()
