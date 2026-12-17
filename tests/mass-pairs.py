"""Ten inertial frames for simultaneous rigid separation using public PS.

The only simulation inputs are primitive bodies and a one-shot actor edit.
Principal axes are computed offline by an independent Jacobi decomposition.
"""
import json
import math
import os
import runpy
from pathlib import Path
from engine_fixture import fixture


math3 = runpy.run_path(str(Path(__file__).with_name("mass-frames.py")))
add, scale, cross, rotate, momentum = [math3[k] for k in ("add","scale","cross","rotate","momentum")]


def axis(direction,angle):
    k=math.sin(angle/2)/math.hypot(*direction)
    return scale(direction,k)+[math.cos(angle/2)]


def mul(a,b):
    xyz=add(add(scale(a[:3],b[3]),scale(b[:3],a[3])),cross(a,b))
    return xyz+[a[3]*b[3]-sum(a[i]*b[i] for i in range(3))]


def dot(a,b):
    return sum(x*y for x,y in zip(a,b))


def frame(q):
    return [rotate(q,v) for v in ([1,0,0],[0,1,0],[0,0,1])]


def cuboid(mass,half):
    return [mass*(dot(half,half)-s*s)/3 for s in half]


def action(q,principal,v):
    out=[0.]*3
    for e,i in zip(frame(q),principal):
        out=add(out,scale(e,i*dot(e,v)))
    return out


def diagonalize(apply):
    q=[0.,0.,0.,1.]
    for _ in range(32):
        basis=frame(q)
        t=[[dot(apply(e),d) for d in basis] for e in basis]
        i,j=max([(0,1),(0,2),(1,2)],key=lambda ij:abs(t[ij[0]][ij[1]]))
        if abs(t[i][j])<1e-9:
            return [t[k][k] for k in range(3)],q
        angle=.5*math.atan2(2*t[i][j],t[i][i]-t[j][j])
        q=mul(q,axis(cross([int(i==a) for a in range(3)],[int(j==a) for a in range(3)]),angle))
        q=scale(q,1/math.hypot(*q))
    raise AssertionError("inertia matrix did not converge")


def examples():
    # Offset, rotation, spin and optional parent center in body coordinates.
    straight=axis([0,1,0],0)
    skew=axis([1,2,-3],.71)
    spin=[.22,.45,-.57]
    return [
        ([1.7,0,0],straight,spin),
        ([1.7,.55,0],straight,spin),
        ([-1.7,.55,0],straight,spin),
        ([1.7,0,0],skew,spin),
        ([1.7,.55,.46],skew,spin),
        ([-1.7,.32,.46],skew,spin),
        ([1.7,.55,.46],skew,spin,[.21,-.12,.33]),
        ([1.7,.55,.46],skew,[-1.1,.58,.75]),
        ([1.7,0,0],axis([1,2,-3],-.71),spin),
        ([1.7,0,0],axis([1,0,0],math.pi/2),spin)
    ]


def pair(k,offset,q,spin,center=None):
    center=center or [0.,0.,0.]
    ma,mb=900.,100.
    a,b=[.72,.45,1.4],[.29,.29,.775]
    ia,ib=cuboid(ma,a),cuboid(mb,b)
    delta=add(offset,scale(center,-1))
    pivot=add(center,scale(delta,mb/(ma+mb)))

    def combined(v):
        # Parallel-axis correction about the shared center of mass.
        orbital=scale(cross(delta,cross(v,delta)),ma*mb/(ma+mb))
        own=[i*x for i,x in zip(ia,v)]
        return add(add(own,action(q,ib,v)),orbital)

    moments,axes=diagonalize(combined)
    for v in frame([0,0,0,1]):
        assert math.dist(combined(v),action(axes,moments,v))<1e-7
    common=dict(kind="dynamic",mask=0,terrain=False,gravityScale=0,canSleep=False)
    parent=dict(**common,mass=ma+mb,inertia=moments,inertiaOrientation=axes,
                centerOfMass=pivot,shape=dict(type="box",halfExtents=a),
                angularVelocity=spin,velocity=[1.,-.2,.5])
    other=dict(**common,mass=mb,inertia=ib,enabled=False,shape=dict(type="box",halfExtents=b))
    base=dict(mass=ma,inertia=ia,centerOfMass=center)
    row=dict(a=f"p{k}",b=f"q{k}",offset=offset,q=q,remainder=base)
    return row, [dict(op="create",id=key,at=[0,0,0],components=dict(Body=body,Driver={}))
                 for key,body in [(row["a"],parent),(row["b"],other)]]

STEP="""
function add(a,b){return [a[0]+b[0],a[1]+b[1],a[2]+b[2]]}
function scale(v,k){return [k*v[0],k*v[1],k*v[2]]}
function cross(a,b){return [a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]}
function mul(a,b){
  const p=add(add(scale(a,b[3]),scale(b,a[3])),cross(a,b))
  return [p[0],p[1],p[2],a[3]*b[3]-a[0]*b[0]-a[1]*b[1]-a[2]*b[2]]
}
function rotate(q,v){
  const t=scale(cross(q,v),2)
  return add(add(v,scale(t,q[3])),cross(q,t))
}
return {step(f){
  if(f.tick!==61)return
  const actors={}
  for(const spec of pairs){
    const body=f.actors[spec.a]
    const translation=add(body.translation,rotate(body.rotation,spec.offset))
    const arm=add(translation,scale(body.worldCenterOfMass,-1))
    const velocity=add(body.velocity,cross(body.angularVelocity,arm))
    actors[spec.a]={massProperties:spec.remainder}
    actors[spec.b]={enabled:true,translation,velocity,
      angularVelocity:body.angularVelocity,rotation:mul(body.rotation,spec.q)}
  }
  return {actors}
}}
"""


def energy(row):
    p,l=momentum(row)
    spin=add(l,scale(cross(row["worldCenterOfMass"],p),-1))
    return .5*(dot(row["velocity"],p)+dot(row["angularVelocity"],spin))


def trial(p, diagonal_only=False, browser=False):
    rows=[]
    ops=[dict(op="terrain.configure",value=dict(form="void",water="dry"))]
    for k,spec in enumerate(examples()):
        row,commands=pair(k,*spec)
        if diagonal_only:
            # An independent control discards only the products of inertia.
            # It also runs on hosts that predate the mass-frame fields.
            b=commands[0]["components"]["Body"]
            q=b.pop("inertiaOrientation")
            b["inertia"]=[dot(e,action(q,b["inertia"],e)) for e in frame([0,0,0,1])]
        rows.append(row)
        ops.extend(commands)
    source="const pairs="+json.dumps(rows,separators=(",",":"))+"\n"+STEP
    ops.append(dict(op="script.set",id="game",source=source))
    rev=p.call("scene.patch",base=p.call("session.attach")["revision"],ops=ops,requestKey="pairs")["revision"]
    run=p.call("run.start",revision=rev,requestKey="run")["run"]
    def advance(start,end,key):
        result=p.call("run.step",run=run,expectedTick=start,ticks=end-start,requestKey=key)
        assert result["tick"]==end and not result.get("error"),result
        return result["digest"]
    def bodies():
        selected={}
        for item in p.call("play.actors",run=run,limit=32)["rows"]:
            if diagonal_only:
                item.setdefault("inertiaOrientation",[0,0,0,1])
            selected[item["id"]]=item
        return selected
    marks={60:advance(0,60,"drift")}
    saved=p.call("run.snapshot",run=run,expectedTick=60,requestKey="checkpoint")["snapshot"]
    before=bodies()
    marks[61]=advance(60,61,"divide")
    after=bodies()
    errors=[]
    for row in rows:
        a=before[row["a"]]
        b,c=after[row["a"]],after[row["b"]]
        assert c["enabled"] and not before[row["b"]]["enabled"]
        p0,l0=momentum(a)
        p1,l1=momentum(b)
        p2,l2=momentum(c)
        linear=math.dist(p0,add(p1,p2))
        angular=math.dist(l0,add(l1,l2))
        relative=(energy(b)+energy(c))/energy(a)-1
        errors.append(dict(linear=linear,angular=angular,energyFraction=relative))
        assert linear<.01,errors
        if not diagonal_only:
            assert angular<.03 and abs(relative)<.0001,errors
    if diagonal_only:
        assert sum(v["angular"]>.03 for v in errors)==8,errors
    marks[68]=advance(61,68,"coast")
    p.call("run.restore",run=run,snapshot=saved,expectedTick=68,requestKey="restore")
    assert advance(60,68,"replay")==marks[68]
    result=dict(digest=marks[68],restore=True,diagonalControl=diagonal_only,pairs=errors)
    if p.client:
        p.export(rev)
        source=p.temp/"run.json"
        source.write_text(json.dumps(p.call("run.recording",run=run)["recording"]))
        web=json.loads(p.node("navigation_sdk.mjs",p.base,source,json.dumps(marks)))
        assert web["digest"]==marks[68]
        result.update(build=p.build,wasm=web)
        if browser:
            result["browser"]=json.loads(p.node("mass-browser.mjs",p.base,source,json.dumps(marks)))
    return result


if __name__=="__main__":
    with fixture("mass-pairs") as (project,browser):
        print(json.dumps(trial(project,os.getenv("MASS_DIAGONAL_CONTROL")=="1",browser),indent=2))
