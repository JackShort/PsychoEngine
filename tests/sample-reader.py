"""Project PCM as both a finite source and a parameterized DSP stream."""
import hashlib
import io
import json
import math
import struct
import wave
from audio import read_wave
from engine_fixture import fixture

reader={"type":"sample","file":"reed","start":441,"end":2205}
library={"version":1,"nodes":{"loop":{
    "inputs":[], "controls":{"speed":{"min":.5,"max":2,"default":1}},
    "nodes":[dict(reader,id="voice",loop=True,rate={"control":"speed"})],
    "output":"voice"}}}
manifest={"abi":2,"profile":"simulation-v2","version":"1.0.0","targets":["headless","web"],
          "imports":[],"capabilities":["audio.dsp"],"simulation":{"stateBytes":0},"dsp":library,
          "limits":{"fuel":0,"memoryPages":0,"hostCalls":0,"outputs":0}}
config={"parameters":{"speed":{"min":.5,"max":2,"default":1,"smoothMs":9}},
        "reverb":0,"graphs":{
            "once":{"gain":1,"fade":0,"duration":.12,"nodes":[dict(reader,id="clip")]},
            "pad":{"gain":1,"fade":0,"continuous":True,"bus":"effects","nodes":[
                {"id":"clip","type":"plugin","plugin":"sourceLib","node":"loop",
                 "controls":{"speed":{"parameter":"speed"}}}]}}}
events=[{"sample":831,"cue":"pad","instance":"leaf"},
        {"sample":11035,"parameter":"speed","value":2},
        {"sample":24111,"parameter":"speed","value":.75},
        {"sample":41000,"stop":"leaf"}]

def check(p,browser):
    c=p.call
    source=p.root/"assets/reed.wav"
    source.parent.mkdir(exist_ok=True)
    # A 40 ms loop at the original 44.1 kHz. The guarded sides contain
    # unrelated, much louder values which must never enter interpolation.
    with wave.open(str(source),"wb") as out:
        out.setparams((2,2,44100,0,"NONE","not compressed"))
        for i in range(2646):
            phase=math.tau*(i-441)/1764
            pair=(round(math.cos(phase*19)*12000),round(math.sin(phase*7)*8000))
            if not 441<=i<2205:
                pair=(30000,-30000)
            out.writeframesraw(struct.pack("<hh",*pair))
    before=hashlib.sha256(source.read_bytes()).hexdigest()
    old=c("session.attach")["revision"]
    rev=c("plugin.install",base=old,id="sourceLib",manifest=manifest,
          grants=["audio.dsp"],requestKey="grant")["revision"]
    c("audio.inspect",revision=rev,value=config,reject="missing required graph sample")
    rev=c("asset.import",base=rev,id="reed",path="assets/reed.wav",settings={"cue":"reedTone"},
          author="Engine sample test",license="Locally synthesized",distribute=True,requestKey="asset")["revision"]
    def bad(row,reason):
        graph={"duration":.1,"nodes":[dict(reader,id="v",**row)]}
        c("audio.inspect",revision=rev,value={"graphs":{"tone":graph}},reject=reason)
    bad({"end":3000},"source frames")
    bad({"end":420},"nonempty sample interval")
    bad({"rate":0},"rate must")
    bad({"file":"../private"},"project WAV ID")


    rev=p.mcp("scene.patch",base=rev,requestKey="bind",ops=[
        dict(op="game.set",field="play.audio",value=config),
        dict(op="game.set",field="play.sdk",value={"version":1,"actorView":"none"}),
        dict(op="script.set",id="game",source='return {step(){return {}}}')])["revision"]
    plan=c("audio.inspect",bake=True)
    assert plan["samples"]["ready"] and plan["samples"]["bytes"]==source.stat().st_size
    meta=plan["samples"]["files"]["reed"]
    assert (meta["channels"],meta["sourceRate"],meta["frames"])==(2,44100,2646)
    once=c("audio.render",requestKey="finite",mix={"samples":6000,"events":[{"sample":8,"cue":"once"}]})
    data=read_wave(c,once)[44:]
    assert struct.unpack_from("<hh",data,32)==(12000,0)
    assert not any(data[4*(8+1920):])
    take=c("audio.render",requestKey="sustained",mix={"samples":48000,"events":events})
    data=read_wave(c,take)[44:]
    assert data[4*831:4*(831+1920)]==data[4*(831+1920):4*(831+3840)]
    assert not any(data[4*41000:])
    assert max(abs(v) for v, in struct.iter_unpack("<h",data))<13000
    assert hashlib.sha256(source.read_bytes()).hexdigest()==before
    report={"sourceSha256":before,"sampleBank":plan["samples"],
            "nativeSha256":hashlib.sha256(data).hexdigest(),"continuous":take["report"]["continuous"]}


    if p.client:
        p.export(rev)
        report["build"]=p.build
        if browser:
            ref=p.temp/"reader.json"
            ref.write_text(json.dumps(dict(expected=report["nativeSha256"],config=config,build=p.build,
                                           library=library,events=events,samples=48000)))
            report["browser"]=json.loads(p.node("sample-reader.mjs",p.base,ref).splitlines()[-1])
    print(json.dumps(report))

if __name__=="__main__":
    with fixture("reader") as args:
        check(*args)

