"""Compare actor caches across interactive and background Psychoscript.

The package is a locally reviewed VFX build. The two projects share
ENGINE_STATE but use distinct service roots. Neither job can read its
sibling package through a path, even while using the installed tool.
"""
from argparse import ArgumentParser
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
SOURCE = """
const id="vfx"
const {sha256}= (await call("plugin.package.list",{})).lock[id]
const methods=(await call("plugin.tools",{id})).rows.map(r=>r.method).sort()
const cooked=await call("plugin.cook",{id,sha256,method:"describe",
    requestKey:ctx.task+"/describe",args:{}})
const assets=(await call("library.search",{query:ctx.input.tag})).rows.map(v=>v.item)
return {revision:ctx.revision, sha256, methods, method:cooked.method, assets}
"""
PATH_CHECK = """
try {
    await call("plugin.package.inspect",{path:ctx.input.path})
    return "visible"
} catch(e) { return String(e) }
"""


def check(engine, folder, scope, pkg, permissions):
    env = {**os.environ, "ENGINE_STATE":str(folder/"state")}
    env.pop("ENGINE_SOCKET",None)
    command = [engine] + (["--root",str(folder)] if scope else [])
    name = "bounded" if scope else "local"
    project, tag, session = folder/name, "fixture-"+name, None
    def call(op, **data):
        if session is not None:
            data["session"]=session
        result=subprocess.run([*command,op,"--args","-"],text=True,capture_output=True,
                              input=json.dumps(data),env=env,cwd=ROOT,timeout=180)
        assert not result.returncode, (op,result.stdout[:680],result.stderr[:150])
        return json.loads(result.stdout)
    def submit(source, token, **data):
        request=dict(source=source,requestKey=name+"-"+token,input=data)
        task=call("script.submit",**request)
        done=call("job.wait",job=task["id"],timeoutMs=120000)
        assert done["state"]=="succeeded",str(done)[:700]
        assert call("script.submit",**request)["id"]==task["id"]
        return done["result"]["result"]

    call("project.create",path=str(project),template="blank",requestKey="create-"+name)
    opened=call("session.open",project=str(project),requestKey="open-"+name,
                capabilities=["read","stage","commit","execute","acquire"])
    session=opened["session"]
    # An actor-wide library is still scoped to the operator's configured root.
    assert call("library.search",query="fixture-local")["total"]==0
    made=call("models.prepare",base=opened["revision"],requestKey="mesh-"+name,id="token",
              author="Test",license="Fixture",geometry={"kind":"box"},distribute=False)
    ref=call("library.add",id="token",scope="actor",tags=[tag],requestKey="cache-"+name)
    m=call("plugin.package.inspect",path=str(pkg))["release"]
    approved={"vfx":json.loads(permissions.read_bytes())}
    assert sorted(m["permissions"])==sorted(approved["vfx"])
    lock=call("plugin.package.install",path=str(pkg),base=made["revision"],id="vfx",
              version=m["version"],sha256=m["sha256"],allow=approved,requestKey="add-"+name)
    live=call("script.run",source=SOURCE,input={"tag":tag},requestKey="live-"+name)["result"]
    assert "describe" in live["methods"] and live["method"]=="describe"
    assert live["assets"]==[ref["item"]] and live["revision"]==lock["revision"]
    assert live==submit(SOURCE,"worker",tag=tag)
    restricted=submit(PATH_CHECK,"path",path=str(pkg))
    assert "outside" in restricted,restricted
    assert call("session.attach")["revision"]==lock["revision"]
    return dict(root=name,revision=live["revision"],methods=len(live["methods"]),
                release=live["sha256"],asset=len(live["assets"]),jobFileAccess="project only")


if __name__=="__main__":
    parser=ArgumentParser()
    parser.add_argument("--engine",type=Path,default=ROOT/"target/debug/engine")
    parser.add_argument("package",type=Path)
    parser.add_argument("--permissions",type=Path,default=ROOT/"plugins/vfx/tests/permissions.json")
    args=parser.parse_args()
    with TemporaryDirectory(prefix="worker-vault-") as tmp:
        base=Path(tmp).resolve()
        pkg=base/"package"
        shutil.copytree(args.package,pkg)
        print(json.dumps([check(args.engine.resolve(),base,s,pkg,args.permissions) for s in [False,True]],indent=2))
