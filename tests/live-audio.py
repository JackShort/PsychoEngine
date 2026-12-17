"""Live, muted Web Audio capture, substitution, restoration and continuous controls.

Set LIVE_AUDIO_EVIDENCE_DIR to retain private verification artifacts. The default
tones are test signals. Set LIVE_AUDIO_SOURCE_WAV and LIVE_AUDIO_REPAIR_WAV
together to exercise an authorized file and its separately baked replacement.
"""
from engine_fixture import fixture
from audio import UI
import base64
import hashlib
import io
import json
import math
import os
from pathlib import Path
import struct
import time
import wave


def digest(data):
    return hashlib.sha256(data).hexdigest()


def tone(hz):
    data = io.BytesIO()
    with wave.open(data, "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(44100)
        frames = 8820
        out.writeframes(struct.pack(f"<{frames}h", *(
            round(math.sin(math.tau*hz*i/44100)*7500) for i in range(frames))))
    return data.getvalue()


def config(base=120):
    return {"parameters":{"rpm":{"min":0,"max":1,"default":.2,"smoothMs":10}},
            "reverb":0, "cues":{"beep":{"file":"original","bus":"dialogue"}},
            "graphs":{"engine":{"continuous":True,"bus":"effects","nodes":[
                {"id":"tone","type":"oscillator","hz":{"parameter":"rpm","scale":300,"bias":base}},
                {"id":"level","type":"gain","input":"tone","gain":.19}]}}}


def artifact(p, ref):
    data = bytearray()
    while len(data) < ref["bytes"]:
        chunk = p.call("artifact.read", id=ref["id"], offset=len(data), bytes=262144)
        assert chunk["encoding"] == "base64" and chunk["data"]
        data.extend(base64.b64decode(chunk["data"]))
    assert len(data) == ref["bytes"]
    assert digest(data) == ref["metadata"]["sha256"]
    return bytes(data)


def add(p, data, name, cue, base):
    path = f"assets/{name}.wav"
    (p.root / "assets").mkdir(exist_ok=True)
    (p.root / path).write_bytes(data)
    return p.call("asset.import", base=base, id=name, path=path, settings={"cue":cue},
                  license=os.getenv("LIVE_AUDIO_LICENSE", "Original test signals"),
                  author=os.getenv("LIVE_AUDIO_AUTHOR", "Engine audio test"), distribute=True,
                  requestKey="add"+name)["revision"]


def scenes(p, source, repair):
    rev = add(p, source, "original", "beep", p.call("session.attach")["revision"])
    controls = {"move":False,"actions":[{"id":"playtone","key":"KeyY"},
        {"id":"retune","key":"KeyI"},{"id":"halt","key":"KeyU"}]}
    script = """return {step(f){
      if(f.pressed.playtone){
        f.soundParameter("rpm",.2,7)
        f.sound("engine",{instance:"gameVoice",offsetSamples:11})
      }
      if(f.pressed.retune)f.soundParameter("rpm",.8,43)
      if(f.pressed.halt)f.stopSound("gameVoice",33)
    }}"""
    rev = p.mcp("scene.patch", base=rev, requestKey="scene", ops=[
        dict(op="game.set",field="play.audio",value=config()),
        dict(op="game.set",field="play.controls",value=controls),
        dict(op="game.set",field="play.sdk",value={"version":1,"actorView":"none"}),
        dict(op="ui.set", source=UI),
        dict(op="script.set",id="game",source=script)])["revision"]
    p.export(rev)
    for path in p.base.glob("*.mjs"):
        assert b"__developmentAudio" not in path.read_bytes(), path
    assert not any(p.dist.rglob("audio-page.mjs"))
    alt = add(p, repair, "repaired", "alternate", rev)
    new = p.call("scene.patch", base=alt, requestKey="pitch", ops=[
        dict(op="game.set",field="play.audio",value=config(450))])["revision"]
    return rev, alt, new


def player(p, source, repair, generated):
    c = p.call
    rev, alt, new = scenes(p, source, repair)
    out = os.getenv("LIVE_AUDIO_EVIDENCE_DIR")
    if out:
        Path(out).mkdir(parents=True, exist_ok=True)

    def write(name, data):
        if out:
            if isinstance(data, dict):
                data = json.dumps(data, indent=2).encode()
            (Path(out)/name).write_bytes(data)

    def runtime(op, tag, **kw):
        return c("runtime."+op, requestKey=tag, **kw)

    host = runtime("open", "open", build=p.build, controls=True, width=800, height=500)
    instance = host["instance"]
    try:
        readonly = runtime("attach", "read", instance=instance)["attachment"]
        handle = runtime("attach", "control", instance=instance, access="control")["attachment"]
        reader = p.mcp("runtime.audio", attachment=readonly)
        assert reader["build"] == p.build and reader["instance"] == instance
        assert reader.get("available") or reader["unavailable"], reader
        runtime("audition", "denied", attachment=readonly, action="preview", cue="beep",
                revision=alt, asset="repaired", reject="runtime_read_only")
        runtime("audioCapture", "deniedTap", attachment=readonly, reject="runtime_read_only")
        runtime("input", "play", attachment=handle, actions=[
            {"type":"press","key":"Enter"}, {"type":"wait","ms":300}])

        def inspect():
            return c("runtime.audio", attachment=readonly)
        for _ in range(70):
            info = inspect()
            if info["available"] and info["mixer"].get("graphs",{}).get("continuous",{}).get("ready"):
                break
            time.sleep(.12)
        write("listener.json", info)
        assert info["available"], str(info)[:1800]
        assert info["mixer"]["graphs"]["continuous"]["ready"], info["mixer"]
        assert "original" in info["mixer"]["files"], info["mixer"]["files"]
        assert info["listener"]["id"] == "camera" and info["clock"]["sample"] > 0
        rate = info["sampleRate"]
        missing = c("runtime.audio", attachment=readonly, listener="gone")
        assert not missing["available"] and missing["unavailable"]
        elapsed = runtime("audioCapture","elapsed", attachment=handle, range=[1,128])
        assert not elapsed["available"] and elapsed["droppedRanges"] == [[1,128]]
        assert not elapsed.get("artifact")
        runtime("audioCapture","dup",attachment=handle,buses=["effects"]*2,reject="duplicate")
        runtime("audioCapture","double",attachment=handle,buses=["master","ui"],reject="master")
        runtime("audioCapture","off",attachment=handle,frames=0,reject="request 1")
        runtime("audioCapture","out",attachment=handle,frames=50,events=[dict(cue="beep",offset=50)],
                reject="within the sample")
        runtime("audition","badChecksum",attachment=handle,action="preview",cue="beep",revision=alt,
                asset="repaired",sha256="0"*64,reject="checksum")

        receipts = {}
        interrupted = []
        def capture(tag, buses, events, n, **options):
            spec = dict(listener="camera", buses=buses, attachment=handle, events=events, **options)
            if not options:
                spec.update(frames=n, leadSamples=7000)
            key = tag
            for attempt in range(3):
                take = runtime("audioCapture", key, **spec)
                if not take.get("gap") or options or attempt == 2:
                    break
                assert not take["complete"] and take["droppedRanges"]
                assert take["diagnostics"]["captureDiscontinuity"]
                interrupted.append(dict(tag=key,gap=take["diagnostics"]["captureDiscontinuity"],
                                        dropped=take["droppedRanges"]))
                write(key+"-partial.json",take)
                # A missed browser render quantum terminates the tap. Keep its
                # partial receipt. Let any scheduled tail finish before a new
                # independent measurement, never fill or relabel the missing audio.
                time.sleep((take["missingFrames"]+rate*.08)/rate)
                key = tag+str(attempt+2)
            write(tag+".json",take)
            assert take["available"] and take["complete"], str(take)[:1600]
            assert take["frames"] == n and take["range"] == take["requested"]
            assert take["sampleRate"] == rate and take["channels"] == 2
            assert take["instance"] == instance and take["build"] == p.build and take["revision"] == rev
            assert take["source"] == "live game mix" and take["buses"] == buses
            assert len(take["stamps"]) >= 2 and take["stamps"][0]["sample"] <= take["range"][0]
            assert take["stamps"][-1]["sample"] >= take["range"][1]
            assert all(row["tick"] is not None and row["frame"] is not None for row in take["stamps"])
            assert take["diagnostics"]["physicalOutput"] == "unmeasured"
            assert take["diagnostics"]["clockBracketed"]
            assert take["analysis"]["levels"]["samplePeak"] > .005, str(take)[:1000]
            assert all(e["accepted"] and abs(e["sample"]-e["scheduledSample"])<=1 for e in take["scheduled"])
            wav = artifact(p, take["artifact"])
            with wave.open(io.BytesIO(wav)) as f:
                assert (f.getframerate(),f.getnframes(),f.getsampwidth(),f.getnchannels()) == (rate,n,2,2)
            raw = artifact(p, take["floatArtifact"])
            assert len(raw)==n*8
            pcm = [lr[0] for lr in struct.iter_unpack("<ff",raw)]
            visual = artifact(p, take["visual"])
            assert visual[:8] == bytes.fromhex("89504e470d0a1a0a")
            write(tag+".wav",wav)
            write(tag+".png",visual)
            if tag=="before":
                assert runtime("audioCapture",key,**spec)==take
            receipts[tag] = dict(sha256=digest(wav),floatSha256=digest(raw),pngSha256=digest(visual),
                              levels=take["analysis"]["levels"],interval=take["range"],
                              dominantHz=take["analysis"]["spectrum"]["dominantBinHz"],
                              buses=take["meters"],scheduled=take["scheduled"])
            return take, pcm

        def seconds(data):
            with wave.open(io.BytesIO(data)) as f:
                return f.getnframes()/f.getframerate()
        length = max(seconds(source),seconds(repair))
        repeats = 2 if length < 2 else 1
        n = math.ceil(rate*(length*repeats+.13))
        assert n <= 384000, "choose shorter test media"
        settings=(["dialogue"], [dict(cue="beep",repeat=repeats,offset=round(.04*rate))], n)
        before, a = capture("before",*settings)
        audition = dict(attachment=handle,action="preview",cue="beep",revision=alt,
                        asset="repaired",sha256=digest(repair))
        held = runtime("audition","newFile",**audition)
        token = held["preview"]["preview"]
        assert held["preview"]["sha256"] == digest(repair)
        assert runtime("audition","newFile",**audition)==held
        runtime("audition","stale",attachment=handle,action="restore",preview="older",reject="Preview ID")
        after, b = capture("after",*settings)
        assert after["preview"]["preview"] == token
        restored = runtime("audition","undo",attachment=handle,action="restore",preview=token)
        assert restored["restored"]["preview"] == token and not restored.get("preview")
        undo, a2 = capture("restored",*settings)
        assert before["analysis"]["axes"] == after["analysis"]["axes"]
        assert before["listener"]["id"] == after["listener"]["id"]
        assert sum(abs(i-j) for i,j in zip(a,b))/n > 1e-5
        assert max(abs(i-j) for i,j in zip(a,a2)) < .00005
        if generated:
            assert abs(receipts["before"]["dominantHz"]-440)<40
            assert abs(receipts["after"]["dominantHz"]-880)<40
        play = runtime("audition","standalone",attachment=handle,action="play",cue="beep")
        assert play["scheduled"][0]["accepted"]
        runtime("audition","missingVoice",attachment=handle,action="play",
                events=[dict(cue="engine")],reject="stable instance")
        runtime("audition","wrongRange",attachment=handle,action="play",
                events=[dict(parameter="rpm",value=2)],reject="out-of-range")
        def controls(label, value=1):
            return [dict(parameter="rpm",value=.2,offset=0),
                    dict(cue="engine",instance=label,offset=round(.04*rate)),
                    dict(parameter="rpm",value=value,offset=round(.3*rate)),
                    dict(stop=label,offset=round(.535*rate))]

        def estimate(samples, t):
            part = samples[round(rate*t):round(rate*(t+.14))]
            return sum(1 for a,b in zip(part,part[1:]) if a<=0<b)/.14
        graph,signal = capture("automation",["effects"],controls("voice"),round(rate*.7))
        change = graph["diagnostics"]
        assert change["after"]["state"]["starts"] - change["before"]["state"]["starts"] == 1
        assert change["after"]["state"]["stops"] - change["before"]["state"]["stops"] == 1
        assert change["after"]["state"]["edits"] - change["before"]["state"]["edits"] == 2
        assert not change["after"]["state"]["active"]
        assert abs(estimate(signal,.1)-180)<10 and abs(estimate(signal,.355)-420)<10
        assert .01 < min(max(abs(v) for v in signal[i:i+256])
                         for i in range(round(rate*.26),round(rate*.34),256))
        assert not change["lateStreamCommands"]
        assert change["lateTransportCommands"]==0 and change["lateListenerCommands"]==0
        assert change["after"]["listenerLeadSamples"]>=576 and change["transportCommands"]>=4
        blend=controls("blend")
        blend.insert(2,dict(cue="beep",offset=round(.12*rate)))
        combined,_ = capture("simultaneous",["effects","dialogue"],blend,round(rate*.7))
        assert all(r["peak"]>.005 for r in combined["meters"])
        preview = runtime("audition","graph",attachment=handle,action="preview",
                          revision=new,graph="engine",cue="engine")["preview"]
        assert preview["continuous"] and preview["kind"]=="graph"
        live,signal = capture("alternativeGraph",["effects"],controls("alternate"),round(rate*.7))
        assert abs(estimate(signal,.1)-510)<10 and abs(estimate(signal,.355)-750)<10
        assert live["diagnostics"]["previewStream"]["state"]["starts"]==1
        runtime("audition","restoreGraph",attachment=handle,action="restore",preview=preview["preview"])
        start = inspect()["clock"]["sample"]+round(rate*.6)
        frames = round(rate*.7)
        master,signal = capture("master",["master"],controls("restored"),frames,range=[start,start+frames])
        assert master["tap"]=="post-limiter game output" and abs(estimate(signal,.1)-180)<10
        # No audition events in these two taps. The game script owns its
        # sustained voice and receives actual key transitions through the page.
        def key(letter):
            runtime("input","key"+letter,attachment=handle,actions=[
                dict(type="down",key=letter),dict(type="wait",ms=85),
                dict(type="up",key=letter),dict(type="wait",ms=175)])
            return inspect()["mixer"]["graphs"]["continuous"]["state"]
        key("y")
        first,signal=capture("game",["effects"],[],round(rate*.32))
        playing=first["diagnostics"]["after"]["state"]
        assert len(playing["active"])==1 and playing["active"][0]["instance"]=="gameVoice"
        assert abs(estimate(signal,.06)-180)<10
        key("i")
        other,signal=capture("gameRetuned",["effects"],[],round(rate*.32))
        retuned=other["diagnostics"]["after"]["state"]
        assert len(retuned["active"])==1 and retuned["active"][0]["start"]==playing["active"][0]["start"]
        assert retuned["starts"]==playing["starts"] and retuned["edits"]==playing["edits"]+1
        assert abs(estimate(signal,.06)-360)<10
        assert not key("u")["active"]
        held=runtime("audition","detachFile",**audition)["preview"]
        other=runtime("attach","alternateAuthor",instance=instance,access="control")["attachment"]
        runtime("audition","unauthorizedUndo",action="restore",attachment=other,
                preview=held["preview"],reject="does not own")
        runtime("detach","quit",attachment=handle)
        assert not inspect().get("preview")
        assert c("session.attach")["revision"]==new
        assert digest((p.root/"assets/original.wav").read_bytes())==digest(source)
        write("proof.json",dict(instance=instance,build=p.build,revision=rev,original=digest(source),
                                alternateRevision=alt,replacement=digest(repair),receipts=receipts,
                                interrupted=interrupted))
        print(json.dumps({"build":p.build,"rate":rate,"ok":list(receipts)}))
    finally:
        runtime("close", "close", instance=instance)


def main():
    paths=[os.getenv("LIVE_AUDIO_"+suffix+"_WAV") for suffix in ("SOURCE","REPAIR")]
    if any(paths):
        assert all(paths) and os.getenv("LIVE_AUDIO_LICENSE") and os.getenv("LIVE_AUDIO_AUTHOR")
        source, repair = (Path(p).read_bytes() for p in paths)
    else:
        source, repair = tone(440), tone(880)
    with fixture("live-audio") as (p,browser):
        if browser:
            player(p,source,repair,not any(paths))
        else:
            assert p.client, "supply --client, and --browser for live coverage"
            scenes(p,source,repair)
            print(json.dumps({"build":p.build,"status":"static export only"}))


if __name__ == "__main__":
    main()

