"""Play a game whose sound graphs have clocks, triggers and a value of their own: natively, in Wasm and in a browser."""
import json
from audio import UI, read_wave
from engine_fixture import fixture, sample

SCRIPT = """
@derive(std.Json)
pub struct State { pub rpm: f64 = 0.0 }

@derive(std.Json)
struct Tuning { rpm: f64 }

@derive(std.Json)
struct Start {
    instance: str
    parameters: Tuning
}

@derive(std.Json)
struct Plain { instance: str }

pub fn step(mut s: State, mut f: pe.Frame) {
    if f.tick == 1u32 {
        f.sound("arp", Plain { instance: "song" })
        f.sound("motor", Start { instance: "car-7", parameters: Tuning { rpm: 0.3 } })
        f.sound("motor", Plain { instance: "tractor" })
    }
    if f.tick == 10u32 { f.tune_sound("car-7", "rpm", 0.8, 40u32) }
    if f.tick % 15u32 == 0u32 { f.tune_sound("car-7", "hit", 1.0, 0u32) }
    if f.tick == 20u32 { f.sound_parameter("rpm", 0.5, 0u32) }
    s.rpm = f.sound_value("rpm") ?? 0.0
}
"""

MOTOR = {"continuous": True, "bus": "effects", "gain": .2, "nodes": [
    {"id": "tone", "type": "oscillator", "wave": "sawtooth", "hz": {"parameter": "rpm", "scale": 320, "bias": 110}},
    {"id": "knock", "type": "adsr", "trigger": {"parameter": "hit"}, "attack": .001, "decay": .06, "sustain": 0, "release": .01},
    {"id": "body", "type": "multiFilter", "input": "tone", "hz": {"node": "knock", "scale": 4000, "bias": 500}}]}

WASM = """
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'
const [base,reference,wav]=process.argv.slice(1)
const {config,mix,report}=JSON.parse(readFileSync(reference)),native=readFileSync(wav)
const {SoundBank,initSync}=await import(pathToFileURL(join(base,'player.js')))
initSync({module:readFileSync(join(base,'player_bg.wasm'))})
const bank=new SoundBank(JSON.stringify(config))
const pcm=bank.mix(JSON.stringify(mix)),audio=JSON.parse(bank.report())
let differ=0
pcm.forEach((v,i)=>{
  const x=v*32768,rounded=Math.sign(x)*Math.floor(Math.abs(x)+.5)
  if((Math.max(-32768,Math.min(32767,rounded))||0)!==native.readInt16LE(44+2*i))differ++
})
assert.equal(pcm.length,report.samples*2)
assert.equal(differ,0)
assert.equal(audio.digest,report.digest)
console.log(JSON.stringify({frames:audio.samples,digest:audio.digest}))
"""

BROWSER = """
import assert from 'node:assert/strict'
import {serve,openGPU,observe,delay} from './tests/runtime/harness.mjs'
const server=await serve(process.argv[1])
let browser
try{
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:800,height:540}}),errors=observe(page)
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
  await wait(s=>s.phase==='menu'&&s.ui.focus==='begin'&&s.audio?.graphs?.ready,'menu')
  await page.keyboard.press('Enter')
  const stream=s=>s.audio?.stream??s.audio?.graphs?.continuous?.state
  const s=await wait(s=>s.phase==='playing'&&s.tick>90&&stream(s)?.active.length===3&&
    s.audio.graphs.meters?.master?.peak>.01,'sound')
  const state=stream(s),voice=id=>state.active.find(v=>v.instance===id)
  console.log(JSON.stringify({tick:s.tick,meter:s.audio.graphs.meters.master,shared:state.parameters,
    own:voice('car-7').parameters,tractor:voice('tractor').parameters??null,missed:state.missedParameters??0,
    dropped:state.dropped,late:s.audio.late,underruns:s.audio.underruns,errors}))
}finally{
  await browser?.close()
  await server.close()
}
"""


def check(project, browser):
    call = project.call
    scene = "pub fn scene() needs { Scene } {\n    camera([0.0, 2.0, 8.0], [0.0, 1.0, 0.0])\n" + sample("sound-graph-nodes", "venom") + "}\n"
    rev = call("scene.build", base=call("session.attach")["revision"], source=scene, requestKey="scene")["revision"]
    audio = {"reverb": 0, "graphs.motor": MOTOR, "parameters.rpm": {"min": 0, "max": 1, "default": 0, "smoothMs": 60},
             "parameters.hit": {"trigger": True}}
    rev = call("scene.patch", base=rev, requestKey="game", ops=[
        *({"op": "game.set", "field": f"play.audio.{field}", "value": value} for field, value in audio.items()),
        {"op": "script.set", "id": "game", "source": SCRIPT},
        {"op": "ui.set", "source": UI}])["revision"]
    plan = call("audio.inspect", source=True)
    assert plan["verdict"] == "pass", plan
    call("scene.patch", base=rev, dryRun=True, reject="tonality", ops=[{"op": "audio.set", "id": "bad", "value": {
        "continuous": True, "nodes": [{"id": "a", "type": "clock", "tonality": 3}]}}])

    mix = {"samples": 48000, "events": [
        {"sample": 0, "cue": "arp", "instance": "song"},
        {"sample": 100, "cue": "motor", "instance": "car-7", "parameters": {"rpm": .3}},
        {"sample": 900, "cue": "motor", "instance": "tractor"},
        {"sample": 9000, "parameter": "rpm", "value": .8, "instance": "car-7"},
        {"sample": 15000, "parameter": "hit", "value": 1},
        {"sample": 30000, "stop": "tractor"}]}
    made = call("audio.render", mix=mix, requestKey="mix")
    raw = read_wave(call, made)
    # Another value for one sound is heard from its sample on, and not before.
    other = dict(mix, events=[dict(e, value=.2) if e.get("value") == .8 else e for e in mix["events"]])
    heard = read_wave(call, call("audio.render", mix=other, requestKey="other"))
    cut = 44 + 9000*4
    assert heard[44:cut] == raw[44:cut] and heard[cut:] != raw[cut:]

    run = call("run.start", revision=rev, seat=0, requestKey="play")["run"]
    call("run.step", run=run, expectedTick=0, ticks=60, requestKey="advance")
    take = call("audio.render", run=run, requestKey="take")
    full = read_wave(call, take)
    tail = call("audio.render", run=run, fromTick=30, requestKey="tail")
    assert read_wave(call, tail)[44:] == full[44 + 30*800*4:]
    assert .01 < take["report"]["peak"] < 1, take["report"]
    info = {"peak": take["report"]["peak"], "digest": take["report"]["digest"]}
    if project.client:
        project.export(rev)
        reference, pcm = project.temp/"reference.json", project.temp/"reference.wav"
        pcm.write_bytes(raw)
        reference.write_text(json.dumps({"config": plan["source"], "mix": mix, "report": made["report"]}))
        info["wasm"] = json.loads(project.node(WASM, project.base, reference, pcm))
        if browser:
            seen = info["browser"] = json.loads(project.node(BROWSER, project.dist).splitlines()[-1])
            assert abs(seen["own"]["rpm"]["value"] - .8) < 1e-6 and not seen["tractor"], seen
            assert abs(seen["shared"]["rpm"]["value"] - .5) < 1e-6, seen
            assert not seen["missed"] and not seen["dropped"] and not seen["errors"], seen
    print(json.dumps(info))


if __name__ == "__main__":
    with fixture("audio-graph-nodes") as args:
        check(*args)
