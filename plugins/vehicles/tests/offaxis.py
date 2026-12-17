"""Conservation and energy bounds at simultaneous and sequential handoffs.

No exports. Run with an installed SDK and the same environment as assembly.py.
One deterministic stream of inputs is used for all caller-selected seeds.
"""
from copy import deepcopy
from pathlib import Path
import argparse,json,math,random
from separation import HERE,ROOT,add,sub,scale,cross,rotate,resolve,with_libraries
from dynamics import guestbuild,install

FIELDS=['id','translation','rotation','velocity','angularVelocity','enabled',
        'mass','inertia','worldCenterOfMass','centerOfMass']
IDENTITY=[0.,0.,0.,1.]
def product(q,r):
    a,b=q[:3],r[:3]
    return add(add(scale(a,r[3]),scale(b,q[3])),cross(a,b))+[q[3]*r[3]-dot(a,b)]
def dot(a,b):return sum(i*j for i,j in zip(a,b))
def norm(a):return math.sqrt(dot(a,a))

def spin(b):
    q=product(b['rotation'],b.get("inertiaOrientation") or IDENTITY)
    local=rotate([-q[0],-q[1],-q[2],q[3]],b['angularVelocity'])
    return rotate(q,[i*w for i,w in zip(b['inertia'],local)])

def totals(states):
    linear,angular=[0.,0.,0.],[0.,0.,0.]
    energy=0.
    for b in states.values():
        if not b["enabled"]:continue
        p=scale(b["velocity"],b["mass"])
        h=spin(b)
        linear=add(linear,p)
        angular=add(angular,add(h,cross(b["worldCenterOfMass"],p)))
        energy+=.5*(dot(p,b["velocity"])+dot(h,b["angularVelocity"]))
    return linear,angular,energy

def measure(before,after,rig,names):
    parent=before["tug"]
    p0,l0,e0=totals(before)
    p1,l1,e1=totals(after)
    differences=[]
    for part in rig['freeBodies']:
        if part['name'] not in names:continue
        child=after[part['id']]
        assert not before[part['id']]['enabled'] and child['enabled']
        w=parent['angularVelocity']
        arm=rotate(parent['rotation'],sub(part['at'],parent['centerOfMass']))
        vel=add(parent['velocity'],cross(w,arm))
        start=dict(child,angularVelocity=w,rotation=product(parent['rotation'],part['rotation']))
        differences.append([math.dist(vel,child['velocity']),math.dist(spin(start),spin(child))])
    assert len(differences)==len(names)
    rot=.5*dot(spin(parent),parent['angularVelocity'])
    delta=e1-e0
    return dict(linear=math.dist(p0,p1),angular=math.dist(l0,l1),kineticChange=delta,spinJ=rot,
            mountVelocityError=max(d[0]for d in differences),departingSpinError=max(d[1]for d in differences))

def prepare(p,case):
    install(p)
    rig=resolve(p,case["recipe"],"build-assembly")
    assert rig["ok"],rig
    if case.get("mismatch"):
        # Keep the collision shape and mass fixed. The wrong positive principal
        # moments must abort the transfer even though the body itself is valid.
        child=rig["freeBodies"][0]["body"]
        child["inertia"]=[v*2 for v in child["inertia"]]
    bindings=dict(rig=rig["actor"],schedule=case["schedule"],powered=case["powered"])
    game="".join("const "+key+"="+json.dumps(row)+"\n"for key,row in bindings.items())
    game+=(ROOT/"recipes/controller.psy").read_text()+(HERE/"offaxis.game.psy").read_text()
    if case.get("gain"):
        # A tiny added speed can sit inside a per-component pose tolerance,
        # yet do measurable work on a heavy module. Probe the energy veto
        # independently of the velocity and tensor checks.
        assert game.count("if(drop.accepted){")==1
        game=game.replace("if(drop.accepted){","if(drop.accepted){drop.actors.free0.velocity[0]+=.00030;")
    params=dict(modules={},rig=rig,pose=case["pose"],gameplay=game)
    source=with_libraries(HERE/"offaxis.psy")
    rev=p.call("script.run",source=source,input=params,requestKey="build-scene")["result"]["revision"]
    run=p.call("run.start",revision=rev,seat=0,requestKey="start")["run"]
    return run,rig

def evaluate(p,case):
    run,rig=prepare(p,case)
    def inspect():
        fields=FIELDS+["inertiaOrientation"]
        rows=p.call("play.actors",run=run,fields=fields)["rows"]
        return {row["id"]:row for row in rows if row["id"]=='tug'or row["id"].startswith('free')}
    def advance(start,end,label):
        r=p.call("run.step",run=run,expectedTick=start,ticks=end-start,requestKey=label)
        assert r["tick"]==end,(start,end,r.get("error"))
        return r["digest"]
    samples=[]
    save=None
    tick=0
    for index,entry in enumerate(case["schedule"]):
        t=entry["tick"]
        advance(tick,t-1,"coast-"+str(index))
        if save is None:
            save=p.call("run.snapshot",run=run,expectedTick=t-1,requestKey="save")["snapshot"]
        before=inspect()
        if case.get("mismatch") or case.get("gain"):
            err=p.call("run.step",run=run,expectedTick=t-1,ticks=1,requestKey="excess")
            code="status 49" if case.get("gain") else "status 46"
            assert code in str(err.get("error")) and err["tick"]==t-1,err.get("error")
            assert inspect()==before
            return dict(refused=True,tick=t-1,error=err["error"])
        advance(t-1,t,"release-"+str(index))
        after=inspect()
        score=measure(before,after,rig,entry["keys"])
        assert score['linear']<.01 and score['angular']<.03,score
        assert score['mountVelocityError']<.00001 and score['departingSpinError']<.0001,score
        assert abs(score['kineticChange'])<=.001*score['spinJ']+.01,score
        samples.append(dict(tick=t,released=entry['keys'],**score))
        tick=t
    final=advance(tick,tick+2,"verify")
    state=p.call("play.inspect",run=run)["state"]
    occupied=sum(1<<rig["actor"]["bindings"][part["name"]]["index"] for part in rig["freeBodies"])
    assert len(state["balances"])==len(samples)
    for report,measurement in zip(state["balances"],samples):
        before,after,delta,limit=report["energy"]
        assert report["tick"]==measurement["tick"]
        assert 0<=before and 0<=after and abs(delta)<=limit
        assert math.isclose(before,measurement["spinJ"],rel_tol=2.e-5,abs_tol=1.e-4)
        assert math.isclose(limit,1.e-4+.001*before,rel_tol=1.e-6)
    assert state["mask"]&occupied==0 and abs(state["load"])<1e-5,state
    assert state["sequence"]==state["duplicates"]==state["releases"]==len(rig["freeBodies"]),state
    assert inspect()["tug"]["mass"]==case["recipe"]["mass"]
    p.call("run.restore",run=run,expectedTick=tick+2,snapshot=save,requestKey="restore")
    assert advance(case["schedule"][0]["tick"]-1,tick+2,"repeat")==final
    return dict(samples=samples,final=final,state=state,offDiagonal=rig['preview']['offDiagonal'])

def randomized(seed,n,mode="together"):
    rng=random.Random(seed)
    u=rng.uniform
    def orientation():
        raw=[u(-1,1) for _ in range(4)]
        return scale(raw,1/norm(raw))
    pose=dict(origin=[u(-1,1)for _ in range(3)],rotation=orientation(),spin=[u(-.8,.8)for _ in range(3)],
              velocity=[u(-1,1)for _ in range(3)])
    parts={}
    for i,(x,z)in enumerate([(1.8,0),(-1.8,0),(0,2.6),(0,-2.6)][:n]):
        parts['pod'+str(i)]=dict(type='thruster',at=[x+u(-.23,.23),u(-.35,.35),z+u(-.23,.23)],
                 mass=rng.randint(5,25),rotation=orientation(),solid=[.23,.26,.38],release='free'+str(i),
                 maxForceN=500,rise=0)
    recipe=dict(body='tug',mass=900,halfExtents=[.72,.45,1.4],gravityScale=0,aero=[0,0],parts=parts)
    keys=list(parts)
    if mode=='reverse':keys.reverse()
    if mode=='phased':
        schedule=[dict(tick=4+4*i,keys=[key])for i,key in enumerate(keys)]
    else:schedule=[dict(tick=4,keys=keys)]
    return dict(recipe=recipe,schedule=schedule,powered=True,pose=pose)

def extreme():
    case=randomized(88,1)
    case["recipe"].update(mass=500,halfExtents=[.2,.2,.2])
    case["recipe"]["parts"]["pod0"].update(mass=500,at=[1.8,1.8,0],rotation=IDENTITY)
    case["pose"].update(spin=[1.,1.,0.],rotation=IDENTITY)
    case.update(powered=False)
    return case

def far_origin():
    # Compare velocities for identical passive drops at widely separated
    # origins. Absolute world angular momentum is poorly conditioned there
    # because it contains a large X cross P term at 32-bit pose precision.
    def velocities(pos):
        case=randomized(5971,4)
        case["powered"]=False
        case["pose"]["origin"]=pos
        with guestbuild.sandbox()as p:
            run,rig=prepare(p,case)
            before=case["schedule"][0]["tick"]-1
            def collect(t,n):
                result=p.call("run.step",run=run,expectedTick=t,ticks=n,requestKey="flight-"+str(n))
                assert result["tick"]==t+n,result.get("error")
                fields=FIELDS+["inertiaOrientation"]
                rows=p.call("play.actors",run=run,fields=fields)["rows"]
                return {row["id"]:row for row in rows if row["id"]=="tug" or row["id"].startswith("free")}
            entry=collect(0,before)
            exit=collect(before,1)
            score=measure(entry,exit,rig,case["schedule"][0]["keys"])
            assert score["mountVelocityError"]<1.e-5,score
            assert score["linear"]<.01 and abs(score["kineticChange"])<.001*score["spinJ"]+.01
            return {k:v["velocity"]for k,v in exit.items()},score
    first,a=velocities([0,0,0])
    distant=[1907.125,8.5,-1920.25]
    other,b=velocities(distant)
    delta=max(math.dist(v,other[k])for k,v in first.items())
    assert delta<1.e-5,delta
    return dict(origin=distant,near=a,far=b,velocityDiscrepancy=delta)

def verify(output,count):
    gain=randomized(811,1)
    gain.update(powered=False,gain=True)
    gain["pose"].update(velocity=[20.,0.,0.],spin=[0.,0.,0.],rotation=IDENTITY)
    gain["recipe"]["parts"]["pod0"].update(mass=20000)
    cases=[("limit",extreme()),("invalid-frame",dict(randomized(3,1),mismatch=True)),("energy-veto",gain)]
    # Include tilted, asymmetric chassis in addition to the offset modules.
    for i in range(12):
        control=randomized(1782+i,1+i%4,"phased"if i%2 else "together")
        frame=control["recipe"]["parts"]["pod0"]["rotation"]
        control["recipe"].update(centerOfMass=[.08,-.11,.18],inertia=[340.,612.,725.],inertiaOrientation=frame)
        cases.append(("principal-"+str(i),control))
    for mode in ("together","reverse","phased"):
        cases.append((mode,randomized(412,4,mode)))
    for i in range(count):
        mode=("together","phased","reverse")[i%3]
        cases.append(("seed-"+str(i),randomized(1907+i,i%4+1,mode)))
    data=dict(oriented=True,rows={},far=far_origin())
    for name,case in cases:
        with guestbuild.sandbox()as p:
            try:result=evaluate(p,case)
            except Exception:
                print("FAILED",name,case,flush=True)
                raise
            lock=p.call('plugin.package.list')['lock']['vehicles']['sha256']
            assert data.setdefault('lock',lock)==lock
            data["rows"][name]=result
            guestbuild.write(output,data)
            print(name,[(round(m["linear"],6),round(m["angular"],6),round(m["kineticChange"],4))
                    for m in result.get("samples",[])],flush=True)
    assert all(data["rows"][name]["refused"]for name in ("invalid-frame","energy-veto"))
    # User command order can differ, but physical results must remain invariant.
    for a,b in zip(data['rows']['together']['samples'],data['rows']['reverse']['samples']):
        for key in ('linear','angular','mountVelocityError','departingSpinError','kineticChange'):
            assert abs(a[key]-b[key])<1e-6,(key,a,b)
    samples=[x for r in data['rows'].values()for x in r.get('samples',[])]
    data['summary']=dict(steps=len(samples),released=sum(len(m['released'])for m in samples),
        maxFraction=max(abs(m['kineticChange'])/max(1e-6,m['spinJ'])for m in samples),
        maxAbs={k:max(abs(m[k])for m in samples)for k in ('linear','angular','mountVelocityError','departingSpinError','kineticChange')})
    guestbuild.write(output,data)
    print(data['summary'])

if __name__=='__main__':
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("output",type=Path)
    args.add_argument("--count",default=64,type=int)
    options=args.parse_args()
    verify(options.output,options.count)
