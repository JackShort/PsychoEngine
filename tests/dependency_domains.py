"""Exercise dependency paths on clean projects through public operations."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client, root
from engine_fixture import sample
from dependencies import rows


def exercise(binary, folder):
    checked=[]
    def check(c,bid,user,target,*,direct=False):
        inputs=rows(c,"dependencies.walk",build=bid,id=user,direction="inputs",recursive=not direct)
        path={r["id"]:r for r in inputs}
        assert target in path,(user,target,sorted(path)[:18])
        back=rows(c,"dependencies.walk",build=bid,id=target,recursive=not direct)
        assert user in {r["id"] for r in back}
        chain=[]
        cursor=target
        while cursor!=user:
            row=path[cursor]
            assert row["reason"] and len(row["digest"])==64
            chain.append([row["via"],row["reason"],cursor])
            cursor=row["via"]
        checked.append(dict(build=bid,chain=chain[::-1]))

    for name in ["plane","graphics","echo"]:
        d=folder/name
        subprocess.run([sys.executable,root/"scripts/author.py",root/f"tests/fixtures/{name}.psy",
            "--engine",binary,"--out",d,"--skip-routes","--preview"],check=True,cwd=root)
        receipt=json.loads((d/"author.json").read_text())
        c=Client(binary,d/"state")
        c.session=receipt["session"]
        bid=receipt["build"]
        chunk="chunk:"+bid+"/"
        if name=="plane":
            check(c,bid,"sprite:marker","ui:image:sheet",direct=True)
            check(c,bid,"sprite:marker","asset:atlas")
            check(c,bid,"tiles:0","asset:atlas")
            check(c,bid,chunk+"interface.pui","entity:marker")
        elif name=="graphics":
            check(c,bid,"pass:composite","pass:edges",direct=True)
            check(c,bid,"pass:edges","material:bands")
            check(c,bid,"entity:sample","material:bands",direct=True)
            shader=rows(c,"dependencies.walk",build=bid,id="material:bands",direction="inputs",kind="wgsl")[0]
            check(c,bid,chunk+"world.json",shader["id"])
        else:
            check(c,bid,"behavior:rewind","event:retrace",direct=True)
            check(c,bid,"behavior:pads","component:Plate",direct=True)
            check(c,bid,"behavior:rewind","file:scripts/rewind.psy")
            check(c,bid,"pool:afterimage","prefab:afterimage")
            check(c,bid,"prefab:afterimage","behavior:rewind")
            check(c,bid,"audio","audio:cues.gate")
    d=folder/"scenes"
    d.mkdir()
    c=Client(binary,d/"state")
    c("project.create",path=str(d/"game"),template="blank",requestKey="new")
    c.session=c("session.open",project=str(d/"game"),requestKey="open")["session"]
    ops=json.loads(sample("levels","json"))
    ops.extend([json.loads(sample("plugins","json")),
                {"op":"script.set","id":"game","source":sample("levels","js")}])
    rev=c("scene.patch",base=c("session.attach")["revision"],ops=ops,requestKey="make")["revision"]
    job=c("build.create",revision=rev,requestKey="seal")
    sealed=c("job.wait",job=job["id"])
    assert sealed["state"]=="succeeded",sealed
    bid=sealed["build"]
    # Match the directory published by the level catalog, never a guessed name.
    levels={r["id"]:r["folder"] for r in c("level.inspect")["scenes"]}
    remote=f"chunk:{bid}/"+levels["vault"]+"scenery.json"
    opening=f"chunk:{bid}/scenery.json"
    check(c,bid,remote,"level:vault",direct=True)
    check(c,bid,remote,"entity:gate")
    check(c,bid,opening,"level:shore",direct=True)
    incoming=rows(c,"dependencies.walk",build=bid,id=opening,direction="inputs",kind="entity")
    assert "entity:gate" not in {r["id"] for r in incoming},incoming
    wasm=rows(c,"dependencies.list",build=bid,kind="wasm")[0]["id"]
    check(c,bid,"plugin:score",wasm,direct=True)
    check(c,bid,"chunk:"+bid+"/world.json",wasm)
    return dict(verified=True,projects=4,bidirectional=len(checked),paths=checked)

if __name__=="__main__":
    opt=argparse.ArgumentParser(description=__doc__)
    opt.add_argument("--engine",type=Path,default=root/"target/release/engine")
    opt.add_argument("--out",type=Path)
    args=opt.parse_args()
    with tempfile.TemporaryDirectory(dir=root/"target",prefix="domains-") as tmp:
        receipt=exercise(args.engine.resolve(),Path(tmp))
        if args.out:args.out.write_text(json.dumps(receipt,indent=2)+"\n")
        print(receipt["bidirectional"],"paths walked both ways")
