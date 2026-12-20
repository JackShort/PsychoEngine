"""Adaptive score and acoustic controller QA in an isolated project."""
import argparse
import math
import subprocess
from agent import *
from author import await_build
from audio import read_wave

def compose(p,settings,files):
    c=p.call
    layout=p.cook("arrange",settings,files)
    save(p.out/"layout.json",layout)
    installation=install(p,settings,files)
    assert installation["recipeSha256"]==layout["report"]["recipeSha256"]
    doc=c("plugin.documents",document="soundscape")["rows"][0]
    replay=p.cook("arrange",{},files+[dict(id="recipe",document="soundscape",sha256=doc["digest"])])
    assert replay["report"]==layout["report"]
    setup=layout["report"]["install"]
    assert c("script.read",id=setup["script"])["source"]==setup["source"]
    ops=[dict(op="script.set",id="game",source=(p.package/"examples/hall.psy").read_text()),
         dict(op="terrain.configure",value={"form":"void","water":"dry"}),
         dict(op="game.set",field="environment.vegetation",value=0),
         dict(op="create",id="partition",at=[0,1,0],components={
             "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.2,1.4,1]}},
             "Visual":{"kind":"box","size":[0.4,2.8,2],"color":"#558877"}})]
    p.rev=c("scene.patch",base=p.rev,ops=ops,requestKey=key())["revision"]
    invoke=lambda f,*args:c("sdk.invoke",id="hall",method=f,args=args,budget=100000)["result"]
    assert invoke("sampleAt",4,917)==96917
    assert invoke("boundary",917,917,4)==dict(beat=0,sample=917)
    assert invoke("boundary",918,917,4)==dict(beat=4,sample=96917)
    render=c("audio.inspect",bake=True)
    assert sum(g["unitsPerSample"] for g in render["graphs"])==layout["report"]["budget"]["unitsPerSample"]
    save(p.out/"graph.json",render)
    print("installed",p.rev,layout["report"]["budget"],flush=True)
    return layout["report"]


def advance(p):
    c=p.call
    run=c("run.start",revision=p.rev,requestKey=key())["run"]
    marks={}
    states={}
    saves={}
    at=0
    for t in [1,2,8,13,30,31,40,55,61,65,76,90]:
        got=c("run.step",run=run,expectedTick=at,ticks=t-at,requestKey=key())
        assert got["tick"]==t and not got.get("error"),got
        at=t
        marks[t]=got["digest"]
        state=c("play.inspect",run=run)["state"]["audio"]
        states[t]=state
        save(p.out/"states.json",states)
        if t in (1,8,31,55):
            saves[t]=c("run.snapshot",run=run,expectedTick=t,requestKey=key())["snapshot"]
    closed=states[1]["sources"]["organ"]
    assert closed["facts"]["obstruction"]==1 and closed["facts"]["hits"]==["partition"]
    assert closed["queue"][0]["sample"]==800+round(6*48000/343)
    assert not closed["playing"] and states[2]["sources"]["organ"]["playing"]
    portal=states[13]["sources"]["organ"]["facts"]
    assert portal["obstruction"]==1 and portal["path"]==["gate"] and portal["queries"]==7
    assert abs(portal["metres"]-(5+math.sqrt(13)))<1e-6
    assert portal["controls"]["amp"]>5*closed["facts"]["controls"]["amp"]
    clear=states[40]["sources"]["organ"]["facts"]
    assert clear["path"]==[] and clear["obstruction"]==0 and clear["metres"]==2
    assert clear["controls"]["wide"]>0.6
    assert states[65]["sources"]["organ"]["playing"] is False
    assert states[8]["music"]["pending"]["sample"]==24917
    assert states[30]["music"]["current"]=="waiting"
    x=states[31]["music"]
    assert x["current"]=="crossing" and x["last"]["sample"]==24917 and x["last"]["end"]==30917
    assert states[61]["music"]["last"]["sample"]==48917
    assert states[76]["music"]["playing"] is False
    assert states[90]["music"]["starts"]==1 and states[90]["music"]["changes"]==2
    print("timed score ramps, portal and obstruction",flush=True)
    return run,states,marks,saves


def music_events():
    selected=lambda k:"hall_m_"+k
    events=[dict(sample=917,cue=selected(k),instance=selected(k),priority=5,bus="music")
            for k in ("bells","drone")]
    for at,vol in [(24917,[0.57,0.22]),(48917,[0,0])]:
        events+=[dict(sample=at,parameter=selected(k)+"_amp",value=v)
                 for k,v in zip(("bells","drone"),vol)]
    return events+[dict(sample=60800,stop=selected(k)) for k in ("bells","drone")]

def mix(p,run,states,marks,saves):
    c=p.call
    full=c("audio.render",run=run,requestKey=key())
    stereo=read_wave(c,full)
    total=full["report"]["samples"]
    summary=full["report"]["continuous"]
    assert summary["dropped"]==0 and summary["starts"]==3 and summary["stops"]==3
    assert not full["report"]["clipped"]
    assert summary["edits"]==17,summary
    music=c("audio.render",run=run,mix={"stem":"music"},requestKey=key())
    score=read_wave(c,music)
    dry=c("audio.render",revision=p.rev,mix=dict(stem="music",samples=total,
                                               events=music_events()),requestKey=key())
    manual=read_wave(c,dry)
    assert manual==score, "music differs from absolute sample schedule"
    effects=c("audio.render",run=run,mix={"stem":"effects"},requestKey=key())
    sound=read_wave(c,effects)
    x=struct.unpack("<"+"hh"*total,sound[44:])
    def rms(a,b):
        return math.sqrt(sum((s/32768)**2 for s in x[2*a:2*b])/(2*(b-a)))
    levels=dict(closed=rms(4200,9500),portal=rms(14500,27500),inside=rms(41000,50000))
    first=next(i//2 for i,v in enumerate(x) if v)
    assert 1640<=first<1700,first
    assert levels["closed"]>0 and levels["portal"]>levels["closed"]*5 and levels["inside"]>levels["portal"]*2,levels
    print("measured",levels,first,flush=True)
    for name,data in [("mix",stereo),("score",score),("effects",sound)]:
        (p.out/(name+".wav")).write_bytes(data)
    profile=c("run.profile",run=run)
    query=next(r["scene"] for r in profile["rows"] if r["module"]=="world")
    assert query["items"]==states[90]["totalQueries"] and query["hits"]>0
    for t,snap in saves.items():
        read=c("run.restore",run=run,expectedTick=90,snapshot=snap,requestKey=key())
        assert read["digest"]==marks[t]
        after=c("run.step",run=run,expectedTick=t,ticks=90-t,requestKey=key())
        assert after["digest"]==marks[90]
    again=c("audio.render",run=run,requestKey=key())
    assert read_wave(c,again)==stereo
    print("paired simulation checkpoint and PCM",flush=True)
    return dict(sha256=digest(stereo),samples=total,firstAudibleFrame=first,
                samplePlanExact=True,musicPCM=digest(score[44:]),rms=levels,
                starts=summary["starts"],edits=summary["edits"],drops=summary["dropped"],
                scene=query,restored=list(saves))


def install(p,settings,files):
    c=p.call
    source=(p.package/"examples/install.psy").read_text()
    def run(commit):
        return c("script.run",source=source,input=dict(args=settings,files=files,
                 sha256=p.sha,document="soundscape",commit=commit),requestKey=key())["result"]
    preview=run(False)
    assert preview["revision"]==c("session.attach")["revision"]==p.rev
    step=run(True)
    p.rev=step["revision"]
    assert step["library"]=="hall" and step["budget"]==preview["budget"]
    print("Psychoscript install",step["recipeSha256"],flush=True)
    return step


def samples(p):
    settings=read(p.package/"examples/hall.json")
    first=p.add("pulse",tone(48000,48000,220))
    second=p.add("echo",tone(44200,44100,427,1))
    files=[first,second]
    settings["music"]["stems"]["drone"]["source"]=dict(type="sample",file="pulse",beats=2)
    reader=dict(type="sample",file="echo",start=50,end=44150,beats=2)
    settings["music"]["stems"]["bells"]["source"]=reader
    c=p.call
    # Retiming a sample is always explicit.
    reader["end"]=44120
    reject("off tempo",c,"plugin.cook",revision=p.rev,id="audio",method="arrange",
           sha256=p.sha,args=settings,files=files,requestKey=key())
    reader["fitRate"]=True
    res=p.cook("arrange",settings,files)["report"]
    assert 0.99<res["readers"][0]["rate"]<1
    reader["end"]=44150
    reader["fitRate"]=False
    return settings,files


def manual(p,summary,states,layout):
    c=p.call
    events=music_events()
    previous={}
    voice="hall_s_organ"
    for tick in [1,13,40]:
        controls=states[tick]["sources"]["organ"]["controls"]
        for k in ["tone","amp","pan","tight","wide"]:
            v=controls[k]
            if v!=previous.get(k):
                events.append(dict(sample=tick*800,parameter=voice+"_"+k,value=v))
        previous=controls
    events+=[dict(sample=1640,cue=voice,instance=voice,bus="effects",priority=2),
             dict(sample=52000+round(2*48000/343),stop=voice)]
    events.sort(key=lambda e:e["sample"])
    full=c("audio.render",revision=p.rev,mix=dict(samples=summary["samples"],events=events),requestKey=key())
    raw=read_wave(c,full)
    assert digest(raw)==summary["sha256"], "absolute sample plan differs from game"
    render=dict(events=events,samples=summary["samples"],expected=digest(raw[44:]),
                plugin=read(p.package/"dsp.json"),files=list(layout["samples"]),
                config=dict(layout["install"]["audio"],reverb=0))
    save(p.out/"schedule.json",render)
    return render


def portable(p,run,marks,schedule,client,browser):
    c=p.call
    home(p,client)
    job=await_build(c,c("build.create",revision=p.rev,requestKey=key()))
    assert job["state"]=="succeeded",job
    build=job["build"]
    assert c("build.verify",build=build)["verified"]>8
    c("export.web",build=build,path="dist/audio",requestKey=key())
    base=next((p.root/"dist/audio").rglob("world.json")).parent
    expected=c("run.recording",run=run)["recording"]
    replay=p.out/"recording.json"
    save(replay,expected)
    summary=json.loads(subprocess.check_output(
        ["node",HOME/"tests/plugins/navigation_sdk.mjs",base,replay,json.dumps(marks)]))
    print("portable state and seek",summary["digest"],flush=True)
    summary.update(build=build,playerSha256=digest((base/"player_bg.wasm").read_bytes()))
    ref=p.out/"web.json"
    save(ref,dict(schedule,build=build))
    if browser:
        summary["browser"]=json.loads(subprocess.check_output(
            ["node",PLUGIN/"tests/film.mjs",base,ref,HOME],text=True).splitlines()[-1])
    return summary


def check(p,client,browser,use_samples):
    cfg,files=samples(p) if use_samples else (read(p.package/"examples/hall.json"),[])
    layout=compose(p,cfg,files)
    run,states,marks,saves=advance(p)
    summary=mix(p,run,states,marks,saves)
    summary.update(package=p.sha,engineSha256=fingerprint(p.call.binary),
                   budget=layout["budget"],samplesUsed=layout["samples"],
                   timing=layout["readers"],recipe=layout["recipeSha256"],
                   control=[states[t]["music"]["last"] for t in (31,61)],
                   paths=[states[t]["sources"]["organ"]["facts"] for t in (1,13,40)])
    schedule=manual(p,summary,states,layout)
    save(p.out/"report.json",summary)
    summary["portable"]=portable(p,run,marks,schedule,client,browser)
    save(p.out/"report.json",summary)
    print("verified",p.out/"report.json")

if __name__=="__main__":
    cli=argparse.ArgumentParser()
    cli.add_argument("--engine",type=Path,default=ENGINE/"target/release/engine")
    cli.add_argument("--package",type=Path,default=CACHE/"package")
    cli.add_argument("--client",type=Path,default=ENGINE/"target/client")
    cli.add_argument("--out",type=Path,required=True)
    cli.add_argument("--procedural",action="store_true")
    cli.add_argument("--browser",action="store_true")
    args=cli.parse_args()
    check(Project(args.out,package=args.package,binary=args.engine),args.client,args.browser,not args.procedural)

