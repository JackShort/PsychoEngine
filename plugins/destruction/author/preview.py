"""Reproducible matched previews of a prepared collection.

Use an isolated blank session from tools/guestbuild.py. Prepare project-specific
surfaces first. Call preview(p, asset, folder, materials=slots). The receipt
pins the export, the frame schedule and the collection used for all six views.
Render it with node author/preview.mjs folder. Preview requires no live solver.
"""
import json
import os
from pathlib import Path
import shutil
import sys

from bind import proxy, IDENTITY
from publish import publish
from recipe import verified
from solid import check, plus, sub, scale, digest, bounds
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parents[2]/"tools"))
import assemble
from guestbuild import write

VIEWS=["intact","exploded","clusters","anchors","interiors","collision"]
TINTS=["#35cabe","#ffa651","#d987f2","#e76c5c","#79b8ff","#ecdb72","#afdb72"]


def scene_data(asset,pub,bodies,camera=None):
    verified(asset)
    check(pub["collection"]==asset["hash"],"preview.revision",asset["id"],"Stale model table")
    parts=asset["parts"]
    lo,hi=bounds(p for part in parts.values() for p in part["physics"]["bounds"])
    mid=scale(plus(lo,hi),.5)
    size=sub(hi,lo)
    span=max(size[0]*.88,size[1],size[2],.1)
    anchors={key:item["id"] for item in asset["anchors"].values() for key in item["leaves"]}
    clusters={key:part["ancestry"][-1] if part["ancestry"] else part["region"] for key,part in parts.items()}
    palette={c:TINTS[i%len(TINTS)] for i,c in enumerate(sorted(set(clusters.values())))}
    rows=[]
    for i,(name,part) in enumerate(sorted(parts.items())):
        b=bodies[name]
        centre=part["physics"]["centre"]
        slots=pub["bodies"][name]["slots"]
        raw=pub["visuals"][name]
        chunks=raw["parts"] if raw.get("kind")=="group" else [raw]
        offset=sub(centre,mid)
        impulse=sub(centre,asset["regions"][part["region"]]["original"]["centre"])
        advance=plus((.32*offset[0],.245*(centre[1]-lo[1])+.014*span,.48*offset[2]),scale(impulse,.37))
        advance=plus(advance,(0,0,((i%3)-1)*span*.041))
        rows.append(dict(id=name,actor=i,pivot=b["pivot"],rotation=b.get("rotation",IDENTITY),
             extent=b.get("half"),centre=centre,delta=advance,cluster=clusters[name],
             color=palette[clusters[name]],pin=anchors.get(name),mode=part["mode"],
             layers=[dict(visual=v,inside=s["inside"],slot=s["slot"]) for v,s in zip(chunks,slots)]))
    graph=[dict(id=e["id"],a=e["first"],b=e["second"],at=e["centre"],area=e["area"])
           for e in asset["bonds"]]
    target=plus(mid,[0,span*.032,0])
    camera=camera or dict(eye=plus(target,[span*.76,span*.48,span*2.17]),target=target,fov=42.0)
    return dict(rows=rows,graph=graph,camera=camera,lo=lo,hi=hi,mid=mid,span=span,views=VIEWS,
                palette=palette,anchors=anchors,collection=asset["hash"])


def timeline():
    source="""
function step(f){
 const s=f.state,actors={}
 if(f.pressed.next)s.mode=(s.mode+1)%views.length
 if(f.pressed.back)s.mode=(s.mode+views.length-1)%views.length
 if(f.tick===1||f.pressed.next||f.pressed.back){
    for(let i=0;i<views.length;i++)actors["plate-"+i]={visible:i===s.mode}
    s.view=views[s.mode]
 }
 return {state:s,actors,camera:{...camera,cut:!!(f.pressed.next||f.pressed.back)},
         ui:{title:views[s.mode],detail:(s.mode+1)+" / "+views.length}}
}
return {step}
"""
    return source


def preview(p,asset,folder,*,materials=None,bodies=None,camera=None,verify=None):
    """Compile all diagnostic views against one collection, camera and light."""
    folder=Path(folder)
    folder.mkdir(parents=True,exist_ok=True)
    if bodies is None:
        # Cosmetic members have no physical slots, so their size and mass
        # do not need to satisfy runtime Body bounds.
        bodies={key:dict(parts=[key],pivot=part["physics"]["pivot"]) if part["mode"]=="cosmetic"
                else proxy(asset,[key],False) for key,part in sorted(asset["parts"].items())}
    for name,part in asset["parts"].items():
        row=bodies.get(name)
        check(row and row["parts"]==[name],"preview.body",name,"Supply one local body per named fragment")
    pub=publish(p,asset,bodies,materials=materials)
    data=scene_data(asset,pub,bodies,camera)
    write(folder/"publication.json",pub)
    write(folder/"collection.json",asset)
    write(folder/"inputs.json",data)
    if verify:
        verify(p,asset,pub,bodies,materials,folder)
    code="const views="+json.dumps(VIEWS)+"\nconst camera="+json.dumps(data["camera"])+"\n"+timeline()
    revision=assemble.script(p,[],(HERE/"preview.psy").read_text(),code,data)
    exported=p.export(revision,"preview")
    checked=p.call("build.verify",build=p.build)
    dest=folder/"web"
    if dest.resolve()!=exported.resolve():
        shutil.copytree(exported,dest)
    run=p.call("run.start",build=p.build,seat=0,requestKey="preview-start")["run"]
    commands=[]
    for i in range(1,len(VIEWS)):
        for off,value in [(0,{"next":1}),(2,{})]:
            tick=12*i+off
            row=dict(action="input",id=f"mode{tick}",tick=tick,input=value)
            commands.append(row)
            p.call("run.input",run=run,expectedTick=0,command=row,requestKey=row["id"])
    samples=[]
    last=0
    for i,mode in enumerate(VIEWS):
        tick=6+12*i
        r=p.call("run.step",run=run,expectedTick=last,ticks=tick-last,requestKey="step-"+mode)
        check(r["tick"]==tick,"preview.tick",mode,"Gameplay dispatch failed",reply=str(r)[:640])
        state=p.call("play.inspect",run=run)["state"]
        check(state["view"]==mode,"preview.view",mode,"Unexpected view",state=state)
        samples.append(dict(view=mode,tick=tick,digest=r["digest"],state=state))
        last=tick
    p.call("run.stop",run=run,expectedTick=last,requestKey="stop")
    receipt=dict(sdk=os.environ.get("PIN","unavailable"),views=samples,commands=commands,revision=revision,build=p.build,export="web",
                 source=asset["hash"],inputs=digest(data),camera=data["camera"],verified=checked,
                 modelCount=len(pub["models"]),partCount=len(data["rows"]),bonds=len(data["graph"]))
    write(folder/"preview.json",receipt)
    return receipt
