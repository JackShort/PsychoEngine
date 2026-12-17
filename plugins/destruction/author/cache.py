"""Public Destruction cache authoring helpers. See cache.md for the contracts."""
from pathlib import Path
import json
import math
import subprocess
import sys

from recipe import verified
from solid import check, digest
from publish import publish
from observe import SHARED
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[2]/"tools"))
import guestbuild as gb
import assemble

FORMAT = "destruction-poses-1"
HZ = 60
AUDIO_HZ = 48000

# Four reads/steps per tick, one request per block. Record committed events
# directly, including those produced by the final step, independent of f.state.
_COLLECT = SHARED + """
const {run,first,last,ids,solids,events,target}=ctx.input
const out=[],seen={}
let through=ctx.input.through
for(let t=first;t<=last;t++){
 if(t){
   const z=await call("run.step",{run,expectedTick:t-1,ticks:1,requestKey:ctx.task+"/"+t})
   if(z.tick!==t)throw Error("Stopped before cached tick "+t)
 }
 const v=await call("play.inspect",{run})
 const a=await call("play.actors",{run,limit:256,fields:["translation","rotation","visible","enabled"]})
 if(v.tick!==t||a.tick!==t||a.truncated)throw Error("Incomplete tick "+t)
 const poses={},newEvents=[]
 for(const id of ids){
   const actor=a.rows.find(x=>x.id===id)
   if(!actor)throw Error("Missing actor "+id+" at "+t)
   if(solids.includes(id)&&actor.visible!==actor.enabled)
     throw Error("Collision and visibility disagree for "+id+" at "+t)
   if(actor.visible)poses[id]=actor.translation.concat(actor.rotation)
 }
 if(events===null){
   const page=await call("play.actors",{run,id:target,fields:["extensions"]})
   const source=page.rows.find(x=>x.id===target)?.extensions?.destruction
   const h=source?.History
   if(page.tick!==t||!h)throw Error("No committed journal at "+t)
   const update=destructionJournal(target,h,through,undefined,source?.ContactTail)
   if(update.missed||update.through<through)throw Error("Incomplete journal at tick "+t)
   through=update.through
   for(const e of update.rows)newEvents.push({...e,available:true})
 }else for(const event of v.state[events]||[]){
   if(!event.available)throw Error("Event history overflow")
   const key=String(event.id)
   if(seen[key]===undefined){
     seen[key]=event.sequence
     newEvents.push(event)
   }else if(seen[key]!==event.sequence)throw Error("Conflicting event ID "+key)
 }
 out.push({tick:t,digest:v.digest,poses,events:newEvents,
           sequence:events===null?through:(v.state.status?.sequence||0)})
}
return out
"""

def _wait(p,job):
    """Keep a single host alive even if the build exceeds one CLI wait."""
    args=[p.binary,"mcp","--session",p.session,"--tools","job"]
    with subprocess.Popen(args,cwd=p.temp,env=p.env,stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE,text=True,bufsize=1) as proc:
        def invoke(rid,method,**params):
            row=dict(jsonrpc="2.0",method=method,params=params)
            if rid:
                row["id"]=rid
            proc.stdin.write(json.dumps(row)+"\n")
            proc.stdin.flush()
            if rid:
                for line in proc.stdout:
                    item=json.loads(line)
                    if item.get("id")==rid:
                        check("result" in item and not item["result"].get("isError"),
                              "cache.wait",job,str(item)[:600])
                        return item["result"]
                raise RuntimeError("MCP host ended before the job completed")
        invoke(1,"initialize",protocolVersion="2025-11-25",capabilities={},
               clientInfo=dict(name="destruction-cinema",version="1"))
        invoke(None,"notifications/initialized")
        page=2
        while True:
            args=dict(job=job,session=p.session,timeoutMs=60000)
            result=invoke(page,"tools/call",name="job_wait",arguments=args)["structuredContent"]
            if result["state"] not in ("queued","running","interrupted"):
                return result
            page+=1


def _expect(path, actual, expected):
    check(expected == actual, "cache.stale", path, "Cached data differs from the requested source",
          "Record a fresh cache or select the original revision", cached=actual, requested=expected)


def dependencies(p,asset,binding,*,revision=None,seed=1,clock=HZ):
    """Read current source identity without playing the take."""
    verified(asset)
    _expect("binding.source",binding["source"],asset["hash"])
    head = p.call("session.attach")["revision"]
    lock = p.call("plugin.package.list")["lock"]
    check("destruction" in lock,"cache.missing","destruction","No locked solver in the source")
    pkg = lock["destruction"]
    return dict(solver=asset["solver"],package=pkg["version"],archive=pkg["sha256"],
                source=asset["hash"],binding=digest(binding),clock=clock,seed=seed,
                revision=revision or head)


def validate(tape, expected=None):
    """Fail on the first named dependency difference. Never silently re-solve."""
    _expect("format",tape.get("format"),FORMAT)
    for name,value in (expected or {}).items():
        _expect(name,tape["dependencies"].get(name),value)
    _expect("clock",tape["dependencies"]["clock"],HZ)
    _expect("integrity",tape.get("integrity"),digest({k:v for k,v in tape.items() if k!="integrity"}))
    return tape


def _scene(p,revision):
    fields=["id","/components/Visual","/components/Transform","/components/Driver"]
    query=dict(fields=fields,revision=revision,limit=128)
    rows={}
    while True:
        page=p.call("scene.query",**query)
        for r in page["rows"]:
            visual=r[fields[1]]
            if not visual:
                continue
            t=r[fields[2]]
            driver=r[fields[3]]
            rows[r["id"]]=dict(visual=visual,at=t["translation"],rotation=t["rotation"],
                     scale=t["scale"],moving=driver is not None,hidden=bool(driver and driver["hidden"]))
        if not page.get("cursor"):
            break
        query.update(cursor=page["cursor"])
    return rows


def _owners(b,poses):
    mask=0
    ids=[]
    for name,body in b["controller"]["bodies"].items():
        if name in poses:
            bits=body["members"]
            check(not mask&bits,"cache.overlap",name,"Multiple visible owners for one fragment")
            mask|=bits
            ids.append(name)
    check(mask==(1<<len(b["keys"]))-1,"cache.hole",mask,"Missing visible fragment owner")
    return sorted(ids)


def record(p,asset,binding,run,*,revision=None,end,seed=1,events=None,actors=None):
    """Consume a fresh run through end inclusive. The cue interval is [0,end)."""
    check(type(end) is int and 0<end,"cache.end","end","Expected a positive tick")
    origin=p.call("run.recording",run=run)
    info=origin["recording"]
    deps=dependencies(p,asset,binding,revision=revision,seed=seed)
    _expect("run.revision",origin["revision"],deps["revision"])
    _expect("run.head",p.call("session.attach")["revision"],deps["revision"])
    _expect("run.tick",info["ticks"],0)
    _expect("run.seed",info["seed"],seed)
    _expect("patches",origin["patches"],[])
    scene=_scene(p,deps["revision"])
    solids=sorted(binding["actors"])
    ids=sorted(set(solids).union(actors if actors is not None else
                         [k for k,v in scene.items() if v["moving"]]))
    for name in ids:
        check(name in scene,"cache.track",name,"Driver needs a published Visual")
        scene[name]["moving"]=True
    camera=p.call("play.inspect",run=run)["camera"]
    frames,transitions,heard=[],[],{}
    previous=[]
    for i in range(0,end+1,8):
        data=dict(run=run,first=i,last=min(end,i+7),ids=ids,solids=solids,events=events,
                  target=binding["controller"]["target"],through=len(heard))
        batch=p.call("script.run",source=_COLLECT,input=data,
                     requestKey="capture/"+digest([run,i,data])[:20])["result"]
        for row in batch:
            tick=row["tick"]
            _expect("tick",tick,len(frames))
            owners=_owners(binding,row["poses"])
            if owners!=previous:
                transitions.append(dict(tick=tick,show=sorted(set(owners)-set(previous)),
                                        hide=sorted(set(previous)-set(owners))))
                previous=owners
            for event in row.pop("events"):
                ident=event["id"]
                _expect("event/"+str(ident),heard.setdefault(ident,event),event)
                check(0<=event["tick"]<=tick,"cache.event",ident,"Event outside committed time")
            check(row.pop("sequence")<=len(heard),"cache.events",tick,
                  "Incomplete event ledger","Keep each tick within the collection journal capacity")
            frames.append(row)
    close=p.call("run.recording",run=run)
    _expect("patches",close["patches"],[])
    _expect("final digest",close["recording"]["digest"],frames[-1]["digest"])
    _expect("simulation",close["recording"]["simulation"],info["simulation"])
    tape=dict(format=FORMAT,dependencies=deps,recording=close["recording"],end=end,
              scene=scene,ids=ids,camera=camera,frames=frames,transitions=transitions,
              events=sorted(heard.values(),key=lambda x:(x["tick"],x["sequence"])))
    tape["integrity"]=digest(tape)
    return tape


def sample(tape,tick):
    """Sample one validated take. No solver calls or timeline side effects."""
    check(math.isfinite(tick) and 0<=tick<=tape["end"],"cache.sample",tick,"Outside take")
    i=math.floor(tick)
    a=tape["frames"][i]["poses"]
    if tick==i:
        return {k:v.copy() for k,v in a.items()}
    b=tape["frames"][i+1]["poses"]
    poses={}
    # Never cross-fade one fragment topology into another. Interpolate only
    # the rigid tracks that exist on both sides of the ownership boundary.
    u=tick-i
    # The public camera samples the committed ceil(t) snapshot. Its
    # alpha blends only actors that already existed on the preceding tick.
    for id,y in b.items():
        x=a.get(id)
        if x is None or x==y:
            poses[id]=y.copy()
            continue
        sign=-1 if sum(i*j for i,j in zip(x[3:],y[3:]))<0 else 1
        q=[i*(1-u)+sign*u*j for i,j in zip(x[3:],y[3:])]
        length=math.hypot(*q)
        poses[id]=[i*(1-u)+u*j for i,j in zip(x[:3],y[:3])]+[v/length for v in q]
    return poses


def _compact(tape):
    previous=tape["frames"][0]["poses"]
    changes=[[]]
    for row in tape["frames"][1:]:
        current=row["poses"]
        delta=[]
        for i,name in enumerate(tape["ids"]):
            pose=current.get(name)
            if previous.get(name)==pose:
                continue
            if pose is None:
                delta.append([i,None])
            else:
                delta.append([i,[float(format(x,".9g")) for x in pose],int(name not in previous)])
        changes.append(delta)
        previous=current
    return dict(ids=tape["ids"],frames=changes)


_CREATE = """
const d=ctx.input.data
begin(d.title,"Cached rigid animation",d.environment,
 {sdk:{version:1},controls:{move:false,look:false},state:{sourceTick:0}},
 d.camera.eye,d.camera.target,d.camera.fov,d.terrain)
for(const [id,r] of Object.entries(d.scene)){
 const extra={Transform:{rotation:r.rotation,scale:r.scale}}
 if(r.moving)extra.Driver={hidden:r.hidden}
 shape(id,r.at,r.visual,extra)
}
route("cached",d.length,[],{})
return await assemble()
"""


def bake(p,asset,binding,tape,folder,*,seed=1,materials=None,eye=None,focus=None,
         fov=None,extras="",terrain=None,environment=None):
    """Validate against this source, then publish a fresh, solver-free game."""
    deps=dependencies(p,asset,binding,seed=seed)
    validate(tape,deps)
    return _publish(asset,binding,tape,Path(folder),materials,eye,focus,fov,extras,terrain,environment)


def _publish(asset,binding,tape,folder,materials=None,eye=None,focus=None,
             fov=None,extras="",terrain=None,environment=None):
    validate(tape,dict(source=asset["hash"],binding=digest(binding)))
    folder=folder.resolve()
    stage=folder/"cached"
    stage.mkdir(parents=True)
    q=gb.Project(stage,"theatre")
    models=publish(q,asset,binding["publication"],materials=materials)
    scene={id:dict(row) for id,row in tape["scene"].items()}
    for id,visual in models["visuals"].items():
        _expect("publication/"+id,digest(visual),digest(binding["actors"][id]["visual"]))
        def assets(v):
            return [x["asset"] for x in v.get("parts",[v]) if x["kind"]=="model"]
        _expect("model/"+id,assets(scene[id]["visual"]),assets(visual))
    first=tape["frames"][0]["poses"]
    for name in tape["ids"]:
        scene[name].update(hidden=name not in first)
        if name in first:
            pose=first[name]
            scene[name].update(at=pose[:3],rotation=pose[3:])
    initial=tape["camera"]
    camera=dict(eye=eye or initial["eye"],target=focus or initial["target"],fov=fov or initial["fov"])
    data=dict(title="Assembly study",scene=scene,camera=camera,length=tape["end"],
              environment=environment or dict(sun=[-.24,.49,-.8],wind=0,clouds=.32,
                                                vegetation=0,rain=0,sunStrength=3.8),
              terrain=terrain or dict(form="void",water="dry"))
    program="const tape="+json.dumps(_compact(tape),separators=(",",":"))+"\n"
    program+=(HERE/"cache.psy").read_text()
    revision=assemble.script(q,[],_CREATE.replace('route("cached"',extras+'\nroute("cached"'),
                             program,data)
    # Body or guest presence means this is no longer an isolated cache.
    _expect("plugins",q.call("plugin.inspect")["plugins"],[])
    for component in ("Body","Extensions"):
        field="/components/"+component
        rows=q.call("scene.query",revision=revision,fields=["id",field],limit=256)
        check(not rows["truncated"] and not any(r[field] for r in rows["rows"]),
              "cache.solve",component,"Expected an independent rigid animation")
    root=q.export(revision)
    receipt=dict(cache=tape["integrity"],revision=revision,build=q.build,export=str(root.relative_to(folder)),
                 camera=camera,models=models["bodies"],environment=data["environment"],terrain=data["terrain"],
                 tracks=tape["ids"],end=tape["end"],take="cached",
                 dependencies=tape["dependencies"],scriptBytes=len(program.encode()),plugins=[],bodies=0)
    gb.write(folder/"cache.json",tape)
    gb.write(folder/"playback.json",receipt)
    return dict(project=q,tape=tape,receipt=receipt,folder=folder)


# Only structural changes and the first LAND should be heard by default.
# DETACH and CONTACT would layer more sounds on those very same impacts.
SOUNDS={1:"fracture",3:"reseat",4:"land"}
_AUDIO=dict(cues={
    "fracture":dict(gain=.55,range=34,layers=[
        dict(wave="noise",hz=2940,end=780,duration=.128,gain=.32,attack=.001),
        dict(wave="sine",hz=276,end=112,duration=.057,gain=.19,attack=.001),
        dict(wave="noise",hz=850,end=261,duration=.24,gain=.27,start=.024,attack=.002)]),
    "land":dict(gain=.68,range=34,layers=[
        dict(wave="sine",hz=165,end=49,duration=.182,gain=.46,attack=.003),
        dict(wave="noise",hz=663,end=119,duration=.162,gain=.46,attack=.002)]),
    "reseat":dict(gain=.46,range=34,layers=[
        dict(wave="noise",hz=1120,end=370,duration=.093,gain=.41,attack=.003),
        dict(wave="sine",hz=71,end=95,duration=.123,gain=.32,start=.027,attack=.002)])
})


def timeline(cut,*,fps=24,shutter=180,shots=None,audio=None,sounds=None):
    """Compose constant-rate edits with sample-accurate, once-only event IDs."""
    tape=cut["tape"]
    receipt=cut["receipt"]
    validate(tape,receipt["dependencies"])
    _expect("cache",tape["integrity"],receipt["cache"])
    check(type(fps) is int and 0<fps<=120 and AUDIO_HZ%fps==0,
          "cache.fps","fps","Choose an integer frame rate dividing 48 kHz")
    check(math.isfinite(shutter) and 0<=shutter<=360,"cache.shutter","shutter","Expected degrees 0–360")
    camera=receipt["camera"]
    lens=36*9/16/(2*math.tan(math.radians(camera["fov"])*.5))
    defaults=dict(eye=camera["eye"],target=camera["target"],focalMm=lens)
    edits=[]
    cues=[]
    heard={}
    first=0
    sounds=SOUNDS if sounds is None else sounds
    samples=AUDIO_HZ//fps
    if shots is None:
        shots=[dict(id="assembly",frames=tape["end"]*fps//HZ)]
    for i,shot in enumerate(shots):
        name=shot.get("id","view"+str(i))
        start=shot.get("startTick",0)
        frames=shot["frames"]
        speed=shot.get("speed",1)
        check(type(frames) is int and frames>0 and -8<=speed<=8,
              "cache.speed",name,"Expected positive frame count and speed between -8 and 8")
        stop=start+frames*HZ*speed/fps
        check(min(start,stop)>=0 and max(start,stop)<=tape["end"],
              "cache.range",name,"Shot extends beyond the cached poses")
        tracks={**defaults,**shot.get("tracks",{})}
        check(not {"speed","shutter"}.intersection(tracks),"cache.clock",name,
              "Keep rate and shutter on the edit clock")
        edits.append(dict(id=name,range=[first,first+frames],startTick=start,
                          speed=speed,muteEvents=True,tracks=tracks))
        if speed>0 and not shot.get("muteEvents",False):
            for event in tape["events"]:
                tick=event["tick"]
                ident=event["id"]
                cue=sounds.get(event["kind"])
                if not (start<=tick<stop and cue and ident not in heard):
                    continue
                # Map to the nearest stereo sample before splitting into
                # frame number and offset. A tick is exactly 800 samples.
                sample_id=first*samples+min(frames*samples-1,round((tick-start)*AUDIO_HZ/HZ/speed))
                frame,offset=divmod(sample_id,samples)
                cues.append(dict(cue=cue,frame=frame,offsetSamples=offset,bus="effects",at=event["point"]))
                heard[ident]=dict(id=ident,tick=tick,sample=sample_id,cue=cue,shot=name)
        first+=frames
    sequence=dict(version=1,title="Assembly study",sensorMm=36,aspect=[16,9],fps=[fps,1],
                  shutter=shutter,shots=edits,cues=cues,audio=audio or _AUDIO)
    return sequence,list(heard.values())


def exposure(tape,sequence,frame,temporal):
    """Return the source times and rigid poses for a centered shutter."""
    check(type(temporal) is int and 1<=temporal<=32,"cache.temporal",temporal,
          "Expected 1–32 shutter samples")
    check(type(frame) is int and 0<=frame<sequence["shots"][-1]["range"][1],
          "cache.frame",frame,"Frame outside sequence")
    shot=next(s for s in sequence["shots"] if s["range"][0]<=frame<s["range"][1])
    scale=HZ*shot["speed"]*sequence["fps"][1]/sequence["fps"][0]
    center=shot["startTick"]+(frame+.5-shot["range"][0])*scale
    result=[]
    for i in range(temporal):
        t=center+((i+.5)/temporal-.5)*sequence["shutter"]/360*scale
        result.append(dict(tick=t,weight=1/temporal,poses=sample(tape,t)))
    return result


PASSES=["depth","motion","objectId","materialId","normal","albedo","direct"]


def render(cut,folder,*,fps=24,shots=None,temporal=3,shutter=180,width=320,height=180,
           passes=None,audio=None,sounds=None,warmup=1,rays=8,sampling_seed=None):
    """Render through the engine's film worker and verify images, replay and mix."""
    manifest=cut["receipt"]
    p=cut["project"]
    out=Path(folder)
    out.mkdir(parents=True,exist_ok=True)
    seq,cues=timeline(cut,fps=fps,shutter=shutter,shots=shots,audio=audio,sounds=sounds)
    source=dict(sequence=seq,build=manifest["build"],revision=manifest["revision"],take=manifest["take"],
                preset="preview",width=width,height=height,outputs=["png","exr","wav"],
                passes=passes or PASSES,spatial=1,temporal=temporal,warmup=warmup,rays=rays)
    if sampling_seed is not None:
        check(type(sampling_seed) is int and 0<=sampling_seed<=4294967295,
              "cache.samplingSeed","sampling_seed","Use a 32-bit unsigned integer")
        source["samplingSeed"]=sampling_seed
    key="cached/"+digest(source)[:22]
    plan=p.call("film.plan",**source,requestKey=key+"/plan")
    ident=plan["id"]
    root=p.root/plan["root"]
    gb.write(out/"edit.json",dict(cache=manifest["cache"],projectRoot=plan["root"],
             plan=ident,source=source,events=cues))
    job=p.call("film.render",plan=ident,requestKey=key+"/film")["id"]
    state=_wait(p,job)
    check(state["state"]=="succeeded","cache.render",ident,str(state)[:1500])
    verified=p.call("film.verify",plan=ident)
    replay=p.call("film.replay",plan=ident,limit=0)
    check(verified["valid"] and replay["valid"] and replay["matchesPlan"],
          "cache.verify",ident,"Worker verification failed",verification=verified,replay=replay)
    ledger=p.call("film.audio",plan=ident,view="cues",limit=64)
    while len(ledger["rows"])<ledger["total"]:
        offset=len(ledger["rows"])
        page=p.call("film.audio",plan=ident,view="cues",limit=64,offset=offset)
        check(page["rows"],"cache.audio",ident,"Missing cue ledger page")
        ledger["rows"].extend(page["rows"])
        ledger["next"]=page["next"]
    _expect("audio.events",[(x["sample"],x["cue"]) for x in ledger["rows"]],
                            [(x["sample"],x["cue"]) for x in cues])
    _expect("audio.drift",ledger["maxDriftSamples"],0)
    _expect("audio.samples",ledger["samples"],seq["shots"][-1]["range"][1]*(AUDIO_HZ//fps))
    report=dict(verified=verified["valid"],plan=ident,cache=manifest["cache"],
                replay=replay,ledger=ledger,sha256=gb.sha((root/"manifest.json").read_bytes()))
    gb.write(out/"delivery.json",report)
    return dict(root=root,edit=source,events=cues,report=report)


def encode(cut,delivery,folder,*,format="webm"):
    """Make an optional movie from a verified engine master."""
    check(format in ("webm","mp4"),"cache.format",format,"Choose webm or mp4")
    report=delivery["report"]
    _expect("cache",report["cache"],cut["receipt"]["cache"])
    _expect("verified",report["verified"],True)
    plan=report["plan"]
    movie=cut["project"].call("film.encode",plan=plan,format=format,requestKey=format+"/"+plan)
    _expect("movie.verified",movie["verified"],True)
    _expect("movie.frames",movie["decoded"],delivery["edit"]["sequence"]["shots"][-1]["range"][1])
    gb.write(Path(folder)/(format+".json"),movie)
    return movie
