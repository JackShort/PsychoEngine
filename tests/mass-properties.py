"""Exercise the documented API through a blank project, MCP, the CLI and a shipping player."""
import base64
import json
import subprocess
from engine_fixture import fixture, sample


def author(p):
    contract=p.mcp("plugin.inspect",sdk="rust")["host"]["simulation"]
    assert contract["massProperties"]["bytes"]==32 and contract["reservation"]["callsPerTick"]==64
    (p.temp/"sdk").mkdir()
    for path in ("mod.rs","types.rs"):
        (p.temp/"sdk"/path).write_text(contract["files"][path])
    (p.temp/"probe.rs").write_text(sample("mass-properties","rust"))
    subprocess.run(["rustc","--edition","2024","--target","wasm32-unknown-unknown","--crate-type=cdylib",
                    "-C","opt-level=s","-C","link-arg=-zstack-size=65536","-C","panic=abort",
                    "-C","strip=symbols","probe.rs","-o","probe.wasm"],cwd=p.temp,check=True)
    grants=["body.mass","body.read","method.write","time.tick"]
    sim=dict(systems=["prePhysics"],systemFuel=dict(prePhysics=24000),
             methods=dict(measure=dict(fuel=10000,results=dict(mass=dict(type="f32")))),
             components=dict(Sample=dict(fields={})))
    manifest=dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
          limits=dict(memoryPages=4,fuel=2500000,hostCalls=16,outputs=4),
          capabilities=grants,imports=["psy_v2."+x for x in ["mass","set_mass","frame","result"]],
          simulation=sim)
    args=dict(id="probe",manifest=manifest,wasm=base64.b64encode((p.temp/"probe.wasm").read_bytes()).decode(),
              base=p.call("session.attach")["revision"])
    p.call("plugin.install",**args,grants=grants[1:],dryRun=True,reject="capability denied: body.mass")
    rev=p.call("plugin.install",**args,grants=grants,requestKey="grant")["revision"]
    body=dict(kind="dynamic",terrain=False,mass=1000,shape=dict(type="box",halfExtents=[1,1,1]),
              velocity=[0.1,0,0],angularVelocity=[0,0.2,0])
    case=dict(ticks=8,entities=[dict(id="load",at=[0,5,0],body=body,components={"Sample":{}})],
              calls=[dict(tick=1,method="measure") for _ in range(12)])
    report=p.call("plugin.run",id="probe",case=case)["report"]
    assert report["entities"]["load"]["massProperties"]["mass"]==720
    assert report["methods"][0]["cost"]["fuelLimit"]==10000
    assert report["hooks"][0]["prePhysics"]["fuelLimit"]==24000
    ops=[dict(op="terrain.configure",value=dict(form="void",water="dry")),
         dict(op="game.set",field="play.sdk",value={"version":1}),
         dict(op="script.set",id="game",source=sample("mass-properties","js")),
         dict(op="create",id="load",at=[0,5,0],components=dict(Driver={},Body=body,
              Visual=dict(kind="box",size=[2,2,2]),Extensions={"probe":{"Sample":{}}}))]
    return p.call("scene.patch",ops=ops,base=rev,requestKey="scene")["revision"],report
def trial(p):
    rev,report=author(p)
    run=p.call("run.start",revision=rev,requestKey="start")["run"]
    def advance(start,end,key):
        row=p.call("run.step",run=run,expectedTick=start,ticks=end-start,requestKey=key)
        assert row["tick"]==end,row
        return row["digest"]
    def inspect():
        return p.mcp("play.actors",id="load",run=run,fields=["mass","inertia","centerOfMass"])["rows"][0]
    advance(0,1,"directmass")
    assert inspect()["mass"]==900
    advance(1,2,"directinertia")
    assert inspect()["inertia"]==[600,650,630]
    advance(2,5,"directcom")
    assert inspect()["mass"]==800
    saved=p.call("run.snapshot",run=run,expectedTick=5,requestKey="save")["snapshot"]
    advance(5,6,"guest")
    row=inspect()
    assert row["mass"]==720 and abs(row["centerOfMass"][0]-.2)<1e-6
    digest=advance(6,76,"finish")
    assert p.call("play.inspect",run=run)["state"]["sum"]==12*720
    p.call("run.restore",run=run,snapshot=saved,expectedTick=76,requestKey="resume")
    assert advance(5,76,"again")==digest
    result=dict(revision=rev,digest=digest,body=row,methodsPerTick=12,guest=report["methods"][0]["cost"],
                system=report["hooks"][-1]["prePhysics"],restored=True,deniedWithoutGrant=True)
    if p.client:
        p.export(rev)
        result.update(build=p.build,ledger=p.compare(run))
    return result


if __name__=="__main__":
    with fixture("mass-properties") as (project,_):
        print(json.dumps(trial(project),indent=2))
