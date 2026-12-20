"""Installed-package checks that do not compile anything."""
import argparse
import runpy
import subprocess
from types import SimpleNamespace

from agent import *
from engine_fixture import Project as Core
from audio import read_wave
import project
import parity


def edit(p,client):
    proof = project.pack(p)
    project.loop(p,proof)
    project.generated(p,proof)
    project.synthesizer(p,proof,client)

    # Measure the samples returned by the installed guest, independently
    # from its report. The source is a half-second 440 Hz stereo recording.
    pin = p.add("tone",tone(24000))
    independent = {}
    for op,control,settings in [("pitch","semitones",(-12,7,12)),("stretch","factor",(.5,1.5))]:
        for v in settings:
            target = 440*2**(v/12) if op == "pitch" else 440
            frames = 24000 if op=="pitch" else round(24000*v)
            spec = dict(revision="independent",images=False,steps=[
                dict(input="tone",id="out",op=op,**{control:v})])
            out = p.cook("edit",spec,[pin])
            wav = artifact(p.call,out["files"]["result"])
            m = parity.measure(wav)
            assert abs(m["hz"] - target) < 1 and m["frames"] == frames
            independent[f"{op} {v}"] = dict(**m,targetHz=target,sha256=digest(wav))
    proof["independence"] = independent
    steps, audio = parity.chain()
    pins = [p.add(name,samples) for name,samples in audio.items()]
    route = p.cook("edit",dict(revision="parallel",steps=steps),pins)
    raw = artifact(p.call,route["files"]["result"])
    for name in ("waveform","spectrogram"):
        assert parity.png(artifact(p.call,route["files"][name])) == [960,527]
    covered = {"pitch","stretch",*(op["op"] for op in steps)}
    clean,damaged=parity.recording()
    pin=p.add("crackle",damaged)
    result=p.cook("edit",read(p.package/"examples/clicks.json"),[dict(pin,id="take")])
    assert result["report"]["before"]["clicks"]["total"]==2
    assert result["report"]["after"]["clicks"]["total"]==0
    proof["repair"]=parity.compare_repair(clean,damaged,artifact(p.call,result["files"]["result"]))
    for example in ("chord","loop","clicks"):
        covered.update(op["op"] for op in read(p.package/f"examples/{example}.json")["steps"])
    assert covered == set(proof["operators"])
    proof["chain"] = dict(processors=len(steps),wav=digest(raw),cost=route["cost"],
                          clipped=route["report"]["after"]["clippedSamples"])
    save(p.out/"report.json",proof)


def over_limit(p):
    # One continuous voice. Equal priority preserves the incumbent. A
    # higher priority arrival can take its slot.
    c = p.call
    cfg = dict(reverb=0,graphMix=dict(voices=1),graphs={
        "sine":dict(continuous=True,nodes=[dict(id="src",type="oscillator",hz=245)])})
    p.rev = c("scene.patch",base=p.rev,requestKey=key(),ops=[
        dict(op="game.set",field="play.audio",value=cfg)])["revision"]

    def test():
        mix = dict(samples=9600,events=[
            dict(cue="sine",instance=k,priority=v,sample=s)
            for k,v,s in [("original",2,60),("peer",2,301),("quiet",1,800),("loud",4,2202)]])
        rendered = c("audio.render",revision=p.rev,mix=mix,requestKey=key())
        m = rendered["report"]["continuous"]
        assert (m["starts"],m["dropped"],m["stolen"]) == (2,2,1),m
        assert [x["instance"] for x in m["active"]] == ["loud"]
        return dict(starts=m["starts"],dropped=m["dropped"],stolen=m["stolen"],
             active=m["active"],pcm=digest(read_wave(c,rendered)[44:]))
    result = test()
    assert result == test()
    return result


def events(out,binary,client):
    # Use the core SDK's own event fixture via public PS, MCP, CLI and
    # exported player. A sealed release requires no separately built trace.
    env = argparse.Namespace(engine=binary,client=None,trace=binary)
    p = Core(env,out)
    home(SimpleNamespace(out=out,call=p),client)
    scene = runpy.run_path(str(HOME/"tests/plugins/sound-events.py"))
    p.rev = scene["author"](p)
    run, report = scene["verify"](p,p.rev)
    recording = p.call("run.recording",run=run)["recording"]
    seed = recording["seed"]
    other = p.call("run.start",revision=p.rev,seed=(seed+1)%65536,requestKey="other")["run"]
    p.call("run.step",run=other,ticks=10,expectedTick=0,requestKey="otherstep")
    data = p.call("run.events",run=other,kind="audio",limit=100)["rows"]
    def choices(rows):
        def parse(raw):
            return json.loads(raw) if isinstance(raw,str) else raw
        resolved = [parse(row["detail"]) for row in rows]
        return [[x["cue"],x.get("pitch"),x.get("gain")] for x in resolved
                if x.get("cue") in ("left","right")]
    first, second = choices(report["events"]),choices(data)
    assert len(first) == len(second) == 3 and first != second
    p.export(p.rev)
    assert digest((p.base/"player_bg.wasm").read_bytes()) == digest((client/"player_bg.wasm").read_bytes())
    report["build"] = p.build
    save(out/"events.json",report)
    save(out/"recording.json",recording)

    def node(script,*params):
        return json.loads(subprocess.check_output(["node",HOME/"tests/plugins"/script,p.base,*params],
                    text=True,timeout=120).splitlines()[-1])
    another = p.call("run.start",revision=p.rev,seed=seed,requestKey="checkpoint")["run"]
    mark = p.call("run.step",run=another,ticks=2,expectedTick=0,requestKey="checkstep")
    checks = {2:mark["digest"], recording["ticks"]:report["digest"]}
    replay = node("navigation_sdk.mjs",out/"recording.json",json.dumps(checks))
    assert replay["restored"] == [2]
    browser = node("sound-events.mjs",out/"events.json")
    report.update(seed=seed,choices=first,alternate=second,restoredTick=2,replay=replay,
                  plugins=0,browser=browser,engineSha256=fingerprint(binary),
                  playerSha256=digest((p.base/"player_bg.wasm").read_bytes()),
                  pressure=over_limit(p))
    save(out/"report.json",report)

