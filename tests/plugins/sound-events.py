"""Live and replay checks for event choices, sub-tick offsets and virtual voices."""
import hashlib
import json
import math
from pathlib import Path
import os
import struct
import wave
from engine_fixture import fixture

AUDIO=dict(
    parameters={"speed":{"default":0,"min":0,"max":1,"smoothMs":10}},
    voiceLimits={"tracked":1},
    cues={"voice":{"file":"source","bus":"dialogue","priority":5},
          "bed":{"file":"source","bus":"music","priority":1},
          "heel":{"file":"source","bus":"effects"}},
    graphs={k:dict(duration=.12,nodes=[dict(id="tone",type="oscillator",hz=f)])
            for k,f in [("left",320),("right",470)]},
    soundEvents={"walk":{"layers":[
        {"noRepeat":True,"variants":[{"cue":"left","weight":3,"pitchSpread":.06},
                                     {"cue":"right","gainSpread":.12}]},
        {"when":{"parameter":"speed","min":.5},"afterSamples":820,"variants":[{"cue":"heel"}]}]}})
SCRIPT="""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let t = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    let clock = ci.field("soundClock") catch { _ => std.json.Cursor.new("{}") }
    let sample = clock.u64_or("sample", 0u64) catch { _ => 0u64 }
    let rate = clock.u64_or("rate", 0u64) catch { _ => 0u64 }
    let sp = ci.field("soundParameters") catch { _ => std.json.Cursor.new("{}") }
    let absent = sp.f64_or("absent", -1.0f64) catch { _ => -1.0f64 }
    let speed = sp.f64_or("speed", 0.0f64) catch { _ => 0.0f64 }
    if sample != t * 800u64 || rate != 48000u64 || absent != -1.0f64 {
        return .Err("clock")
    }
    if t == 2u64 && speed != 1.0f64 {
        return .Err("parameter ramp")
    }
    let out = std.bytes.Bytes.with_capacity(512u64)
    out.push_str("{\\"state\\":{\\"speed\\":${speed}},\\"sounds\\":[")
    if t == 1u64 {
        out.push_str("{\\"parameter\\":\\"speed\\",\\"value\\":1,\\"offsetSamples\\":200},{\\"event\\":\\"walk\\",\\"id\\":\\"first\\",\\"offsetSamples\\":21},{\\"event\\":\\"walk\\",\\"id\\":\\"first\\",\\"offsetSamples\\":21},{\\"cue\\":\\"bed\\",\\"instance\\":\\"quiet\\"},{\\"cue\\":\\"voice\\",\\"instance\\":\\"line\\"}")
    }
    if t == 2u64 {
        let next_sample = sample + 1000u64
        out.push_str("{\\"event\\":\\"walk\\",\\"id\\":\\"next\\",\\"sample\\":${next_sample}}")
    }
    if t == 5u64 {
        out.push_str("{\\"instance\\":\\"line\\",\\"action\\":\\"stop\\"}")
    }
    if t == 6u64 {
        out.push_str("{\\"parameter\\":\\"speed\\",\\"value\\":0,\\"offsetSamples\\":50}")
    }
    if t == 7u64 {
        out.push_str("{\\"event\\":\\"walk\\",\\"id\\":\\"last\\"}")
    }
    out.push_str("]}")
    .Ok(out.into_str_lossy())
}
"""

def author(p):
    raw=struct.pack("<48000h",*(round(8192*math.sin(i*math.tau*330/48000)) for i in range(48000)))
    source=p.root/"assets"/"probe.wav"
    source.parent.mkdir(exist_ok=True)
    with wave.open(str(source),"wb") as f:
        f.setparams((1,2,48000,0,"NONE",""))
        f.writeframes(raw)
    base=p.call("session.attach")["revision"]
    rev=p.call("asset.import",base=base,path="assets/probe.wav",id="source",settings={"cue":"bed"},
        author="local test",distribute=True,license="original generated tone",requestKey="wav")["revision"]
    ops=[dict(op="game.set",field="play.audio",value=AUDIO),
         dict(op="game.set",field="play.sdk",value=dict(version=1,actorView="none")),
         dict(op="script.set",id="game",source=SCRIPT)]
    return p.call("scene.patch",base=rev,ops=ops,requestKey="author")["revision"]


def verify(p,rev):
    run=p.call("run.start",revision=rev,requestKey="start")["run"]
    cursor={}
    def step(start,end,k):
        out=p.call("run.step",run=run,ticks=end-start,expectedTick=start,requestKey=k)
        assert out["tick"]==end,out.get("error")
        game=p.call("play.inspect",run=run)
        assert cursor.setdefault(str(end),game["soundCursors"])==game["soundCursors"]
        return out["digest"],game["soundTimeline"]
    assert step(0,1,"first")[1]["pending"]==1
    assert step(1,2,"second")[1]["pending"]==2
    snap=p.call("run.snapshot",run=run,expectedTick=2,requestKey="snapshot")["snapshot"]
    step(2,5,"to-five")
    end=step(5,10,"done")
    assert end[1]["parameters"]["speed"]==0 and end[1]["pending"]==0
    p.call("run.restore",run=run,expectedTick=10,snapshot=snap,requestKey="restore")
    assert end==step(2,10,"again")
    rows=p.call("run.events",run=run,kind="audio",limit=100)["rows"]
    data=[]
    for row in rows:
        item=row["detail"]
        if isinstance(item,str):
            item=json.loads(item)
        if "cursor" not in item and "cue" in item:
            data.append((row["tick"]*800+item.get("offsetSamples",0),item["cue"]))
    assert [x[0] for x in data]==[821,1641,2600,3420,5600],data
    a,b,c,d,e=[x[1] for x in data]
    assert a==e and a!=c and b==d=="heel"
    return run,dict(digest=end[0],cursors=cursor,sounds=data,events=rows)

if __name__=="__main__":
    with fixture("sound-events") as (p,browser):
        rev=author(p)
        run,report=verify(p,rev)
        if p.client:
            p.export(rev)
            report["build"]=p.build
            report["ledger"]=p.compare(run)
            report["wasm"]=hashlib.sha256((p.base/"player_bg.wasm").read_bytes()).hexdigest()
            if browser:
                file=p.temp/"report.json"
                file.write_text(json.dumps(report))
                report["browser"]=json.loads(p.node("sound-events.mjs",p.base,file).splitlines()[-1])
        if "AUDIO_EVENTS_PROOF" in os.environ:
            Path(os.environ["AUDIO_EVENTS_PROOF"]).write_text(json.dumps(report,indent=2)+"\n")
        print(json.dumps({k:v for k,v in report.items() if k not in ("events","cursors")}))
