"""G17. Start an isolated copy of a game using only licensed asset records.

Never reuse an existing project database, scripts, UI, cached game, global
install or registry. A successful trial ends in a standalone playthrough.
"""
from pathlib import Path
import argparse, hashlib, json, os, shutil, subprocess, sys, uuid
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root

p=argparse.ArgumentParser()
p.add_argument("out",type=Path)
p.add_argument("--game",default="witchlight")
p.add_argument("--engine",type=Path,default=root/"target/release/engine")
p.add_argument("--resume",action="store_true")
p.add_argument("--setup",action="store_true")
a=p.parse_args()
out=a.out.resolve()
exe=a.engine.resolve()
name=a.game
if not name.replace("-","").isalnum():raise ValueError("expected the project name")
project=out/name
assets=root/"examples"/name/"assets"
program=root/"examples"/"programs"/(name+".psy")
trial=root/"tests"/(name+".mjs")
def read(p):return json.loads(p.read_text())
def save(name,value):(out/(name+".json")).write_text(json.dumps(value,indent=2))
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def binaries():
    return {p.name:sha(p) for p in [exe,root/"target/client/player.js",root/"target/client/player_bg.wasm"]}
assert program.is_file() and trial.is_file() and assets.is_dir()
key=str(uuid.uuid4())
client=Client(exe,out/"state")
def empty_inventory():
    i=dict(project=client("plugin.package.list"),shared=client("plugin.package.list",**{"global":True}),
           guest=client("plugin.inspect")["plugins"],sources=client("registry.list"))
    assert not i["guest"] and all(i[k]["count"]==0 for k in ["project","shared","sources"]),i
    return i
if not a.resume:
    out.mkdir(parents=True,exist_ok=False)
    blank=client("project.create",id=name,path=str(project),template="blank",requestKey=key+"/game")
    records={}
    for record in sorted(assets.glob("*.asset.json")):
        meta=read(record)
        rel=Path(meta["source"])
        assert not rel.is_absolute() and ".." not in rel.parts and rel.parts[:2]==("assets","data")
        assert meta["license"]=="Fab Standard" and meta["distribute"] is True,record.name
        (project/rel).parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(record,project/"assets"/record.name)
        shutil.copyfile(assets.parent/rel,project/rel)
        records[record.name]=meta["digest"]
    assert records
    start=client("session.open",project=str(project),branch="main",requestKey=key+"/session")
    client.session=start["session"]
    result=dict(blank=blank,assets=records,session=client.session,binaries=binaries(),initial=empty_inventory())
    save("setup",result)
else:
    result=read(out/"setup.json")
    client.session=result["session"]
    assert binaries()==result["binaries"]
if not client("asset.list",limit=1)["total"]:
    status=client("workspace.status")
    assert all(f.startswith("assets/") for f in status["dirty"])
    args=dict(base=status["revision"],disk=status["disk"])
    preview=client("workspace.import",dryRun=True,**args)
    imported=client("workspace.import",requestKey=key+"/assets",**args)
    save("import",dict(preview=preview,applied=imported))
assert client("asset.list",limit=1)["total"]==len(result["assets"])
if a.setup:
    print("Setup",result["session"],len(result["assets"]),"asset records")
    sys.exit()
if not (out/"author.json").exists():
    subprocess.run([sys.executable,"scripts/author.py",program,"--browser","--session",client.session,
                    "--out",out,"--engine",exe],cwd=root,env=client.env,check=True)
r=read(out/"author.json")
assert r["complete"] and not r["preview"]
folder=Path(r["export"])
build=r["build"]
assert folder.parent.name=="dist" and (folder/"index.html").is_file()
result.update(final=empty_inventory(),build=build,revision=r["revision"],routes=r["routes"])
assert {x["runner"] for x in r["routes"]}=={"native","browser"}
assert all(x["verdict"]=="pass" for x in r["routes"])
assert r["runtime"]["moduleSha256"]==result["binaries"]["player_bg.wasm"]
assert r["runtime"]["cliSha256"]==result["binaries"]["engine"]
manifest=read(folder/"manifest.json")
world=read(folder/manifest["files"]["world.json"]["path"])
assert not world["game"]["play"].get("plugins")
assert not world["game"].get("nativeExtensions")
assert not world["game"].get("packageLock") and not world.get("kits")
assert not [k for k in manifest["files"] if k.endswith(".wasm") and k!="player_bg.wasm"]
result.update(engine=r["runtime"],files=len(manifest["files"]))
if not (out/"device/proof.json").exists():
    subprocess.run(["node",trial],cwd=root,env=dict(client.env,REPORT=str(out),FRAMES=str(out/"device")),check=True)
proof=read(out/"device/proof.json")
assert proof["build"]==build and not proof["errors"]
result.update(player=proof["proof"],actions=proof["actions"],captures=proof["captures"])
subprocess.run(["node","tests/standalone.mjs",folder],cwd=root,check=True,timeout=65)
def action(op,tag,**args):return client("runtime."+op,requestKey=key+tag,**args)
inst=action("open","host",build=build,controls=True,width=900,height=540)["instance"]
try:
    control=action("attach","control",instance=inst,access="control")["attachment"]
    action("input","start",attachment=control,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=750)])
    q=client("runtime.query",attachment=control,parts=["renderer","gameplay","passes","memory"])
    assert q["stamp"]["tick"]>0 and q["renderer"]["frame"]==q["stamp"]["gpuFrame"]
    assert q["renderer"]["extensions"] is None
    assert not [x for x in q["memory"]["allocations"] if x["id"].startswith("plugin.")]
    nodes=[x["name"] for x in q["passes"]["graph"]["stages"]]
    assert not [n for n in nodes if n.startswith("plugin.")]
    result.update(live=dict(instance=inst,tick=q["stamp"]["tick"],frame=q["stamp"]["gpuFrame"],
                            passes=nodes,extensions=q["renderer"]["extensions"],memory=q["memory"]["gpuEstimate"]))
    save("frame",q)
finally:
    action("close","close",instance=inst)
assert binaries()==result["binaries"]
assert empty_inventory()==result["final"]
save("proof",result)
print("Base game verified",build,result["live"],flush=True)
