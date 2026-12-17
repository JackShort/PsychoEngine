"""Trace an isolated replacement through the sealed bytes of two builds."""
from pathlib import Path
import argparse,json,sys,tempfile
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root
from models import author

def rows(c,op,**data):
    cursor=None
    out=[]
    while True:
        page=c(op,**data,limit=7,**({"cursor":cursor} if cursor else {}))
        out.extend(page["rows"])
        cursor=page.get("cursor")
        if not cursor:break
    assert len(out)==page["total"]
    return out

def test(c,dir):
    report=author(c,dir)
    def build(rev):
        j=c("build.create",revision=report[rev],requestKey="seal-"+rev)
        done=c("job.wait",job=j["id"])
        assert done["state"]=="succeeded",done
        return done["build"]
    before=build("old")
    current=build("new")
    payload=rows(c,"project.files",build=before)
    assert all(len(row["digest"])==64 and row["bytes"]>0 for row in payload)
    assert {"asset descriptor","immutable asset","scene","settings","psychoscript"}<={row["role"] for row in payload}
    src=rows(c,"dependencies.walk",id="asset:display",build=before,direction="inputs",kind="source")[0]
    forward=rows(c,"dependencies.walk",id=src["id"],build=before)
    assert all(row["via"] and row["reason"] and len(row["digest"])==64 for row in forward)
    keys={row["id"] for row in forward}
    assert {"entity:subject","build:"+before,"asset:display"}<=keys,keys
    mesh=next(row for row in forward if row.get("logical","").startswith("scenery/models-"))
    back=rows(c,"dependencies.walk",id=mesh["id"],build=before,direction="inputs")
    assert src["id"] in {row["id"] for row in back}
    direct=rows(c,"dependencies.walk",id=mesh["id"],build=before,direction="inputs",recursive=False)
    assert direct and all(v["depth"]==1 for v in direct)
    neighbors=rows(c,"dependencies.edges",id="asset:display",build=before)
    assert {"inputs","users"}=={e["direction"] for e in neighbors}
    candidates=c("dependencies.impact",build=before,id=src["id"])
    assert candidates["preview"]["independentBytes"]>0
    args=dict(before=before,after=current)
    verified=rows(c,"dependencies.compare",**args)
    changes={row["logical"]:row["status"] for row in verified}
    assert changes[mesh["logical"]]=="changed" and changes["player_bg.wasm"]==changes["orders.psbc"]=="reusable",changes
    assert all(changes[v["logical"]]=="reusable" for v in rows(c,"dependencies.compare",status="reusable",**args))
    assert c("session.attach")["revision"]==report["restored"]
    return dict(verified=True,source=src["id"],forward=len(forward),backward=len(back),fileCount=len(payload),example=mesh["id"],
                comparison=c("dependencies.compare",**args)["summary"],preview=candidates["preview"])

if __name__=="__main__":
    flag=argparse.ArgumentParser()
    flag.add_argument("--engine",type=Path,default=root/"target/release/engine")
    with tempfile.TemporaryDirectory(dir=root/"target",prefix="lineage-") as d:
        folder=Path(d)
        print(json.dumps(test(Client(flag.parse_args().engine.resolve(),folder/"state"),folder),indent=2))
