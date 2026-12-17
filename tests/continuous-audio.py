"""Black-box parameter binding, replay history, DSP grants and playback."""
import hashlib
import json
from audio import read_wave
from engine_fixture import fixture

LIB = {"version":1, "nodes":{"trim":{
    "inputs":["dry"],"controls":{"level":{"default":.25,"min":0,"max":1}},
    "nodes":[{"id":"out","type":"gain","input":"dry","gain":{"control":"level"}}],"output":"out"}}}
MANIFEST = {"abi":2,"profile":"simulation-v2","version":"1.0.0","targets":["headless","web"],
            "imports":[],"capabilities":["audio.dsp"],"simulation":{"stateBytes":0},"dsp":LIB,
            "limits":{"fuel":0,"memoryPages":0,"hostCalls":0,"outputs":0}}
CONFIG = {"parameters":{"rpm":{"min":0,"max":1,"default":.2,"smoothMs":10}},
          "reverb":0,"graphs":{"engine":{"continuous":True,"bus":"effects","nodes":[
           {"id":"tone","type":"oscillator","hz":{"parameter":"rpm","scale":300,"bias":120}},
           {"id":"body","type":"filter","input":"tone","hz":840},
           {"id":"tail","type":"delay","input":"body","seconds":.043,"mix":.22},
           {"id":"level","type":"plugin","plugin":"trimLib","node":"trim",
            "inputs":{"dry":"tail"},"controls":{"level":{"parameter":"rpm"}}}
          ]}}}
SCRIPT = """return {step(f){
 if(f.tick===1)f.sound("engine",{instance:"voice",offsetSamples:31})
 if(f.tick===3)f.soundParameter("rpm",1,17)
 if(f.tick===4)f.soundParameter("rpm",0.45,234)
 if(f.tick===52)f.stopSound("voice",42)
 return {state:{rpm:f.soundValue("rpm")}}
}}"""

def check(p,browser):
    c=p.call
    base=c("session.attach")["revision"]
    c("plugin.install", base=base, id="trimLib", manifest=MANIFEST, grants=[],
      requestKey="deny", reject="audio.dsp")
    rev=c("plugin.install",base=base,id="trimLib",manifest=MANIFEST,
          grants=["audio.dsp"],requestKey="guest")["revision"]
    rev=p.mcp("scene.patch",base=rev,requestKey="game",ops=[
        dict(op="game.set",field="play.audio",value=CONFIG),
        dict(op="game.set",field="play.sdk",value={"version":1,"actorView":"none"}),
        dict(op="script.set",id="game",source=SCRIPT)])["revision"]
    plan=c("audio.inspect",bake=True)
    g=plan["graphs"][0]
    assert g["continuous"] and g["clip"] is None and g["frames"]==0
    run=c("run.start",revision=rev,requestKey="start")["run"]
    c("run.step",run=run,expectedTick=0,ticks=60,requestKey="advance")
    result=c("audio.render",run=run,requestKey="whole")
    summary=result["report"]["continuous"]
    assert (summary["starts"],summary["stops"],summary["edits"])==(1,1,2),summary
    assert summary["active"]==[] and summary["dropped"]==0 and result["report"]["peak"]>.1
    full=read_wave(c,result)[44:]
    part=c("audio.render",run=run,fromTick=20,requestKey="tail")
    assert read_wave(c,part)[44:]==full[20*800*4:]
    report={"sha256":hashlib.sha256(full).hexdigest(),"continuous":summary}

    if p.client:
        p.export(rev)
        assert all((p.base/name).is_file() for name in
                   ["audio-worklet.mjs","audio-utf8.mjs","audio-graphs.mjs"])
        report["build"]=p.build
        if browser:
            ref=p.temp/"test.json"
            ref.write_text(json.dumps({"library":LIB,"config":CONFIG,"samples":len(full)//4,
                                      "build":p.build,"expected":report["sha256"]}))
            report["browser"]=json.loads(p.node("continuous-audio.mjs",p.base,ref).splitlines()[-1])
    print(json.dumps(report))


if __name__=="__main__":
    with fixture("continuous") as args:
        check(*args)
