"""Proof of library transfer, declared contracts, unload and base recovery."""
from authoring import refusal,mcp
from project import *
import subprocess

def transfer(pkg,out):
    origin=Project(pkg,out/"studio")
    result=origin.client("script.run",source=(PLUGIN/"examples/library.psy").read_text(),requestKey=key())["result"]
    raw=artifact_bytes(origin.client,result["file"],"application/json")
    assert hashlib.sha256(raw).hexdigest()==result["sha256"]
    doc=json.loads(raw)
    assert doc["digest"]==result["source"]
    assert doc["effect"]["parent"]["digest"]==result["parent"]
    assert doc["effect"]["modules"][0]["id"]=="cool"
    assert "file://" not in str(doc) and "/Users/" not in str(doc)
    (out/"kiln.vfx").write_bytes(raw)
    write(out/"library.json",result)
    print("Local file",result["sha256"],len(raw),"bytes",flush=True)

def load(p):
    doc=json.loads((p.out.parent/"kiln.vfx").read_bytes())
    c=p.client
    assert c("plugin.documents")["total"]==0
    wrong=dict(doc,compatibility="300.0")
    refusal(lambda:p.cook("validate",{"effect":wrong}),"unsupported library")
    broken=json.loads(json.dumps(doc))
    broken["effect"]["seed"]=0
    refusal(lambda:p.cook("validate",{"effect":broken}),"dependency digest")
    assert c("session.attach")["revision"]==p.rev
    answer=c("script.run",source=with_libraries(PLUGIN/"examples/import.psy"),input=dict(
        gameplay=(PLUGIN/"examples/kiln.game.psy").read_text(),effect=doc,digest=doc["digest"]),
        requestKey=key())["result"]
    p.rev=answer["revision"]
    write(p.out/"import.json",answer)
    assert c("plugin.documents",document="kiln")["rows"][0]["digest"]==doc["digest"]
    return answer
def export(p,tag):
    c=p.client
    meta=build(c,p.path,p.rev,c("plugin.inspect"))
    identifier=meta["build"]
    directory="dist/"+identifier
    c("export.web",build=identifier,path=directory,requestKey=key())
    target=p.path/directory
    scene=json.loads(next(target.rglob("world.json")).read_bytes())
    play=scene["game"]["play"]
    assert "documents" not in scene
    assert ("vfx" in play.get("plugins",{}))==(tag=="effect")
    assert ("vfx" in play.get("pluginInputs",{}))==(tag=="effect")
    assert not any(x.name=="cook.wasm" for x in target.rglob("*"))
    assert b'function cool(' not in json.dumps(scene).encode()
    meta.update(export=str(target),controller=digest(c.binary))
    print("Exported",tag,identifier,flush=True)
    return write(p.out/tag/"author.json",meta)
def absent(c):
    pair=dict(name="pkg_vfx__describe",arguments=dict(session=c.session,requestKey=key()))
    requests=[dict(id=1,method="tools/list",params={}),dict(id=2,method="tools/call",params=pair)]
    text="".join(json.dumps(dict(row,jsonrpc="2.0"))+"\n" for row in requests)
    data=subprocess.run([c.binary,"mcp","--session",c.session,"--tools","plugin"],input=text,
        capture_output=True,text=True,check=True,env=c.env)
    listing,rejected=[json.loads(x) for x in data.stdout.splitlines() if "id" in json.loads(x)]
    assert not any(x["name"].startswith("pkg_vfx__") for x in listing["result"]["tools"])
    assert "error" in rejected or rejected["result"]["isError"]
    return dict(registered=False,staleInvocationRejected=True)
def removal(p,old):
    c=p.client
    registered=mcp(p)["available"]
    reject=[]
    reject.append(refusal(lambda:c("plugin.package.remove",base=p.rev,id="vfx",requestKey=key()),
                          "required extension is missing"))
    reject.append(refusal(lambda:c("plugin.apply",base=p.rev,id="vfx",clear=True,requestKey=key()),
                          "missing required compiled input"))
    assert c("session.attach")["revision"]==old["revision"]
    assert c("build.verify",build=old["build"])["verified"]==old["verified"]
    # The game chooses to retire this integration. Neither change is inferred.
    relaxed=c("scene.patch",base=p.rev,ops=[
        dict(op="game.set",field="play.extensionRequirements",value={}),
        dict(op="script.set",id="game",source=(ROOT/"tests/fixtures/particles.game.psy").read_text())],
        requestKey=key())
    dropped=c("plugin.package.remove",id="vfx",base=relaxed["revision"],requestKey=key())
    p.rev=dropped["revision"]
    assert dropped["details"]["removed"]==["vfx"]
    assert not c("plugin.tools")["rows"]
    assert not c("plugin.inspect")["plugins"]
    doc=c("plugin.documents",document="kiln")["rows"][0]
    assert not doc["active"] and not doc["installed"]
    check=absent(c)
    source=with_libraries(ROOT/"tests/fixtures/particles.psy")
    fixture=c("script.run",source=source,requestKey=key(),input=dict(
        gameplay=(ROOT/"tests/fixtures/particles.game.psy").read_text()))["result"]
    p.rev=fixture["revision"]
    proof=c("particles.inspect",revision=p.rev,seconds=4)
    assert proof["active"]==256 and proof["drops"]==272
    base=export(p,"restored")
    assert c("build.verify",build=old["build"])["verified"]==old["verified"]
    write(p.out/"removal.json",dict(registered=registered,errors=reject,mcp=check,
        restored=base["build"],old=old["build"],actual=proof))
    print("Unregistered VFX and retained playable build",old["build"],flush=True)
if __name__=="__main__":
    pkg,out=sys.argv[1],Path(sys.argv[2])
    if not (out/"kiln.vfx").exists():transfer(pkg,out)
    p=Project(pkg,out/"recipient")
    if not (p.out/"import.json").exists(): load(p)
    path=p.out/"effect/author.json"
    old=export(p,"effect") if not path.exists() else json.loads(path.read_bytes())
    if not (p.out/"removal.json").exists():removal(p,old)
