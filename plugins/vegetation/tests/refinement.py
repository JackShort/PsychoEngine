"""High-detail oak qualification using only public cooked geometry and authoring APIs."""
import math
import json
from copy import deepcopy
from authoring.workshop import digest, save

def rows(p,actor,table,piece,clip,seconds,initial=False):
    args=dict(id=actor,table=table,piece=piece,clip=clip,seconds=seconds,looping=False,limit=4096)
    output=[]
    while True:
        q=p.call('models.pose',**args)
        output.extend(q['rows'])
        if not q['truncated'] or (initial and len(output)>=90):return output
        args['cursor']=q['cursor']

def plane_probe(tris):
    # Cast in +X through the triangle's projected YZ interval. Count
    # intersections beyond the sample after coalescing shared edges.
    entries=[]
    for t in tris:
        (a,b,c)=t['positions']
        x,y,z=a
        u,v,w=[b[i]-a[i] for i in range(3)]
        r,s,t=[c[i]-a[i] for i in range(3)]
        den=v*t-w*s
        if abs(den)<1e-9:continue
        entries.append((min(y,b[1],c[1]),max(y,b[1],c[1]),x,y,z,u,v,w,r,s,t,1/den))
    def evaluate(point):
        a,b,c=point
        hits=[]
        for lo,hi,x,y,z,u,v,w,r,s,t,inv in entries:
            if not lo<=b<=hi:continue
            m=((b-y)*t-(c-z)*s)*inv
            if not 0<=m<=1:continue
            n=((c-z)*v-(b-y)*w)*inv
            if n>=0 and m+n<=1:
                hits.append(x+m*u+n*r-a)
        pos={round(h,6) for h in hits if h>0}
        return len(pos)%2==1,min(abs(h) for h in hits) if hits else 0
    return evaluate
def probe(p,m,clip,seconds):
    actor=m['refs']['wood']['id']
    trunk=rows(p,actor,'triangles',0,clip,seconds)
    contains=plane_probe(trunk)
    maximum=0
    outside=[]
    comparisons=0
    collarCount=0
    nearest=1e9
    pieces=rows(p,actor,'pieces',0,clip,seconds)
    # This fixture has one stem and a pinned root piece. Each collared
    # branch begins with six 14-sided rings, with a duplicated seam. The
    # lowest bark V in each column belongs to its buried heel. Fail on
    # layout drift rather than skipping an attachment.
    for item in pieces[2:]:
        i=item['index']
        v=rows(p,actor,'vertices',i,clip,seconds,True)
        if min(z['uv'][1] for z in v)>-.06701:continue
        cols={}
        for a in v[:90]:
            u,w=a['uv']
            if u not in cols or cols[u]['uv'][1]>w:cols[u]=a
        assert len(cols)==15, (i,len(cols))
        a=[cols[u]['position'] for u in sorted(cols)]
        assert math.dist(a[0],a[-1])<=.001,i
        collarCount+=1
        for k,(q,d) in enumerate(zip(a,a[1:])):
            for f in (0,.5):
                x=[(1-f)*u+f*v for u,v in zip(q,d)]
                interior,gap=contains(x);comparisons+=1
                if not interior:
                    outside.append([i,k,f,round(gap,5)])
                nearest=min(nearest,gap)
                maximum=max(maximum,gap if not interior else 0)
    assert comparisons>0 and collarCount==m['stats']['collars']
    assert not outside, (clip,seconds,outside[:4])
    assert all(x["area"]>0 and math.isfinite(x["area"]) for x in trunk)
    return dict(clip=clip,seconds=seconds,degenerate=sum(x['area']==0 for x in trunk),
             total=len(trunk),collarCount=collarCount,comparisons=comparisons,
             misses=len(outside),worst=maximum,nearest=nearest,failed=outside[:5])
def root_probe(ws, *, slope, length=None, obstacles=None, premium=True, detail=1):
    code="""
const {book,slope,length,obstacles,premium,detail}=ctx.input
const base=vegetation.species(book,'valley-oak')
const recipe=length?{...base,roots:{...base.roots,lengthM:length}}:base
const tree=vegetation.generate(recipe,{age:1,variant:0,slope,obstacles,premium,detail})
const wood=tree.parts.wood.geometry.parts
const surface=wood[1]
const level=p=>p[1]-p[0]*slope[0]-p[2]*slope[1]
const stats=tree.stats
const follow=stats.buttresses??0
let contact=null
if(follow){
 const edge=surface.positions.slice(-73).map(level)
 const ring=surface.positions.slice(0,73).map(level)
 contact={low:Math.min(...edge),high:Math.max(...edge),neck:Math.min(...ring),samples:edge.length}
}
const finite=wood.every(m=>m.positions.every(p=>p.every(x=>Number.isFinite(x))))
const margin=wood[0].positions.slice(0,detail<.75?9:premium&&!obstacles.length?25:19).map(level)
return {stats,contact,finite,stemHigh:Math.max(...margin),stemLow:Math.min(...margin),skeleton:tree.skeleton,colliders:tree.colliders,joints:tree.joints,anchors:tree.anchors}
"""
    result=ws.run(code,dict(book=ws.book,slope=slope,length=length,
                            obstacles=obstacles or [],premium=premium,detail=detail),background=True)
    result["canopy"]=digest([[x for x in result["skeleton"] if x["order"]>=0]]+
                         [result[k] for k in ("colliders","joints","anchors")])
    result["topology"]=digest([result.pop(k) for k in ("skeleton","colliders","joints","anchors")])
    assert result["finite"] and result["stats"]["maxRootError"]<1e-4
    return result

def qualify(ws,rows):
    chosen=next(x for x in rows if x["age"]==1 and x["variant"]==0)
    m=json.loads((ws.folder/"models"/(chosen["id"]+".json")).read_text())
    start=ws.base
    assert ws.prepared(m,revision=m["revision"])==m
    assert ws.prepared(m,revision=start)==m
    stale=deepcopy(m)
    stale["refs"]["wood"]["digest"]="0"*64
    try:
        ws.prepared(stale,revision=start)
        raise AssertionError("stale digest accepted")
    except ValueError as e:
        assert "vegetation.stale_asset" in str(e)
    checks=dict(revision=start,prepared=m["revision"],staleRejected=True,
                model=m["name"],wood=m["refs"]["wood"]["digest"],wind=[])
    for clip,t in [('gust-x',.5),('gust-x',0),('gust-x',1),('gust-z',0),('gust-z',1),
                   ('breeze',0),('breeze',.5),('breeze',1),('breeze',1.5),('breeze',2),
                   ('breeze',2.5),('breeze',3),('breeze',3.5)]:
        checks["wind"].append(probe(ws.client,m,clip,t))
    save(ws.folder/'wood.json',checks)
    grade=[.18,-.11]
    clear=root_probe(ws,slope=grade)
    plain=root_probe(ws,slope=grade,premium=False)
    assert clear["contact"]["high"]<0<clear["contact"]["neck"]
    assert clear["stats"]["buttresses"]==8 and clear["stats"]["collars"]==12
    assert plain["contact"] is None and "collars" not in plain["stats"]
    # The exposed root centrelines follow the slope. Only the canopy
    # and wind structure are expected to match the flat reference.
    assert plain["topology"]==clear["topology"]
    assert clear["canopy"]==digest([[x for x in m["skeleton"] if x["order"]>=0]]+
                                    [m[k] for k in ("colliders","joints","anchors")])
    limited=root_probe(ws,slope=grade,length=1)
    assert limited["contact"] is None and limited["stats"]["roots"]==8
    box=[dict(min=[2.35,.16,-5],max=[6,11,5])]
    guarded=root_probe(ws,slope=grade,obstacles=box)
    base=root_probe(ws,slope=grade,obstacles=box,premium=False)
    low=root_probe(ws,slope=grade,premium=False,detail=.41)
    short_plain=root_probe(ws,slope=grade,premium=False,length=1)
    assert low["contact"] is None and short_plain["contact"] is None
    assert short_plain["topology"]==limited["topology"]
    assert low["stats"]["vertices"]<plain["stats"]["vertices"]
    assert guarded["topology"]==base["topology"] and guarded["stats"]==base["stats"]
    assert all(row["stemHigh"]<0 for row in (guarded,limited,clear,plain,base,low,short_plain))
    assert guarded["contact"] is None and "collars" not in guarded["stats"]
    try:
        ws.generate("valley-oak",dry_run=True,obstacles=[dict(min=[-10,-3,-10],max=[10,9,10])])
        raise AssertionError("blocked trunk accepted")
    except RuntimeError as e:
        assert 'vegetation.blocked_trunk' in str(e),str(e)[:400]
    assert ws.client.call("session.attach")["revision"]==start
    checks.update(slope=grade,regular=plain,premium=clear,shortRoots=limited,
                  obstacles=guarded,defaultObstacles=base,lowDetail=low,defaultShort=short_plain,blockedTrunk=True,revisionPreserved=True)
    save(ws.folder/'wood.json',checks)
    print("Oak contact checks",sum(x["comparisons"] for x in checks["wind"]),flush=True)
