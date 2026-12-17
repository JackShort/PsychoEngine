"""Exercise public procedural audio commands, an actual game and film playback."""
import base64
import io
import json
import math
import struct
import wave
from engine_fixture import fixture, sample

UI = {
    "jsx": """
function view(v) {
  if (v.game.phase === "menu") return <screen id="title">
    <button id="begin" autofocus onPress="start">Begin</button>
  </screen>
  return <screen id="hud"><text id="press">Space for a reply</text></screen>
}
function handle(e,s,v) {
  if(e.action==="start")command("start")
}
""",
    "css": """
screen{padding:16px;gap:8px}
button{background:#23242b;color:white;height:42px;width:120px}
button:focus{background:#366852}
"""
}


def import_tone(project):
    # A quarter second of original, locally generated mono PCM.
    source = project.root/"assets"/"tone.wav"
    source.parent.mkdir(exist_ok=True)
    with wave.open(str(source), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(16000)
        out.writeframes(struct.pack("<4000h", *(
            int(math.sin(math.tau*440*i/16000)*5000) for i in range(4000))))
    project.call("asset.import", base=project.call("session.attach")["revision"],
                 id="tone", settings={"cue":"beep"}, path="assets/tone.wav",
                 author="engine audio test", license="local test tone",
                 distribute=True, requestKey="import")


def read_wave(call, rendered):
    ref = rendered["artifact"]
    assert ref["kind"] == "audio/wav"
    data = bytearray()
    while len(data) < ref["bytes"]:
        part = call("artifact.read", id=ref["id"], offset=len(data), bytes=262144)
        assert part["encoding"] == "base64" and part["data"]
        data += base64.b64decode(part["data"])
    assert len(data) == ref["bytes"]
    with wave.open(io.BytesIO(data), "rb") as source:
        assert source.getsampwidth() == source.getnchannels() == 2
        assert source.getframerate() == 48000
        assert source.getnframes() == rendered["report"]["samples"]
    return bytes(data)


def check(project, browser):
    call = project.call
    assert call("audio.inspect")["graphs"] == []
    import_tone(project)
    ops = json.loads(sample("audio", "json"))
    ops[0]["value"]["audio"]["graphMix"]["zones"] = [
        {"id":"hall","center":[0,0,0],"halfExtents":[50,50,50],"fade":2,"send":.55}]
    ops[0]["value"]["audio"]["cues"].update({
        "beep":{"file":"tone"}, "alias":{"file":"tone","pitch":1.5}})
    ops.extend([{"op":"script.set", "id":"game", "source":sample("audio","js")},
                {"op":"ui.set", "source":UI}])
    plan = call("script.run", requestKey="write", input=dict(ops=ops), source="""
      const r=await call("scene.patch",{base:ctx.revision,ops:ctx.input.ops,requestKey:"game"})
      return await call("audio.inspect",{revision:r.revision,bake:true,source:true})
    """)["result"]
    rev = plan["revision"]
    assert project.mcp("audio.inspect", bake=True, source=True) == plan
    assert plan["verdict"] == "pass" and len(plan["graphs"]) == 2, plan
    costs = plan["files"]
    assert costs["decodeRate"] == 16000 and costs["encodedBytes"] == 8044, costs
    assert costs["decodePolicy"] == "source" and costs["decodeRates"] == [16000]
    assert costs["decodedBytes"] == 16000 and len(costs["files"]) == 1, costs
    assert sorted(costs["files"][0]["cues"]) == ["cues.alias","cues.beep"]
    preview = call("audio.inspect", value={"music":{"file":"missing"}})
    assert preview["preview"] and preview["verdict"] == "fail"
    assert "missing" in str(preview["files"]["issues"])
    clips = {g["id"]:g["clip"] for g in plan["graphs"]}
    assert clips["bell"]["frames"]==35520 and clips["air"]["frames"]==48000, clips
    assert all(0.01<c["levels"]["peak"]<1 and not c["levels"]["clipped"]
               for c in clips.values()), clips
    cycle = {"duration":1, "nodes":[{"id":"a","type":"gain","input":"a"}]}
    call("audio.set", base=rev, id="bad", value=cycle, dryRun=True, reject="cycle")
    call("audio.remove", base=rev, id="bell", dryRun=True, reject="bell")
    call("audio.render", mix={"events":[{"sample":8,"tick":0,"cue":"bell"}]},
         requestKey="bad-time", reject="choose either tick or sample")
    assert call("session.attach")["revision"] == rev

    mix = {"samples":28000, "loops":False, "events":[
        {"id":"front","cue":"bell","sample":1200},
        {"id":"rear","cue":"answer","tick":8,"offsetSamples":63,"at":[-3,1,-1],"pitch":1.1},
        {"id":"rear","cue":"bell","tick":11}],
        "listeners":[{"sample":0,"eye":[0,0,0],"target":[0,0,-1]},
                     {"sample":12000,"eye":[-1,1,1],"target":[0,0,-1],"roll":0.24},
                     {"sample":16000,"cut":True,"eye":[2,1,2],"target":[-1,0,0],
                      "gains":{"effects":0.8,"ui":0.6}}]}
    rendered = call("audio.render", mix=mix, requestKey="test")
    assert rendered == call("audio.render", mix=mix, requestKey="test")
    report = rendered["report"]
    assert report["scheduled"]==2 and report["drops"][0]["reason"]=="duplicate", report
    assert report["maxActive"]==2 and report["clipped"]==0 and .01<report["peak"]<1
    assert math.isclose(report["reverb"]["peakSend"],.55,rel_tol=1e-6)
    assert plan["impulseBytes"] == 4*4*96000
    assert report["voices"][1]["initialPan"] < 0 and report["voices"][1]["start"] == 6463
    assert rendered["physicalOutput"] == "unmeasured"
    raw = read_wave(call, rendered)
    assert raw[44:44+4800] == bytes(4800) and any(raw[44+4800:])
    assert project.mcp("audio.render", mix=mix, requestKey="other")["report"] == report

    run = call("run.start", revision=rev, seat=0, requestKey="play")["run"]
    for tick, axes in [(12,{"reply":1}),(13,{})]:
        command = dict(id="cmd-"+str(tick), action="input", input=axes, tick=tick, seat=0)
        call("run.input", run=run, expectedTick=0, command=command, requestKey=command["id"])
    call("run.step", run=run, expectedTick=0, ticks=93, requestKey="advance")
    state = call("play.inspect", run=run)
    take = call("audio.render", run=run, requestKey="automatic")
    timeline = take["report"]
    assert timeline["scheduled"] == 3 and take["source"]["events"] == 2, take
    assert timeline["samples"] == 94*800 and timeline["voices"][0]["looping"]
    assert [v["start"] for v in timeline["voices"]] == [0,2520,9600], take
    assert [v["bus"] for v in timeline["voices"]] == ["ambient","effects","ui"]
    full = read_wave(call, take)
    crop = call("audio.render", run=run, requestKey="crop",
                mix={"offset":8000,"samples":47000})
    assert read_wave(call,crop)[44:] == full[44+8000*4:44+55000*4]
    # fromTick preserves loop phase. An offset replays previous room tails too.
    bed = call("audio.render", run=run, mix={"stem":"ambient"}, requestKey="bed")
    tail = call("audio.render", run=run, mix={"stem":"ambient"}, fromTick=80, requestKey="tail")
    assert read_wave(call,tail)[44:] == read_wave(call,bed)[44+800*80*4:]
    wet = call("audio.render", run=run, mix={"offset":800*80}, requestKey="decay")
    assert read_wave(call,wet)[44:] == full[44+800*80*4:]
    assert call("play.inspect", run=run) == state
    call("audio.render", run=run, fromTick=94, reject="fromTick", requestKey="range")
    info = dict(cli=True, psychoscript=True, mcp=True, refusals=4, decoded=costs["decodedBytes"],
                replay=timeline["digest"], clipped=timeline["clipped"], peak=timeline["peak"])

    if project.client:
        project.export(rev)
        info["ledger"] = project.compare(run)
        assert (project.base/"audio-graphs.mjs").is_file()
        assert (project.base/"audio"/"tone.wav").stat().st_size == 8044
        reference = project.temp/"reference.json"
        pcm = project.temp/"reference.wav"
        pcm.write_bytes(raw)
        reference.write_text(json.dumps(dict(clips=clips,config=plan["source"],mix=mix,report=report)))
        info["wasm"] = json.loads(project.node("audio_wasm.mjs", project.base, reference, pcm))
        if browser:
            info["browser"] = json.loads(project.node(
                "audio_browser.mjs", project.dist, project.base, reference))
    dry = {"duration":0.04,"nodes":[{"id":"tone","type":"oscillator","hz":220}]}
    staged = call("audio.set", base=rev, id="draft", value=dry, requestKey="draft")
    assert call("audio.inspect", id="draft", source=True)["source"] == dry
    call("audio.remove", base=staged["revision"], id="draft", requestKey="remove")
    assert call("audio.inspect")["graphs"] == call("audio.inspect", revision=rev)["graphs"]
    print(json.dumps(info))


if __name__ == "__main__":
    with fixture("audio") as args:
        check(*args)
