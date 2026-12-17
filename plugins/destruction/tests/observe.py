"""One existing run, two clocks, journal overrun, active body ownership and stale pages."""
from game import *
import argparse
import subprocess
from bind import debris_only
from observe import observe,client
from solid import tag

GAME="""
function step(f){
 const actors={},x=f.extension("destruction"),{target,revision}=collection
 destructionStep(f,collection,actors,x)
 if(f.tick===2)x.methods.detach("cut",{target,revision,request:1,group:2,cause:15})
 if(f.tick===4) {
   const m=x.methods,s=m.inspect({target})
   f.state.before={status:s,events:[]}
   for(let i=1;i<=s.sequence;i++)f.state.before.events.push(m.event({target,sequence:i}))
 }
 return {actors}
}
return {step}
"""

DUST="""
function step(f){
 const x=f.extension("destruction"),{target,revision}=collection,t=f.tick
 if(t<=346)x.methods.cue("effect",{target,revision,request:t,point:[t/10,0,0],part:16,
         material:TAG,cause:t,water:t%3===0})
 if(t===347){
   f.state.events=[10,11,50,346].map(sequence=>x.methods.event({target,sequence}))
 }
 return {}
}
return {step}
"""

def harness(p,run,target):
    call=client(p.binary,p.session,env=p.env,cwd=p.temp)
    def view(op,**args):
        return observe(call,run,target,op,**args)
    def cli(op,*args):
        return json.loads(subprocess.check_output(
           [sys.executable,"-B",AUTHOR/"destruction.py","observe",op,"--run",run,
             "--target",target,"--session",p.session,*args],text=True,env=p.env,cwd=p.temp))
    return view,cli


def physical(p):
    b=panel(effects={"floor":0})
    rev=world(p,b,GAME,terrain=dict(form="flat",water="dry"))
    run=start(p,rev)
    view,cli=harness(p,run,"panel")
    assert view("describe")["ok"]
    assert not view("patch")["ok"]
    assert view("events",limit=0)["code"]=="range"
    assert view("events",limit=97)["code"]=="range"
    assert view("events",after=1)["code"]=="future"
    a=step(p,run,0,2)
    before=view("profile")
    stage=cli("pending")
    assert before["ok"] and stage["ok"] and before["digest"]==stage["digest"]==a["digest"]
    assert stage["through"]==1 and stage["effective"]==3 and stage["rows"][0]["staged"]
    assert not stage["rows"][0]["failed"] and stage["rows"][0]["goal"]
    members=cli("members","--limit","1","--tick","2")
    assert members["more"] and members["rows"][0]["members"]&1,members
    path=p.temp/"page.json"
    gb.write(path,members)
    tail=cli("members","--limit","1","--cursor",path)
    assert not tail["more"] and tail["rows"][0]["moving"]
    assert tail["rows"][0]["next"]!=tail["rows"][0]["owner"]
    assert view("profile",revision=0)["code"]=="revision"
    assert view("connections",cursor=members["cursor"])["code"]=="cursor"
    assert view("profile",expectedDigest="old")["code"]=="stale"
    assert view("profile",expectedTick=3)["code"]=="stale"
    assert p.call("play.inspect",run=run)["digest"]==a["digest"]
    row=step(p,run,2,3)
    assert view("members",cursor=members["cursor"])["code"]=="cursor"
    assert view("pending")["through"]==0
    after=view("connections")
    assert after["rows"][0]["failed"] and not after["rows"][0]["staged"]
    assert view("members")["rows"][1]["owner"]==tail["rows"][0]["next"]
    profile=cli("profile")
    assert profile["simulation"]["active"]==1 and profile["simulation"]["actors"]==2
    ledger=cli("events")
    assert row["digest"]==ledger["digest"]==profile["digest"]
    future=step(p,run,3,4)
    witness=future["state"]["before"]
    assert len(ledger["rows"])==len(witness["events"])>=2
    for actual,event in zip(ledger["rows"],witness["events"]):check_event(actual,event)
    stop(p,run,4)
    return dict(pending=stage,first=members,continuation=tail,profile=profile,ledger=ledger,
                staleAndRangeChecks=8,digestPreserved=True)
def cosmetic(p):
    asset,_=prepare(dict(id="ash",material="ceramic",source=dict(kind="box",size=[1,1,1])))
    cfg=debris_only(asset,capacity=42,cues=2,palette=dict(ceramic=dict(count=16)))
    target=cfg["controller"]["target"]
    rev=world(p,cfg,DUST.replace("TAG",str(tag("ceramic"))))
    run=start(p,rev)
    view,cli=harness(p,run,target)
    for i in (0,120):step(p,run,i,i+120)
    mark=step(p,run,240,346)
    high=cli("profile")
    assert high["simulation"] is None and high["emitters"]["allocated"]==42
    assert view("pending")["code"]=="cosmetic"
    x=cli("events","--limit","17")
    assert x["missed"]==10 and x["oldest"]==11 and x["through"]==346
    pages=[x]
    while pages[-1]["more"]:
        page=view("events",cursor=pages[-1]["cursor"],limit=17)
        assert page["ok"] and not page["missed"] and page["digest"]==mark["digest"]
        pages.append(page)
    items={r["sequence"]:r for page in pages for r in page["rows"]}
    assert list(items)==list(range(11,347))
    assert set(x["event"] for x in items.values())=={"water","burst"}
    assert view("events",after=346)["rows"]==[]
    assert p.call("play.inspect",run=run)["digest"]==mark["digest"]
    events=step(p,run,346,347)["state"]["events"]
    assert not events[0]["available"]
    for w in events[1:]:check_event(items[w["sequence"]],w)
    stop(p,run,347)
    return dict(profile=high,first=x,pages=len(pages),seen=len(items),oldest=x["oldest"],
                droppedEvents=x["missed"],digestPreserved=True)

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    report={}
    for task in (physical,cosmetic):
        with gb.sandbox() as p:report[task.__name__]=task(p)
        print(task.__name__,"snapshot checks passed",flush=True)
    if args.out:gb.write(args.out,report)
