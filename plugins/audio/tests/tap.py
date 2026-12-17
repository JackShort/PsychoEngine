"""Live mixed-game evidence. Never accesses a microphone or a system device."""
import time
from contextlib import contextmanager

from agent import *


def clock(take):
    d = take["diagnostics"]
    assert d["physicalOutput"] == "unmeasured" and d["deviceUnderruns"] is None
    assert d["clockBracketed"]
    late = d["lateTransportCommands"], d["lateListenerCommands"]
    assert None not in late and sum(late) == d["lateStreamCommands"], d
    assert not d["streamResets"]
    result = {k:d[k] for k in (
        "lateStreamCommands", "lateListenerCommands", "lateTransportCommands",
        "listenerCommands", "transportCommands", "listenerCuts", "listenerClockReversals",
        "streamDiscontinuities", "streamResets", "clockLagAtMessage", "clockBracketed",
        "physicalOutput", "deviceUnderruns", "processorTimingAvailable")}
    result.update(streamCatchUpSamples=d.get("streamCatchUpSamples"),
                  streamReanchors=d.get("streamReanchors"))
    return result


@contextmanager
def player(p, build):
    c = p.call

    def command(name, **params):
        return c("runtime." + name, requestKey=key(), **params)

    host = command("open", build=build, controls=True, width=800, height=500)
    instance = host["instance"]
    try:
        watch = command("attach", instance=instance)["attachment"]
        handle = command("attach", instance=instance, access="control")["attachment"]
        command("input", attachment=handle, actions=[
            dict(type="press",key="Enter"),dict(type="wait",ms=300)])
        for _ in range(90):
            info = c("runtime.audio", attachment=watch)
            stream = info.get("mixer",{}).get("graphs",{}).get("continuous",{})
            if info["available"] and stream.get("ready") and stream.get("timing"):
                break
            time.sleep(.09)
        else:
            save(p.out/"problem.json",info)
            raise AssertionError("game mixer was not ready")
        yield Tap(p, build, p.rev, info["sampleRate"], instance, watch, handle, command)
    finally:
        command("close",instance=instance)


class Tap:
    def __init__(self, p, build, rev, rate, instance, watch, handle, command):
        self.p, self.rate = p, rate
        self.watch, self.handle, self.command = watch, handle, command
        self.scene = dict(build=build, revision=rev, sampleRate=rate, instance=instance)
        self.report = dict(**self.scene, listener="camera", captures={}, interrupted=[])

    def read(self, tag, buses, frames, events):
        interrupted = self.report["interrupted"]
        for attempt in range(3):
            # Repeating an incomplete interval at the same device phase can
            # hit the same missed render quantum indefinitely. Vary only
            # pre-roll, never event offsets, sample counts or bus selection.
            lead = 8192 + 37*attempt
            take = self.command("audioCapture", attachment=self.handle, listener="camera",
                                frames=frames,leadSamples=lead,buses=buses,events=events)
            if not take.get("gap"):
                break
            assert not take["complete"] and take["droppedRanges"], take.get("gap")
            name = f"{tag}-attempt-{attempt+1}"
            save(self.p.out/(name+".json"),take)
            interrupted.append(dict(attempt=name,leadSamples=lead,dropped=take["droppedRanges"],
                                    clock=take["diagnostics"]["captureDiscontinuity"]))
            # Wait for the intact scheduled tail before repeating the entire take.
            time.sleep(take["missingFrames"]/self.rate+.12)

        save(self.p.out/(tag+".json"),take)
        assert take["complete"] and take["available"] and not take["droppedRanges"]
        assert take["requested"] == take["range"] and take["frames"] == frames
        assert all(take[k] == v for k,v in self.scene.items())
        assert take["source"] == "live game mix"
        assert take["buses"] == buses and take["listener"]["id"] == "camera"
        assert take["channels"] == 2 and take["sampleRate"] == self.rate
        assert all(s["accepted"] and abs(s["scheduledSample"]-s["sample"]) <= 1 for s in take["scheduled"])
        assert all(m["peak"] > .005 for m in take["meters"])
        stamps = take["stamps"]
        assert stamps[0]["sample"] <= take["range"][0] and stamps[-1]["sample"] >= take["range"][1]
        assert all(x.get("tick") is not None and x.get("frame") is not None for x in stamps)
        levels = take["analysis"]["levels"]
        assert not any(levels["atOrAboveFullScale"]) and levels["loudnessLkfs"] is not None

        wav = artifact(self.p.call, take["artifact"])
        raw = artifact(self.p.call, take["floatArtifact"])
        image = artifact(self.p.call, take["visual"])
        assert len(raw) == frames*8 and image[:8] == bytes.fromhex("89504e470d0a1a0a")
        with wave.open(io.BytesIO(wav)) as f:
            assert (f.getframerate(),f.getnframes(),f.getsampwidth(),f.getnchannels()) == (self.rate,frames,2,2)
        (self.p.out/(tag+".wav")).write_bytes(wav)
        (self.p.out/(tag+".png")).write_bytes(image)
        measured = dict(wav=digest(wav),fp32=digest(raw),image=digest(image),leadSamples=lead,
                        range=take["range"],ticks=[stamps[i]["tick"] for i in (0,-1)],
                        frames=[stamps[i]["frame"] for i in (0,-1)],channels=2,buses=buses,
                        levels=levels,dominantHz=take["analysis"]["spectrum"]["dominantBinHz"],
                        meters=take["meters"],quantum=take["quantum"],blocks=take["blocks"],
                        tapProcessing=take["tapProcessing"],clock=clock(take),
                        scheduled=take["scheduled"],dropped=take["droppedRanges"])
        self.report["captures"][tag] = measured
        print("tap",tag,take["range"],"dBFS",round(levels["peakDbfs"],2),flush=True)
        return take, wav, [v for v,_ in struct.iter_unpack("<ff",raw)]

