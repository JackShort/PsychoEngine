"""Measure a complete deterministic junction and a nearby three-position stall."""
from showcase import *
from math import dist

def queries(p,run,actions):
    x=p.call("play.inspect",run=run,extensionQueries=[
        dict(plugin="crowds",method=method,args=args)for method,args in actions])["extensionQueries"]
    assert len(x["rows"])==len(actions)and all(r["tick"]==x["tick"]for r in x["rows"])
    return x["tick"],[r["value"]for r in x["rows"]]

def pages(p,run):
    calls=[("pedestrians",dict(stream=s,offset=o))for s in (1,2)for o in range(0,500,32)]
    t,records=queries(p,run,calls)
    entries={}
    for page in records:
        assert page["tick"]==page["integrated"]==t
        for j,n in enumerate(page["ids"]):
            if not n:continue
            assert n not in entries
            state=page["state"][j]
            assert state[2]==0 and abs(dist(page["goals"][j],page["positions"][j])-state[1])<.0001
            entries[n]=dict(position=page["positions"][j],goal=page["goals"][j],
                left=state[1],speed=state[0],wait=page["heldTicks"][j],arrival=state[3])
    assert set(entries)==set(range(257,1257))
    for key in ("position","goal"):
        assert len(set(tuple(r[key])for r in entries.values()))==1000
    return entries

def measure(p,run,mark):
    jobs=[("crossing",dict(stream=s))for s in (1,2)]
    jobs.extend([("population",dict(stream=s))for s in (1,2)])
    jobs.append(("queue",dict(point=1)))
    t,records=queries(p,run,jobs)
    assert t==mark
    x,y,a,b,stall=records
    assert x["tick"]==y["tick"]==x["integrated"]==y["integrated"]==t
    assert x["owner"]==y["owner"]and x["token"]==y["token"]
    assert not x["inside"]*y["inside"] and not (x["grant"]and y["grant"])
    assert x["admitted"]-x["exited"]==x["inside"]
    assert y["admitted"]-y["exited"]==y["inside"]
    assert all(l["count"]==500 and l["minimum"]>=.56995 for l in (a,b))
    owners=[n for n in stall["owners"]if n]
    assert len(owners)==len(set(owners))<=stall["capacity"]==3
    assert not stall["closed"]&stall["occupied"]
    if mark>=48:assert 2 not in owners
    return dict(tick=t,arms=[x,y],population=[a,b],stall=stall)

def record_case(p,rev,recipe,directory):
    run=p.call('run.start',revision=rev,seat=0,seed=recipe["seed"],requestKey='initial')['run']
    lock=p.call("plugin.package.list")['lock']['crowds']
    result=dict(lock=lock,revision=rev,seed=recipe["seed"],samples=[],marks={})
    previous=0
    milestones=[3,45,48,109,115,169,170,172,208,213,384,385,575,800,967,1250,1610,1980,2300,2850,3400,4000,recipe["ticks"]]
    for mark in milestones:
        step=p.call('run.step',run=run,ticks=mark-previous,expectedTick=previous,requestKey='visit-'+str(mark))
        assert step['tick']==mark,str(step.get('failure'))[:650]
        sample=measure(p,run,mark)
        sample["digest"]=step["digest"]
        result['samples'].append(sample)
        result['marks'][mark]=step['digest']
        x,y=sample["arms"]
        print('tick',mark,'token',x["token"],'admit',x["admitted"],y["admitted"],
            'inside',x["inside"],y["inside"],'arrived',sum(a["arrived"] for a in sample["population"]),flush=True)
        if mark in (3,208,1250,2300,recipe["ticks"]):
            entries=pages(p,run)
            gb.write(directory/('members-'+str(mark)+'.json'),entries)
            if mark==3:initial=entries
            if mark==recipe["ticks"]:end=entries
        if mark==170:
            assert not x["open"]and x["inside"]and x["draining"]
            closing=x["admitted"]
            save=p.call("run.snapshot",run=run,expectedTick=mark,requestKey="save")["snapshot"]
        if 170<=mark<385:
            assert not x["grant"]and not x["open"]and x["admitted"]==closing
        if mark==385:
            assert x["open"]
            p.call('run.restore',run=run,expectedTick=mark,snapshot=save,requestKey='resume')
            again=p.call('run.step',run=run,expectedTick=170,ticks=mark-170,requestKey='again')
            assert again['digest']==step['digest']
            assert measure(p,run,mark)=={k:v for k,v in sample.items()if k!='digest'}
            result['replay']=dict(fromTick=170,through=mark,digest=again['digest'])
            midway=p.call("run.snapshot",run=run,expectedTick=mark,requestKey="at-counter")["snapshot"]
        if mark==800:
            # Resume six in-progress and queued customers before any service completes.
            served=p.call("play.inspect",run=run)["state"]["served"]
            assert len(served)==len(set(e["token"]for e in served))==6
            assert {e["id"]for e in served}=={1,3,4,5,6,7}
            assert all(e["elapsed"]==recipe["counter"]["dwell"] for e in served)
            assert not any(sample["stall"]["owners"])and not sample["stall"]["waiting"]
            p.call('run.restore',run=run,expectedTick=mark,snapshot=midway,requestKey='restore-counter')
            again=p.call('run.step',run=run,expectedTick=385,ticks=mark-385,requestKey='counter-again')
            assert again["digest"]==step["digest"] and p.call("play.inspect",run=run)["state"]["served"]==served
            result["counterReplay"]=dict(fromTick=385,through=mark,digest=again["digest"],served=served)
        previous=mark
        gb.write(directory/'checkpoints.json',result)
    state=p.call('play.inspect',run=run)['state']
    assert not state.get('conflicts',0)and not state["rejected"]and state["issued"]==state["confirmed"]
    assert state["envelopeChecks"]>1000
    assert all(final['arrival']>0 and final['left']<.00011 for final in end.values())
    assert {n for n in end if initial[n]['goal']!=end[n]['goal']}=={257,757}
    assert all(a["exited"]==500 and a["peak"]>0 for a in (x,y))
    assert sum(a["arrived"]for a in sample["population"])==1000
    _,rows=queries(p,run,[("page",{"first":1})])
    page=rows[0]
    assert page["ids"][:7]==list(range(1,8))
    assert all(m[3]==2 for m in page["motions"][:7])
    errors=[dist(a,b)for a,b in zip(page["positions"],recipe["counter"]["exit"])]
    assert len(errors)==7 and max(errors)<=recipe["groups"][0]["profile"]["limits"][-1]+1.e-4
    assert state["served"]==served and not state["depart"] and state["g"]["arrived"]==7
    assert sample["stall"]["invalidations"]==1 and not sample["stall"]["blocked"]
    result["summary"]=dict(exitDistance=errors,arrived=len(end),latest=max(a["arrival"]for a in end.values()),
        physicalQueue=sample["stall"],maximumWaiting=max(x["peak"],y["peak"]),
        envelopeChecks=state["envelopeChecks"],replans=[a["replans"]for a in sample['population']],
        peakSampledReservations=max(sum(a["inside"]for a in row["arms"])for row in result["samples"]))
    gb.write(directory/'checkpoints.json',result)
    rec=p.call('run.recording',run=run)["recording"]
    assert rec["digest"]==step["digest"]
    assert rec["ticks"]==recipe["ticks"]
    gb.write(directory/"recording.json",rec)
    print("All arrived",result['summary']['latest'],'peak wait',result["summary"]["maximumWaiting"])

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    parser.add_argument('--export',action='store_true',help="Retain the project and sealed browser build")
    options=parser.parse_args()
    dest=options.folder.resolve();dest.mkdir(parents=True,exist_ok=True)
    settings=scene('junction')
    if options.export:
        p=gb.Project(dest)
        record_case(p,author(p,settings),settings,dest)
    else:
        with gb.sandbox()as p:
            record_case(p,author(p,settings,False),settings,dest)
