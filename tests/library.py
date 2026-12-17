"""Two blank projects, three contexts and no network traffic."""
import argparse, json, sys, tempfile, wave
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root

def test(binary,tmp):
    def open_project(tag,grants=["read","stage","commit","execute","acquire"]):
        folder=tmp/tag
        c=Client(binary,tmp/"state")
        if not folder.exists():
            c("project.create",path=str(folder),id=tag,template="blank",requestKey="create")
        opened=c("session.open",project=str(folder),capabilities=grants,requestKey="open-"+str(len(grants)))
        c.session=opened["session"]
        return c,opened["revision"]
    def fails(msg,call,op,**a):
        try: call(op,**a)
        except RuntimeError as e:
            assert msg in str(e),e
        else: raise AssertionError("accepted "+msg)
    first,base=open_project("alpha")
    second,nextbase=open_project("beta")
    fixture=(root/"crates/engine/src/recipes/door.psy").read_text()
    nextbase=second("script.run",source=fixture,requestKey="playable")["result"]["revision"]
    media=tmp/"alpha"/"assets"/"note.wav"
    media.parent.mkdir(exist_ok=True)
    with wave.open(str(media),"wb") as wav:
        wav.setparams((1,2,24000,1600,"NONE","none"))
        wav.writeframes(b"\0\0"*1600)
    edit=first("asset.import",base=base,path="assets/note.wav",id="note",license="Local development only",
               author="Engine fixture",distribute=False,settings={"cue":"tone"},requestKey="import")
    original=edit["details"]["asset"]
    restricted=first("library.add",id="note",requestKey="private")
    shared=first("library.add",id="note",scope="actor",tags=["quiet","lab"],requestKey="shared")
    item=shared["item"]
    assert original["digest"]==shared["digest"]==restricted["digest"]
    assert item!=restricted["item"] and not shared["permittedUse"]["gameDistribution"]
    assert not second("library.inspect",item=restricted["item"])["eligible"]
    fails("library_scope",second,"library.use",item=restricted["item"],base=nextbase,id="test",requestKey="denied")
    assert second("library.search",digest=original["digest"],eligible=True)["total"]==1
    assert second("library.search",query="quiet lab")["rows"][0]["item"]==item
    read,_=open_project("beta",["read"])
    fails("capability_denied",read,"library.use",item=item,base=nextbase,id="test",requestKey="readonly")
    probe=second("library.use",base=nextbase,item=item,id="sound",dryRun=True)
    assert second("session.attach")["revision"]==nextbase
    request=dict(base=nextbase,item=item,id="sound",requestKey="use")
    actual=second("library.use",**request)
    assert actual==second("library.use",**request)
    data=second("asset.inspect",id="sound")["asset"]
    assert data==original and actual["details"]["networkBytes"]==0
    assert not second("build.plan")["deliverable"]
    # Tamper only with this temporary fixture's private cache, never project files.
    content=next((tmp/"state"/"library").glob("*/content/"+shared["digest"]))
    content.write_bytes(b"bad data")
    fails("digest mismatch",second,"library.use",base=actual["revision"],item=item,id="bad",requestKey="tampered")
    assert second("session.attach")["revision"]==actual["revision"]
    return dict(acrossProcesses=True,hash=data["digest"],scopeEnforced=True,licensePreserved=True,
                exportDenied=True,invalidCacheRejected=True,networkBytes=0)

if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    with tempfile.TemporaryDirectory(dir=root/"target",prefix="library-") as d:
        print(json.dumps(test(p.parse_args().engine.resolve(),Path(d)),indent=2))
