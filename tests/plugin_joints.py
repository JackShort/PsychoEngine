"""Versioned local controls, owner arbitration and a measured socket path."""
import base64
import copy
import json
import os
import subprocess
from pathlib import Path
from engine_fixture import fixture, ROOT
from plugin_poses import HERE, author, inspect

OUT=Path(os.environ.get("JOINT_PROOF",ROOT/"target/joints-proof")).resolve()

def guest(p):
    host=p.mcp("plugin.inspect",sdk="rust")["host"]["simulation"]
    api=host["animation"]["joints"]
    assert api["version"]==1 and api["readBytes"]==280 and api["writeBytes"]==92
    assert host["phases"]["animation"]==3
    output=p.temp/"control.wasm"
    (p.temp/"control.rs").write_bytes((HERE/"joint_controls.rs").read_bytes())
    subprocess.run(["rustc","--target","wasm32-unknown-unknown","--edition","2024",
        "--crate-type=cdylib","-C","panic=abort","-C","opt-level=s",
        "-C","link-arg=-zstack-size=65536","-C","strip=symbols",
        "control.rs","-o",output],cwd=p.temp,check=True)
    imports=[api["read"],api["write"],"psy_v2.get","psy_v2.frame","psy_v2.publish","psy_v2.result"]
    grants=sorted({i["requires"] for i in host["imports"] if i["name"] in imports})
    assert "animation.read" in grants and "animation.write" in grants
    u=dict(type="u32")
    vec=dict(type="f32",count=3)
    fields=dict(mesh=dict(**u,count=8),nodes=dict(**u,count=4),fault=u)
    outputs=dict(source=u,tick=u,owner=u,base=vec,applied=vec,grip=dict(type="f32",count=16))
    sim=dict(systems=["animation","postPhysics"],systemFuel=dict(animation=120000),
        components=dict(Control=dict(fields=fields)),channels=dict(stages=dict(maxBytes=3360)),
        methods=dict(details=dict(mode="query",params={},results=outputs)))
    manifest=dict(abi=2,version="1.0.0",profile="simulation-v2",targets=["headless","web"],
        capabilities=grants,imports=imports,simulation=sim,
        limits=dict(fuel=280000,memoryPages=4,hostCalls=32,outputs=8))
    return dict(id="control",manifest=manifest,grants=grants,wasm=base64.b64encode(output.read_bytes()).decode())

def attach(p):
    c=p.call
    rev,facts,nodes=author(p)
    module=guest(p)
    missing=dict(module,grants=[g for g in module["grants"] if g!="animation.write"])
    c("plugin.install",base=rev,dryRun=True,**missing,reject="capability denied: animation.write")
    wrong=copy.deepcopy(module)
    wrong["manifest"]["simulation"]["systems"]=["postPhysics"]
    c("plugin.install",base=rev,dryRun=True,**wrong,reject="joint_write requires an animation hook")
    rev=c("plugin.install",base=rev,requestKey="joint-link",**module)["revision"]
    mesh=c("models.mesh",id="guide",table="nodes",limit=256)
    keys={r["name"]:r["poseKey"] for r in mesh["rows"]}
    joints=[keys[name] for name in ("hip","arm.L","wrist.L","socket.grip")]
    binding=dict(Control=dict(mesh=facts["binding"]["meshWords"],nodes=joints))
    script=(HERE/"poses.psy").read_text().replace("const t =","""
  const detail = f.extension("control").methods.details({})
  if (detail.source !== pose.tick || detail.tick !== f.tick)
    throw new Error("joint source clock drift")
  for(let n=0;n<16;++n) if (detail.grip[n] !== pose.current[n])
    throw new Error("socket and solved joint disagree")
  const t =""").replace("state:{tick","state:{detail,tick")
    ops=[dict(op="set",entity="pilot",component="Extensions",field="control",value=binding),
         dict(op="script.set",id="game",source=script)]
    rev=c("scene.patch",base=rev,requestKey="joint-pin",ops=ops)["revision"]
    return rev,facts,nodes,module,binding

def failures(p,rev,module,binding,nodes):
    c=p.call
    errors={}
    def fail(name,rev,expected,after=2):
        zero=c("run.start",revision=rev,seat=0,requestKey=f"run-{name}")
        run=zero["run"]
        prior=c("run.step",run=run,ticks=after,expectedTick=0,requestKey=f"pre-{name}") if after else zero
        assert prior["tick"]==after,prior
        bad=c("run.step",run=run,ticks=1,expectedTick=after,requestKey=f"bad-{name}")
        assert bad["tick"]==after and bad["digest"]==prior["digest"],bad
        assert bad["error"] and expected in bad["error"],bad["error"]
        errors[name]=bad["error"]

    for n,expected in enumerate(["joint owner conflict","joint weights","bone status 5","fixed or socket",
        "bone status 7","active scale","unit quaternion","version 1","version 1","animation hook",
        "component binding","status 32","animation hook","output budget","expected JointRead","joint translation"],start=1):
        op=dict(op="set",entity="pilot",component="Extensions",field="control.Control.fault",value=n)
        rev=c("scene.patch",base=rev,ops=[op],requestKey=f"fault-{n}")["revision"]
        fail(f"fault-{n}",rev,expected)

    second=dict(module,id="second")
    rev=c("plugin.install",base=rev,requestKey="dual",**second)["revision"]
    observer=dict(Binding=dict(mesh=binding["Control"]["mesh"],nodes=nodes))
    def set_bindings(revision,bindings,key):
        ops=[dict(op="component.set",entity="pilot",component="Extensions",value=bindings)]
        if key=="reset":
            ops.append(dict(op="script.set",id="game",source=(HERE/"poses.psy").read_text()))
        return c("scene.patch",base=revision,ops=ops,requestKey=key)["revision"]
    rev=set_bindings(rev,dict(observer=observer,control=binding,second=binding),"claim")
    fail("collision",rev,"joint owner conflict",0)
    rev=set_bindings(rev,dict(observer=observer),"reset")
    for plugin in ("control","second"):
        rev=c("plugin.remove",base=rev,id=plugin,requestKey=f"remove-{plugin}")["revision"]
    run=c("run.start",revision=rev,seat=0,requestKey="stock")["run"]
    replay=c("run.step",run=run,ticks=3,expectedTick=0,requestKey="stock-three")
    assert replay["tick"]==3 and not replay["error"],replay
    return errors,replay["play"]["state"]

def test():
    with fixture("joint-test") as (p,browser):
        rev,facts,nodes,module,binding=attach(p)
        run,rows=inspect(p,rev)
        controls=p.call("play.inspect",run=run)["jointControls"]
        assert controls["placements"]==1 and controls["count"]==2 and not controls["omitted"]
        assert {(r["name"],r["stage"]) for r in controls["rows"]}=={("hip","beforeIK"),("wrist.L","afterIK")},controls
        assert all(r["sourceTick"]==128 and r["owner"]=="control" for r in controls["rows"])
        for t,row in rows.items():
            observed=row["query"]["detail"]
            source=t-1
            assert observed["tick"]==t and observed["source"]==source
            active=source>0 and not 70<=source<=95
            assert bool(observed["owner"])==active
            delta=observed["applied"][1]-observed["base"][1]
            assert abs(delta-(.06 if active else 0))<1e-6
        print("Weighted pelvis + wrist, socket, release, snapshot, seek",rows[128]["digest"])
        proof=dict(bindings=facts,nodes=nodes,joints=binding["Control"]["nodes"],samples=rows)
        if p.client:
            p.export(rev)
            proof["compare"]=p.compare(run)
            print(proof["compare"][-108:])
        proof["errors"],proof["stock"]=failures(p,rev,module,binding,nodes)
        assert proof["stock"]["current"]!=rows[3]["query"]["current"]
        print("Verified",len(proof["errors"]),"atomic refusals and clean removal")
        OUT.mkdir(parents=True,exist_ok=True)
        (OUT/"native.json").write_text(json.dumps(proof,indent=2))
        if browser:
            print(p.node("plugin_poses.mjs",p.base,OUT))

if __name__=="__main__":
    test()
