"""Check exact low-amplitude samples across gameplay, guest components and WebAssembly."""
from engine_fixture import fixture
import json
import struct

SOURCE="""return {step(f){
  const e=f.extension("meter")
  const prior=e.read("sensor","Sample").signal
  const values=[-0.01158689334988594,-12441332/1073741824,Number("-0.01158689334988594")]
  const signal=f.tick===1?values:[prior[1],1e-10,0.00000000093]
  e.write("sensor","Sample",{signal})
  return {state:{prior,signal}}
}}"""

def binary32(value):
    return struct.unpack("<I",struct.pack("<f",value))[0]

def trial(p):
    def install():
        rev=p.call("session.attach")["revision"]
        manifest=dict(abi=2,profile="simulation-v2",version="1.0.0",targets=["headless","web"],imports=[],
            capabilities=[],limits=dict(memoryPages=1,fuel=10000,hostCalls=1,outputs=0),
            simulation=dict(components=dict(Sample=dict(fields=dict(signal=dict(type="vec3")))),
                            systems=["prePhysics"]))
        wat='''(module (memory (export "memory") 1)
          (func (export "state_ptr") (result i32) i32.const 256)
          (func (export "step") (param i32) (result i32) i32.const 0))'''
        return p.call("plugin.install",base=rev,requestKey="install",id="meter",
            manifest=manifest,wat=wat,grants=[])["revision"]
    rev=install()
    config=dict(version=1,actorView="none",preserveF32=True)
    ops=[dict(op="game.set",field="play.sdk",value=config),
         dict(op="script.set",id="game",source=SOURCE),
         dict(op="create",id="sensor",at=[0,4,0],components=dict(
            Driver={},Extensions=dict(meter=dict(Sample=dict(signal=[0,0,0])))))]
    rev=p.call("scene.patch",base=rev,requestKey="setup",ops=ops)["revision"]
    run=p.call("run.start",revision=rev,requestKey="start")["run"]
    output=[]
    exact=binary32(-0.01158689334988594)
    for i in range(2):
        row=p.call("run.step",run=run,expectedTick=i,ticks=1,requestKey="step"+str(i))
        assert row["tick"]==i+1,row
        reported=p.mcp("play.actors",id="sensor",run=run)["rows"][0]
        signal=reported["extensions"]["meter"]["Sample"]["signal"]
        game=p.call("play.inspect",run=run)["state"]
        bits=list(map(binary32,signal))
        assert bits==list(map(binary32,game["signal"]))
        assert bits==([exact]*3 if i==0 else [exact,binary32(1e-10),binary32(9.3e-10)]),bits
        if i:assert list(map(binary32,game["prior"]))==[exact]*3
        output.append({"tick":i+1,"bits":bits,"state":game,"digest":row["digest"]})
    result={"revision":rev,"samples":output}
    if p.client:
        p.export(rev)
        result.update(build=p.build,ledger=p.compare(run))
    return result

if __name__=="__main__":
    with fixture("precision") as (p,_):
        print(json.dumps(trial(p),indent=2))
