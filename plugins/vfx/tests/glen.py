"""Scene-lit variant in an isolated copy of Witchlight's licensed asset set."""
from project import *
import shutil
from author import await_build

def assets(p):
    root=ROOT/"examples/witchlight"
    c=p.client
    if c("asset.list",limit=1)["total"]:
        return
    c("workspace.sync",base=p.rev,requestKey=key())
    origins={}
    for name in ["arch","grove","cliff","stone","grass","path","cover","fringe","skyline","tower"]:
        path=Path("assets")/(name+".asset.json")
        m=json.loads((root/path).read_bytes())
        rel=Path(m["source"])
        assert m["license"]=="Fab Standard" and m["distribute"]
        assert rel.parts[:2]==("assets","data") and not ".." in rel.parts
        origin=m["settings"]["provenance"]
        assert origin["provider"]=="Fab"
        origins[name]=dict(uid=origin["uid"],title=origin.get("title"),digest=m["digest"],license=m["license"])
        for item in [path,rel]:
            (p.path/item).parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(root/item,p.path/item)
    write(p.out/"fab.json",origins)
    status=c("workspace.status")
    assert status["dirty"] and all(k.startswith("assets/") for k in status["dirty"])
    change=dict(base=p.rev,disk=status["disk"])
    c("workspace.import",dryRun=True,**change)
    p.rev=c("workspace.import",requestKey=key(),**change)["revision"]
    print("Imported",len(origins),"Fab records",flush=True)
def recook(p):
    # Optional close-up fixture in the local Witchlight test copy. Keep
    # purchased/unknown data, sign-in state and network out of the test.
    ledger=json.loads((p.out/"fab.json").read_bytes())
    for name in ["cliff","stone","arch"]:
        receipt=ledger[name]
        record=json.loads((ROOT/f"examples/witchlight/assets/{name}.asset.json").read_bytes())
        source=record["settings"]["provenance"]
        assert source["provider"]=="Fab" and source["free"] is True
        assert source["uid"]==receipt["uid"] and receipt["license"]=="Fab Standard"
        pin=source["digest"]
        assert len(pin)==64 and all(c in "0123456789abcdef" for c in pin)
        original=ROOT/"examples/witchlight/.engine/fab"/pin
        assert json.loads((original/"source.json").read_bytes())==source
        assert digest(original/"source")==source["sha256"]
        # Restore exactly two offline inputs from this game's own cache.
        local=p.path/".engine/fab"/pin
        local.mkdir(mode=0o700,parents=True,exist_ok=True)
        for file in ["source","source.json"]:
            if not (local/file).exists():
                shutil.copyfile(original/file,local/file)
            assert digest(original/file)==digest(local/file)
        old=record["settings"]
        settings={k:old[k] for k in ["fitWidth","pivot","triangles","coarseTriangles","mergeStatic"] if k in old}
        settings.update(textureEdge=1024,file=old["report"]["file"])
        if name!="arch": settings.update(gain=.72,roughness=.51)
        new=p.client("fab.import",base=p.rev,kind="model",id=name,digest=pin,
                     settings=settings,requestKey=key())
        p.rev=new["revision"]
        checked=p.client("asset.inspect",revision=p.rev,id=name,verify=True)["asset"]
        assert checked["settings"]["provenance"]==source
        receipt.update(detail=checked["digest"],source=pin,textureEdge=1024)
    write(p.out/"detail.json",ledger)
    print("Restored and verified three Witchlight detail maps",flush=True)


def glen(p,tag):
    c=p.client
    assets(p)
    if "--detail" in sys.argv and not (p.out/"detail.json").exists():recook(p)
    path=p.out/tag
    docs=c("plugin.documents")["rows"]
    prev=next((d["digest"] for d in docs if d["document"]=="glen"),None)
    params=dict(gameplay=(PLUGIN/"examples/falls.game.psy").read_text(),expected=prev)
    program=with_libraries(PLUGIN/"examples/glen.psy")
    result=c("script.run",source=program,input=params,requestKey=key())["result"]
    p.rev=result["revision"]
    write(path/"source.json",dict(program=program,params=params,authored=result))
    print("Glen ready",p.rev,flush=True)
    verified=c("project.validate",revision=p.rev)
    write(path/"validation.json",verified)
    c("workspace.sync",base=p.rev,requestKey=key())
    item=await_build(c,c("build.create",revision=p.rev,requestKey=key()))
    assert item["state"]=="succeeded",str(item)[:600]
    write(path/"build.json",item)
    print("Sealed",item["build"],flush=True)
    return item["build"]
if __name__=="__main__":
    p=Project(sys.argv[1],sys.argv[2])
    glen(p,sys.argv[3])
