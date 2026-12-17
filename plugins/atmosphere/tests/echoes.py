"""Verify thunder on two film clocks against one recorded input take."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
from observe import Inspection


def finish(study, job):
    # A complete native take may need several host wait windows. Keep
    # the worker alive with the same public MCP session for each wait.
    session = study.receipt["session"]
    cmd = [study.settings["ENGINE"], "mcp", "--session", session, "--tools", "job"]
    with subprocess.Popen(cmd, env=study.settings, cwd=study.folder, text=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=1) as process:
        def request(i, method, **opts):
            payload = dict(jsonrpc="2.0", method=method, params=opts)
            if i:
                payload["id"] = i
            process.stdin.write(json.dumps(payload)+"\n")
            process.stdin.flush()
            if i:
                for line in process.stdout:
                    reply = json.loads(line)
                    if reply.get("id") == i:
                        if "result" not in reply or reply["result"].get("isError"):
                            raise RuntimeError(str(reply)[:800])
                        return reply["result"]
                raise RuntimeError("Film worker closed before "+job)
        request(1, "initialize", protocolVersion="2025-11-25", capabilities={},
                clientInfo=dict(name="weather-audio", version="1"))
        request(None, "notifications/initialized")
        page = 2
        while True:
            info = request(page, "tools/call", name="job_wait",
                           arguments=dict(job=job, session=session, timeoutMs=60000))["structuredContent"]
            if info["state"] == "succeeded":
                return
            if info["state"] not in ("queued", "running", "interrupted"):
                raise RuntimeError(str(info)[:800])
            page += 1


def render(study, fps):
    # Five game ticks. The cue falls two ticks from the left edge.
    receipt = study.receipt
    stamp = receipt["observations"][-1]["state"]["storm"]["thunder"]
    assert stamp["issued"] == stamp["played"] == len(stamp["seen"]) == 1
    start, frames = stamp["lastTick"]-2, fps//12
    sequence = dict(version=1, title="Thunder", sensorMm=36, aspect=[16,9],
                    fps=[fps,1], shutter=180, shots=[
        dict(id="bolt", camera="game", range=[0,frames], startTick=start)])
    params = dict(build=receipt["build"], recording=receipt["recording"],
                  sequence=sequence, preset="preview", width=480, height=270,
                  outputs=["png","wav"], temporal=3 if fps==24 else 2,
                  spatial=1, warmup=1)
    name = "thunder-"+str(fps)
    plan = study.call("film.plan",name+"/plan",**params)
    pid = plan["id"]
    print(study.folder.name,pid,start,frames,flush=True)
    job = study.call("film.render",name+"/render",plan=pid)["id"]
    finish(study,job)
    check = study.call("film.verify",plan=pid)
    assert check["valid"]
    audit = study.call("film.replay",plan=pid,limit=0)
    origin = json.loads((study.dest/"weather-replay.json").read_text())["audit"]
    for key in ("stateHash","events","eventCount","finalState"):
        assert audit[key] == origin[key]
    cues = study.call("film.audio",plan=pid,view="cues",limit=64)
    repeated = study.call("film.audio",plan=pid,view="cues",limit=64,frames=[frames-1,*range(frames),0,*range(frames)])
    path = study.folder/"blank"/plan["root"]/"mix.wav"
    output = dict(id=pid,root=plan["root"],source=stamp,startTick=start,
                  ledger=cues,repeated=repeated,audit=audit,
                  sha256=hashlib.sha256(path.read_bytes()).hexdigest())
    assert cues["rate"]==48000 and cues["samples"]==4000
    assert cues["maxDriftSamples"]==cues["clipped"]==0
    assert cues["total"]==repeated["total"]==1
    assert cues["rows"]==repeated["rows"]
    cue=cues["rows"][0]
    assert cue["sample"]==cue["fileSample"]==1600
    assert cue["cue"]=="thunder" and cue["sourceTick"]==stamp["lastTick"]
    assert output["sha256"]==cues["sha256"]
    study.write(name,output)
    print(name,cues["samples"],cues["total"],[(r["sample"],r["cue"]) for r in cues["rows"]])
    return output


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("folders",nargs="+",type=Path)
    parser.add_argument("--rates",nargs="+",type=int,choices=(24,60),default=[24,60])
    args=parser.parse_args()
    for folder in args.folders:
        session=Inspection(folder,"active")
        for rate in args.rates:
            render(session,rate)
