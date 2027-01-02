"""Exercise public procedural audio commands, an actual game and film playback."""
import base64
import io
import json
import math
import struct
import wave
from engine_fixture import ROOT, fixture, sample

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

# The exported player's sound bank must repeat the native clips and mix.
WASM = """
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'
const [base,reference,wav]=process.argv.slice(1)
const {clips,config,mix,report}=JSON.parse(readFileSync(reference))
const native=readFileSync(wav)
const {SoundBank,initSync}=await import(pathToFileURL(join(base,'player.js')))
initSync({module:readFileSync(join(base,'player_bg.wasm'))})
const bank=new SoundBank(JSON.stringify(config))
assert.throws(()=>bank.report(),/no completed mix/)
for(const [id,expected] of Object.entries(clips)){
  assert.equal(bank.clip(id).length,2*expected.frames)
  assert.equal(JSON.parse(bank.clipInfo(id)).digest,expected.digest)
}
const pcm=bank.mix(JSON.stringify(mix)),audio=JSON.parse(bank.report())
assert.equal(audio.digest,report.digest)
assert.equal(audio.scheduled,report.scheduled)
assert.equal(pcm.length,report.samples*2)
pcm.forEach((v,i)=>{
  const x=v*32768,rounded=Math.sign(x)*Math.floor(Math.abs(x)+.5)
  assert.equal(Math.max(-32768,Math.min(32767,rounded))||0,native.readInt16LE(44+2*i))
})
console.log(JSON.stringify({graphs:Object.keys(clips).length,digest:audio.digest,frames:audio.samples}))
"""

# Use a separate player instance for clip capture, sub-tick onset and captions.
PREVIEW = """
import {previewSound} from './tests/e2e/preview-sound.mjs'
console.log(JSON.stringify(await previewSound(process.argv[1])))
"""

# The exported page plays the same clips through a muted device.
BROWSER = """
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {serve,openGPU,observe,delay} from './tests/runtime/harness.mjs'
const [root,reference]=process.argv.slice(1)
const {clips}=JSON.parse(readFileSync(reference))
const server=await serve(root)
let browser
try{
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:800,height:540}}),errors=observe(page),workers=[]
  page.on('worker',w=>workers.push(w.url()))
  await page.goto(server.url)
  const wait=async(check,label)=>{
    const stop=performance.now()+30000
    let s
    do{
      s=await page.evaluate(async()=>(await import(document.querySelector('script[type=module]').src)).inspect())
      const issue=s.failure||s.audio?.errors?.[0]||errors[0]
      if(issue)throw Error(issue)
      if(check(s))return s
      await delay(30)
    }while(performance.now()<stop)
    throw Error('Timeout '+label+' '+JSON.stringify([s.phase,s.tick,s.audio]))
  }
  const {audio:menu}=await wait(s=>s.phase==='menu'&&s.ui.focus==='begin'&&s.audio?.graphs?.ready&&s.audio.files.length,'menu')
  assert(workers.some(url=>url.endsWith('/audio-graphs.mjs')),'expected clips from a worker')
  assert.deepEqual([menu.decodePolicy,menu.decodedRates,menu.decodedBytes],['source',[16000],16000])
  assert.deepEqual(Object.fromEntries(menu.graphs.clips.map(c=>[c.id,c.digest])),
    Object.fromEntries(Object.entries(clips).map(([id,c])=>[id,c.digest])))
  await page.keyboard.press('Enter')
  const start=await wait(s=>s.phase==='playing'&&s.audio.graphs.scheduled>0,'bell')
  const first=start.audio.graphs.history.find(h=>h.cue==='bell')
  assert.deepEqual([first.eventSample,first.bus,first.sourceClipped],[2520,'effects',0])
  await page.keyboard.press('Space')
  const {audio}=await wait(s=>s.audio.graphs.history.some(h=>h.cue==='answer')&&
    s.audio.graphs.meters?.master?.peak>.00001&&s.audio.graphs.reverb?.zone,'reply')
  const answer=audio.graphs.history.find(h=>h.cue==='answer')
  assert.deepEqual([answer.graph,answer.bus,answer.pitch],['bell','ui',1.25])
  assert.equal(audio.graphs.dropped,0)
  assert.equal(audio.graphs.reverb?.zone,'hall')
  assert(audio.graphs.active.some(v=>v.looping&&v.graph==='air'))
  assert.equal(audio.graphs.meters.master.clipped,0)
  assert.deepEqual(errors,[])
  console.log(JSON.stringify({worker:true,scheduled:audio.graphs.scheduled,meter:audio.graphs.meters.master}))
}finally{
  await browser?.close()
  await server.close()
}
"""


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


def check_loop(project):
    # A second of 220.5 Hz ends in the opposite phase, so a plain crossfade fades to silence halfway.
    call = project.call
    source = project.root/"assets"/"hum.wav"
    source.parent.mkdir(exist_ok=True)
    with wave.open(str(source), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(48000)
        out.writeframes(struct.pack("<72000h", *(int(math.sin(math.tau*220.5*i/48000)*9000) for i in range(72000))))
    base = call("asset.import", base=call("session.attach")["revision"], id="hum", settings={"cue":"hum"}, path="assets/hum.wav",
                author="engine audio test", license="local test tone", distribute=True, requestKey="hum")["revision"]
    program = (ROOT/"examples/programs/audio-loop.venom").read_text()
    choice = {"asset":"hum", "bpm":120, "beats":2, "firstFrame":8640, "overlapFrames":3840, "images":False}
    call("audio.edit", mode="unknown", args=choice, reject="gridLoop")
    loop = call("script.run", source=program, input=choice, requestKey="loop")["result"]
    assert loop["before"]["worstDb"] > 10 and loop["after"]["worstDb"] < 1.5, (loop["before"], loop["after"])
    (project.root/"assets"/"loop.wav").write_bytes(base64.b64decode(loop["products"]["result"]["base64"]))
    call("asset.import", base=base, id="loop", settings={"cue":"loop"}, path="assets/loop.wav", author="engine audio test",
         license="local test tone", distribute=True, requestKey="loop-asset")
    made = call("asset.inspect", id="loop")["asset"]["settings"]["pcm"]
    assert made["sampleRate"] == made["frames"] == 48000, made
    print("Beat-length loop passed", loop["before"]["worstDb"], loop["after"]["worstDb"])


def check(project, browser):
    call = project.call
    assert call("audio.inspect")["graphs"] == []
    import_tone(project)
    ops = [{"op":"game.set", "field":f"play.audio.{field}", "value":value} for field, value in {
        "graphMix.zones":[{"id":"hall","center":[0,0,0],"halfExtents":[50,50,50],"fade":2,"send":.55}],
        "cues.beep":{"file":"tone"}, "cues.alias":{"file":"tone","pitch":1.5}}.items()]
    # A node of the audio plugin must sound like the engine nodes it stands for, here and in the exported player.
    ring = {"id":"ring","type":"envelope","input":"body","attack":.004,"decay":.2,"sustain":.1,"release":.05}
    graphs = {
        "chime":{"duration":.4,"nodes":[
            {"id":"body","type":"plugin","plugin":"audio","node":"glass","controls":{"hz":660}}, ring]},
        "chimePlain":{"duration":.4,"nodes":[
            {"id":"mod","type":"oscillator","hz":1256},
            {"id":"tone","type":"oscillator","hz":660,"modulator":"mod","depth":330},
            {"id":"body","type":"gain","input":"tone","gain":.24}, ring]}}
    ops.extend({"op":"audio.set", "id":name, "value":graph} for name, graph in graphs.items())
    game_source = """@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    let reply = ci.bool_or("reply", false) catch { _ => false }
    let out = std.bytes.Bytes.with_capacity(128u64)
    out.push_str("{\\"sounds\\":[")
    let first = true
    if tick == 3u64 {
        out.push_str("{\\"cue\\":\\"bell\\",\\"at\\":[2,1,0],\\"offsetSamples\\":120}")
        first = false
    }
    if reply {
        if !first { out.push_byte(44u8) }
        out.push_str("{\\"cue\\":\\"answer\\"}")
    }
    out.push_str("]}")
    .Ok(out.into_str_lossy())
}
"""
    ops.extend([{"op":"script.set", "id":"game", "source":game_source},
                {"op":"ui.set", "source":UI}])
    write_script = """@deterministic
pub fn run(_state: str, input: str) -> Result<str, str> {
    let _ = input
    .Ok(r#"{"calls":[{"op":"scene.build","args":{"base":"$revision","source":"$input.scene","requestKey":"scene"}},{"op":"scene.patch","args":{"base":"$revision","ops":"$input.ops","requestKey":"game"}},{"op":"audio.inspect","args":{"revision":"$revision","bake":true,"source":true}}]}"#)
}
"""
    plan = call("script.run", requestKey="write", input=dict(ops=ops, scene=sample("audio", "venom")), source=write_script)["result"]
    rev = plan["revision"]
    assert project.mcp("audio.inspect", bake=True, source=True) == plan
    assert plan["verdict"] == "pass" and len(plan["graphs"]) == 4, plan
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
    assert clips["chime"]["digest"] == clips["chimePlain"]["digest"], clips
    strange = {"duration":1, "nodes":[{"id":"a","type":"plugin","plugin":"nobody","node":"glass"}]}
    refused = lambda why, **op: call("scene.patch", base=rev, ops=[op], dryRun=True, reject=why)
    refused("plugin nobody", op="audio.set", id="strange", value=strange)
    cycle = {"duration":1, "nodes":[{"id":"a","type":"gain","input":"a"}]}
    refused("cycle", op="audio.set", id="bad", value=cycle)
    refused("bell", op="audio.remove", id="bell")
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
    info = dict(cli=True, venom=True, mcp=True, refusals=4, decoded=costs["decodedBytes"],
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
        info["wasm"] = json.loads(project.node(WASM, project.base, reference, pcm))
        info["preview"] = json.loads(project.node(PREVIEW, project.base))
        if browser:
            info["browser"] = json.loads(project.node(BROWSER, project.dist, reference).splitlines()[-1])
    dry = {"duration":0.04,"nodes":[{"id":"tone","type":"oscillator","hz":220}]}
    # As a person does it in Studio. An agent writes sound("draft", …) in the code of the scene
    staged = call("scene.patch", base=rev, byHand=True, ops=[dict(op="audio.set", id="draft", value=dry)], requestKey="draft")
    assert call("audio.inspect", id="draft", source=True)["source"] == dry
    call("scene.patch", base=staged["revision"], byHand=True, ops=[dict(op="audio.remove", id="draft")], requestKey="remove")
    assert call("audio.inspect")["graphs"] == call("audio.inspect", revision=rev)["graphs"]
    print(json.dumps(info))


if __name__ == "__main__":
    with fixture("audio") as args:
        check(*args)
        check_loop(args[0])
