"""Two attached players, a late observer, speculative separation and rollback."""
from game import *
from solid import tag
import argparse

GAME="""
function step(f){
 const x=f.extension("destruction"),d=x.methods,t=f.tick,s=f.state
 const {target,revision}=collection
 const actors={},events=[]
 destructionStep(f,collection,actors,x)
 if(f.pressed.release){
    d.detach("separate",{target,revision,request:1,group:2,cause:17})
    s.issued++
 }
 if(f.pressed.glint){
    d.cue("glint",{target,revision,request:1,point:[-1,1,0],part:55,material:MATERIAL,cause:98})
    s.glints++
 }
 const info=d.inspect({target})
 s.topology=info.topology
 s.active=info.active
 s.supported=info.supported
 while(s.events.length<info.sequence&&s.events.length<20) {
   const row=d.event({target,sequence:s.events.length+1})
   if(!row.available)throw Error("history missing")
   s.events.push({kind:row.kind,id:row.id,at:row.tick})
   events.push({kind:"division",detail:{kind:row.kind,source:row.id}})
 }
 for(const hit of destructionEffects(f,x,target,s.cursor)) {
   if(s.lanes.includes(hit.key))throw Error("Duplicate feedback after correction")
   s.lanes.push(hit.key)
   events.push({kind:"touch",detail:{source:hit.source,lane:hit.lane,sample:hit.sample}})
 }
 return {actors,events}
}
return {step}
"""

AXES=[dict(id="release",label="Separate",key="KeyK",button=0),
      dict(id="glint",label="Cosmetic",key="KeyT",button=1),
      dict(id="observe",label="Watch",key="KeyO",button=2)]
FIELDS=["/play/state/"+k for k in ("issued","glints","topology","active","supported","events","lanes")]
FIELDS+=["/play/extensions/destruction/channels/impacts/"+v for v in ("data","tick")]
FIELDS+=["/play/extensions/destruction/components/panel/Dispatch/"+v for v in ("supported","topology")]


def scene(p):
    b=panel("brick",effects=dict(cues=2,launch=[.1,1.6,.3,.5],wind=0))
    options=dict(play=dict(controls=dict(move=False,look=False,actions=AXES),physics=dict(gravity=[0,0,0])))
    rev=world(p,b,GAME.replace("MATERIAL",str(tag("brick"))),functions=(AUTHOR/"effects.psy").read_text(),
              state=dict(cursor={},events=[],lanes=[],issued=0,glints=0,topology=0,active=0,supported=3),
              options=options)
    return rev


def observe(p,build,speculative=True,clock=None):
    label="delayed" if speculative else "immediate"
    counter=0
    def change(method,**kwargs):
        nonlocal counter
        counter+=1
        return p.call("network."+method,requestKey=label+"/"+method+"/"+str(counter),**kwargs)
    started=change("open",build=build,seed=317,snapshotTicks=4,maxPrediction=10,lagTicks=32,
                   seats=[dict(axes=[a["id"]]) for a in AXES])
    network=started["network"]
    def advance(n,settle=False):
        return change("advance",network=network,ticks=n,settle=settle)
    def read(method,**kwargs):
        return p.call("network."+method,network=network,**kwargs)
    def inspect(client=None,view="confirmed"):
        args=dict(client=client,view=view) if client else {}
        snapshot=read("inspect",fields=FIELDS,**args)
        return dict(fields=snapshot["fields"],digest=snapshot["world"]["digest"])
    def attach(client,seat):
        return change("join",network=network,client=client,seat=seat,handshake=started["handshake"])
    try:
        attach("builder",0)
        attach("artist",1)
        for client,axis,when in [("builder","release",5),("artist","glint",9)]:
            for seq in [1,2]:
                change("input",network=network,client=client,tick=clock[axis][seq-1] if clock else when+seq-1,sequence=seq,
                       input={axis:2-seq},delayTicks=10 if speculative else 0)
        advance(6)
        early=dict(server=inspect(),prediction=inspect("builder","predicted"))
        if speculative:
            assert early["server"]["digest"]!=early["prediction"]["digest"],early
        advance(19)
        attach("gallery",2)
        settled=advance(53,settle=True)
        server=inspect()
        clients={name:inspect(name) for name in ["builder","artist","gallery"]}
        assert settled["converged"] and all(s==server for s in clients.values()),(settled,clients)
        history=read("history",kind="rollback")
        compare=read("compare")
        assert compare["mismatches"]==0
        trace=read("recording")
        for client in clients:
            r=read("recording",client=client)
            assert r["recording"]["integrity"]==trace["recording"]["integrity"]
            assert r["eventHash"]==trace["eventHash"]
        digest=trace["recording"]["integrity"]
        decisions=read("history",kind="decision")["rows"]
        return dict(early=early,fields=server["fields"],tick=settled["confirmedTick"],clients=sorted(clients),
                    eventHash=trace["eventHash"],corrections=history["total"],
                    digest=server["digest"],recording=digest,events=settled["server"]["events"],decisions=decisions,commands=trace["recording"]["inputs"])
    finally:
        change("close",network=network)
def execute(output):
    with gb.sandbox() as p:
        rev=scene(p)
        p.export(rev)
        slow=observe(p,p.build)
        if output:gb.write(output,dict(revision=rev,build=p.build,delayed=slow))
        print("Network delayed",slow["corrections"],"corrections",slow["events"],"events",flush=True)
        # A late message is applied at the next available tick. Hold the
        # authoritative input tape fixed, varying only transport and prediction.
        clock={key:[r["committedTick"] for r in slow["decisions"] if r["client"]==client]
               for key,client in [("release","builder"),("glint","artist")]}
        assert all(len(v)==2 for v in clock.values()) and clock["release"][0]>5
        fast=observe(p,p.build,False,clock)
        if output:gb.write(output,dict(revision=rev,build=p.build,delayed=slow,control=fast))
        assert slow["corrections"]>0
        for k in ["fields","eventHash","digest","events","commands","recording"]:
            assert slow[k]==fast[k],(k,str(slow[k])[:700],str(fast[k])[:700])
        assert all(r["status"]=="measured" for r in slow["fields"].values()),slow["fields"]
        def value(name):
            return slow["fields"]["/play/state/"+name]["value"]
        assert value("issued")==value("glints")==value("topology")==value("active")==value("supported")==1
        lanes=value("lanes")
        assert len(lanes)==len(set(lanes))==6,lanes
        events=value("events")
        for kind in [1,2,12]:
            assert sum(e["kind"]==kind for e in events)==1,events
        print("Three replicas confirmed the same state with",len(lanes),"stable landing keys")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    execute(parser.parse_args().out)
