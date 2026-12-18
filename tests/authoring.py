"""Exercise the agent workflow strictly through the CLI and MCP. Add --browser for WebGPU."""
import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--engine", type=Path, default=Path(__file__).resolve().parents[1] / "engine")
parser.add_argument("--browser", action="store_true")
parser.add_argument("--cinema", action="store_true", help="Exercise film direction using WebGPU")
flags = parser.parse_args()
engine = str(flags.engine.resolve())

def cli(op, *, error=None, **args):
    p = subprocess.run([engine, op, "--args", "-"], input=json.dumps(args), text=True,
                       capture_output=True, env=env, timeout=240)
    assert p.stdout, (op, p.stderr[:400])
    out = json.loads(p.stdout)
    if error:
        assert p.returncode and out.get("code") == error, (op, out)
    else:
        assert p.returncode == 0, (op, str(out)[:600])
    return out

def call(op, **args):
    return cli(op, session=sid, **args)

def mcp(op, args):
    msg = {"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":{"name":op,"arguments":args}}
    p = subprocess.run([engine,"mcp","--session",sid,"--tools","render,film"], env=env,
                       input=json.dumps(msg)+"\n", text=True, capture_output=True, timeout=240, check=True)
    reply = next(r["result"] for r in map(json.loads, p.stdout.splitlines()) if r.get("id") == 1)
    assert not reply["isError"], reply
    image = reply["content"][1]
    assert image["type"] == "image" and image["mimeType"] == "image/jpeg"
    assert base64.b64decode(image["data"]).startswith(b"\xff\xd8")
    return reply["structuredContent"]

with tempfile.TemporaryDirectory(prefix="pe-author-") as tmp:
    env = dict(os.environ, ENGINE_STATE=str(Path(tmp)/"state"))
    env.pop("ENGINE_SOCKET", None)
    for name in ("preview","psychoengine","outerengine","directing"):
        assert "studio()" in cli("guide",topic=name)["guide"]
    project = cli("project.create",path=str(Path(tmp)/"sea"),requestKey="new")["project"]
    sid = cli("session.open",project=project,requestKey="open")["session"]
    viewer = cli("session.open",project=project,requestKey="read",capabilities=["read"])["session"]
    cli("script.submit",session=viewer,source="return 1",requestKey="denied",error="capability_denied")
    cli("render.capture",session=viewer,requestKey="denied-image",error="capability_denied")
    cli("film.direct",session=viewer,action="still",requestKey="denied-film",error="capability_denied")
    cli("session.close",session=viewer,requestKey="close-viewer")
    loop = "let n=0;for(let i=0;i<1100000;i++) n++;return n"
    ok = call("script.run",requestKey="loop",source=loop)
    assert ok["usage"]["profile"] == "interactive" and ok["result"] == 1100000
    assert ok == call("script.run",requestKey="loop",source=loop)
    call("script.run",source=loop,requestKey="small",maxSteps=10000,error="script_error")
    save = "await checkpoint(23,{next:17});"
    failed = call("script.submit",requestKey="fail",source=save+'throw Error("stop")')
    failure = call("job.wait",job=failed["id"])["error"]
    assert failure["lastProgress"]["checkpoint"] == {"next":17}, failure
    busy = save+"let n=0;while(true) n++"
    job = call("script.submit",source=busy,maxSteps=400000000,requestKey="cancel-me")["id"]
    for _ in range(100):
        status = call("job.status",job=job)
        if status.get("progress"):
            break
        time.sleep(.025)
    assert status["progress"]["percent"] == 23, status
    stop = call("job.cancel",job=job,requestKey="stop")
    assert stop["state"] == "cancelled"
    resume = dict(source="return ctx.input.next+1",input=stop["progress"]["checkpoint"],requestKey="resume")
    queued = call("script.submit",**resume)
    assert call("script.submit",**resume)["id"] == queued["id"]
    done = call("job.wait",job=queued["id"])
    assert done["result"]["result"] == 18 and done["result"]["usage"]["profile"] == "background"
    assert call("job.status",job=job)["state"] == "cancelled"
    if flags.browser:
        source = """
        const {scene,render}=studio()
        const options={camera:"camera",tick:160,resolution:[640,360]}
        const before=await render.capture(options)
        await scene.update([{op:"game.set",field:"environment.sunStrength",value:4.7}])
        const after=await render.capture(options)
        const diff=await render.compare(before,after)
        await scene.undo()
        const final=await render.capture(options)
        const alt=await render.capture({...options,camera:{eye:[8,12,21],target:[0,0,0]}})
        return {before,after,diff,final,mismatch:await render.compare(before,alt)}
        """
        shot = mcp("script_run",dict(session=sid,source=source,requestKey="edits"))
        r = shot["result"]
        assert r["before"]["build"] == r["final"]["build"] != r["after"]["build"]
        assert r["after"]["warm"] and r["after"]["reloaded"]
        assert r["before"]["digest"] == r["final"]["digest"]
        assert r["diff"]["conditionsMatch"] and "camera" in r["mismatch"]["mismatches"]
        assert len(shot["previews"]) == 4 and all(Path(f).is_file() for f in shot["previews"])
        sheet = mcp("render_capture",dict(session=sid,views=["camera","camera"],resolution=[640,360],
                                         tick=160,requestKey="sheet"))
        assert len(sheet["lenses"]) == 2 and sheet["warm"]
        clip = call("render.capture",frames=4,tick=160,resolution=[640,360],requestKey="video")
        assert clip["encoding"]["decoded"] == 4 and Path(clip["videoPath"]).is_file()
        av = call("render.capture",duration=0.25,fps=16,tick=160,audio=True,format="webm",
                  resolution=[320,180],requestKey="video-audio")
        assert av["encoding"]["decoded"] == 4 and av["hasAudio"] and av["format"] == "webm"
        assert Path(av["videoPath"]).is_file() and Path(av["audioPath"]).is_file()
        normals = cli("render.capture",session=sid,frames=2,fps=12,tick=160,**{"pass":"normals"},
                      resolution=[320,180],requestKey="video-normals")
        assert normals["pass"] == "normals" and normals["encoding"]["decoded"] == 2 and Path(normals["videoPath"]).is_file()
        job = call("script.submit",requestKey="background-shot",source="""
            await checkpoint(50,{shot:1})
            return await studio().render.capture({tick:160,resolution:[640,360]})
        """)
        ready = mcp("call",dict(name="job.wait",session=sid,args=dict(job=job["id"],timeoutMs=120000)))
        assert ready["state"] == "succeeded" and ready["result"]["result"]["warm"]
        assert call("render.close")["closed"]
        assert not call("render.close")["closed"]
    if flags.cinema:
        source = """
        const {film}=studio()
        const cut=film.sequence([
            {camera:"camera",tick:10,duration:0.125},
            {camera:{eye:[3,7,9],target:[0,0,0]},tick:60,duration:0.125}
        ],{fps:24})
        return await cut.preview({resolution:[320,180]})
        """
        proof = mcp("script_run",dict(session=sid,source=source,requestKey="proof"))["result"]
        assert proof["frames"] == 6 and Path(proof["imagePath"]).is_file()
        same = call("script.run",source=source,requestKey="proof")
        assert same["result"]["plan"] == proof["plan"] and len(same["previews"]) == 1
        estimate = mcp("film_direct",dict(session=sid,action="estimate",fromPreview=proof["plan"],
                       quality="preview",resolution=[320,180],benchmark=True,requestKey="time"))
        assert estimate["estimate"]["timing"]["projectedRenderSeconds"] > 0
        assert estimate["estimate"]["frames"] == 6
        still = mcp("film_direct",dict(session=sid,action="still",camera="camera",tick=160,
                    quality="preview",resolution=[320,180],requestKey="hold"))
        assert still["state"] == "succeeded" and still["frames"] == 1, still.get("error")
        assert Path(still["imagePath"]).name == "000000.png"
        edit = call("script.run",source="""return await studio().scene.update([
            {op:"game.set",field:"environment.sunStrength",value:3.7}
        ])""",requestKey="change")
        assert edit["result"]["revision"] != proof["revision"]
        queued = call("script.run",source="""return await studio().film.promote(ctx.input.plan,
            {quality:"preview",resolution:[640,360],format:"webm",audio:false,waitMs:0})""",
            input={"plan":proof["plan"]},requestKey="promote")["result"]
        assert queued["state"] == "queued" and queued["revision"] == proof["revision"]
        assert queued["take"] == proof["take"]
        completed = mcp("script_run",dict(session=sid,source="return await studio().film.wait(ctx.input.job,120000)",
                        input={"job":queued["job"]},requestKey="film-wait"))["result"]
        assert completed["encoding"]["verified"] and completed["encoding"]["decoded"] == 6
        assert Path(completed["videoPath"]).is_file()
        compare = call("film.compare",left=proof["plan"],right=completed["plan"],mode="pose")
        assert compare["match"] and len(compare["rows"]) == 6, compare
        print("Cinematic direction, timing, promotion, encoding and camera checks passed")
    call("session.close",requestKey="close")
print("Authoring workflow passed", "including WebGPU" if flags.browser else "")
