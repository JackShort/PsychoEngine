"""Private regression on a pre-existing local game plus two asset revisions.

Leave all samples and capture artifacts inside the authorized project. The
side report only retains scalar checks, hashes and build provenance.
"""
import argparse
import json
from pathlib import Path
import sys
import time
import uuid
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from author import Client


def check(path, binary):
    auth = json.loads((path/"local.json").read_text())
    proof = json.loads((path/"proof.json").read_text())
    c = Client(binary.resolve(), auth["state"])
    c.session = auth["session"]
    source, alternate, cue = proof["original"], proof["alternate"], proof["cue"]
    build = proof["build"]
    head = c("session.attach")["revision"]
    assert proof["sourceUnchanged"] and proof["matchesReplay"]
    assert proof["finalSeam"]["residual"] < proof["cutSeam"]["residual"]
    run = "listen-"+uuid.uuid4().hex
    def invoke(op, key, **args):
        return c("runtime."+op, requestKey=run+"-"+key, **args)
    host = invoke("open","open",build=build,controls=True,width=832,height=512)
    instance = host["instance"]
    try:
        assert host["revision"] == source
        link=invoke("attach","player",instance=instance,access="control")["attachment"]
        view=invoke("attach","watch",instance=instance)["attachment"]
        spec = dict(action="preview",cue=cue,asset=proof["asset"],
                    revision=alternate,sha256=proof["sha256"])
        try:
            invoke("audition","readonly",attachment=view,**spec)
        except RuntimeError as exc:
            assert "runtime_read_only" in str(exc)
        else:
            raise AssertionError("read attachment was able to preview a replacement")

        invoke("input","play",attachment=link,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=420)])
        for _ in range(30):
            state=c("runtime.audio",attachment=view)
            if state["available"] and cue in state["mixer"]["files"]:
                break
            time.sleep(.15)
        assert state["available"], state["unavailable"]
        assert cue in state["mixer"]["files"]
        rate=state["sampleRate"]
        length=round(rate*(max(proof["beforeFrames"],proof["afterFrames"])*2/48000+.25))
        assert length<=384000
        taps={}
        interruptions=[]
        def measure(label):
            args=dict(attachment=link,listener="camera",buses=["dialogue"],leadSamples=7000,
                      frames=length,events=[dict(cue=cue,bus="dialogue",repeat=2,offset=round(rate*.05))])
            for i in range(4):
                take=invoke("audioCapture",label+str(i),**args)
                if take.get("complete"):
                    break
                assert take["droppedRanges"], take.get("unavailable")
                interruptions.append(dict(label=label,dropped=take["droppedRanges"]))
                time.sleep(take["missingFrames"]/rate+.1)
            assert take["available"] and take["complete"], take.get("unavailable")
            assert take["instance"]==instance and take["build"]==build
            assert take["frames"]==length and take["sampleRate"]==rate
            assert take["analysis"]["levels"]["samplePeak"]>.0001
            assert len(take["scheduled"])==2 and all(e["accepted"] and abs(
                e["scheduledSample"]-e["sample"])<=1 for e in take["scheduled"])
            assert all(m["bus"]=="dialogue" for m in take["meters"])


            first,last=take["stamps"][0],take["stamps"][-1]
            taps[label]=dict(range=take["range"],stampTicks=[first["tick"],last["tick"]],
                stampFrames=[first["frame"],last["frame"]],audit=take.get("audit"),
                wavSha256=take["artifact"]["metadata"]["sha256"],
                floatSha256=take["floatArtifact"]["metadata"]["sha256"],
                chartSha256=take["visual"]["metadata"]["sha256"],
                levels=take["analysis"]["levels"],loopSamples=take["scheduled"][1]["offset"]-
                take["scheduled"][0]["offset"],analysisMs=take["analysis"]["analysisMs"])
            return take
        a=measure("source")
        replacement=invoke("audition","bind",attachment=link,**spec)
        info=replacement["preview"]
        assert info["sha256"]==proof["sha256"] and info["prior"]==cue
        b=measure("newLoop")
        assert b["preview"]["preview"]==info["preview"]
        reverted=invoke("audition","undo",attachment=link,action="restore",preview=info["preview"])
        assert reverted["restored"]==info and not reverted.get("preview")
        restored=measure("restored")
        assert not restored.get("preview")
        assert a["listener"]["id"]==b["listener"]["id"]==restored["listener"]["id"]
        assert a["analysis"]["axes"]==b["analysis"]["axes"]==restored["analysis"]["axes"]
        assert taps["source"]["wavSha256"]!=taps["newLoop"]["wavSha256"]
        assert taps["source"]["loopSamples"]==taps["restored"]["loopSamples"]
        for name,k in [("source","beforeFrames"),("newLoop","afterFrames")]:
            assert abs(taps[name]["loopSamples"]-round(proof[k]*rate/48000))<=2
        assert c("session.attach")["revision"]==head


        result=dict(build=build,instance=instance,revision=source,replacementRevision=alternate,
            listener=a["listener"]["id"],buses=a["buses"],rate=rate,frames=length,
            sourceSha256=proof["sourceSha256"],replacementSha256=proof["sha256"],
            cue=cue,readOnlyDenied=True,sourceUnchanged=True,headUnchanged=True,
            restoredBinding=True,restoredPcm16=taps["source"]["wavSha256"]==taps["restored"]["wavSha256"],
            residualBefore=proof["cutSeam"]["residual"],residualAfter=proof["finalSeam"]["residual"],
            interruptions=interruptions,taps=taps)
        (path/"game-audio-proof.json").write_text(json.dumps(result,indent=2))
        print(json.dumps({"taps":len(taps),"frames":length,"sampleRate":rate,
                          "restoredPcm16":result["restoredPcm16"],"droppedTakes":len(interruptions)}))
    finally:
        invoke("close","quit",instance=instance)


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("fixture",type=Path)
    parser.add_argument("--engine",required=True,type=Path)
    args=parser.parse_args()
    check(args.fixture,args.engine)

