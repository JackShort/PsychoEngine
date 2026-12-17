"""Compile a prepared asset into public physics slots and typed plugin records."""
from collections import deque
import math
import itertools

from recipe import verified, compound
from solid import ZERO, bounds, check, cross, dot, mean, plus, scale, sub, tag, vec

N,B,P=32,96,64
IDENTITY=(0.,0.,0.,1.)


def rotate(q,v):
    t=scale(cross(q,v),2)
    return plus(v,plus(scale(t,q[3]),cross(q,t)))


def compose(a,b):
    return (*plus(plus(scale(b,a[3]),scale(a,b[3])),cross(a,b)),a[3]*b[3]-dot(a,b))


def quaternion(m):
    """Proper rotation carrying body axes into the collection frame."""
    t=m[0][0]+m[1][1]+m[2][2]
    if t>0:
        f=.5/math.sqrt(1+t)
        q=[(m[2][1]-m[1][2])*f,(m[0][2]-m[2][0])*f,(m[1][0]-m[0][1])*f,.25/f]
    else:
        i=max(range(3),key=lambda i:m[i][i])
        j,k=(i+1)%3,(i+2)%3
        f=.5/math.sqrt(1+m[i][i]-m[j][j]-m[k][k])
        q=[0.,0.,0.,(m[k][j]-m[j][k])*f]
        q[i]=.25/f
        q[j]=(m[j][i]+m[i][j])*f
        q[k]=(m[k][i]+m[i][k])*f
    return tuple(x/math.hypot(*q) for x in q)


def pad(items,n,empty):
    x=list(items)
    check(len(x)<=n,"runtime.capacity",len(x),"Typed array capacity exceeded",capacity=n)
    return x+[empty]*(n-len(x))
def maskbits(mask):
    while mask:
        bit=mask&-mask
        yield bit
        mask^=bit


def labels(keys,mask):
    return [name for i,name in enumerate(keys) if mask&(1<<i)]


def adjacency(keys,edges):
    graph={1<<i:0 for i in range(len(keys))}
    for edge in edges:
        a,b=maskbits(edge)
        graph[a]|=b
        graph[b]|=a
    return graph


def neighbours(graph,mask):
    adjacent=0
    for bit in maskbits(mask):
        adjacent|=graph[bit]
    return adjacent&~mask


def components(graph):
    unseen=sum(graph)
    while unseen:
        part=unseen&-unseen
        while True:
            future=part|neighbours(graph,part)
            if future==part:
                break
            part=future
        yield part
        unseen&=~part


def expand(graph,required,limit):
    """Connected subsets in a compact deterministic pool. Never enumerate 2**N."""
    pool=set(required)
    edges=deque(sorted(graph))
    seen=set(edges)
    while edges:
        mask=edges.popleft()
        if mask not in pool and len(pool)>=limit:
            return sorted(pool),False
        pool.add(mask)
        for bit in maskbits(neighbours(graph,mask)):
            candidate=mask|bit
            if candidate not in seen:
                edges.append(candidate)
                seen.add(candidate)
    return sorted(pool),True


def proxy(asset,names,dynamic):
    parts=[asset["parts"][x] for x in names]
    totals=compound([part["physics"] for part in parts])
    centre=totals["centre"]
    check(.001<=totals["mass"]<=1e6,"runtime.mass",names,
          "Pooled mass outside the engine's dynamic range",mass=totals["mass"])
    if dynamic:
        q=quaternion(totals["axes"])
        inverse=(*scale(q,-1),q[3])
        def vertices():
            for piece in parts:
                p=piece["physics"]["pivot"]
                for row in piece["mesh"]["vertices"]:
                    yield rotate(inverse,sub(plus(p,row["position"]),centre))
        lo,hi=bounds(vertices())
        offset=mean([lo,hi])
        origin=plus(centre,rotate(q,offset))
        inertia=totals["principal"]
        centre_of_mass=scale(offset,-1)
    else:
        q=IDENTITY
        lo,hi=totals["bounds"]
        origin=mean([lo,hi])
        inertia=None
        centre_of_mass=ZERO
    dims=scale(sub(hi,lo),.5)
    check(min(dims)>=.001 and max(dims)<=1000,"runtime.dimensions",names,
          "Box half extent outside [0.001,1000] m",half=dims)
    return dict(parts=names,pivot=origin,rotation=q,centre=centre,
                centerOfMass=centre_of_mass,half=dims,mass=totals["mass"],inertia=inertia,
                excessRatio=8*math.prod(dims)/totals["volume"]-1)


def binding(asset,*,target=None,rest=ZERO,rotation=IDENTITY,velocity=ZERO,spin=ZERO,
            free=False,pool=None,pool_limit=P,active=None,rate=None,layer=16,mask=4294967295,
            impulse_scale=0.,impact_radius=0.,impact_floor=0.,body=None,effects=None,holder_ids=None,release_ids=None,
            collision="bounds",shape_call=None,motion="snapshot"):
    verified(asset)
    check(collision in ("bounds","convex","compound"),"runtime.collision","collision",
          "Use bounds, convex or compound for a library collider")
    check(motion in ("snapshot","query"),"runtime.motion","motion","Use snapshot or query")
    if body is not None:
        switches={"terrain","canSleep","ccd","lockRotation"}
        limits={"gravityScale":(-100,100),"linearDamping":(0,1000),
                "angularDamping":(0,1000),"buoyancy":(0,100)}
        check(isinstance(body,dict) and set(body)<=switches|limits.keys(),
              "runtime.body","body","Only physics policy overrides allowed")
        for key,value in body.items():
            if key in switches:
                check(type(value)==bool,"runtime.body",key,"Expected a boolean")
            else:
                lo,hi=limits[key]
                check(type(value) in (float,int) and lo<=value<=hi,"runtime.body",key,
                      "Outside the physics policy range",minimum=lo,maximum=hi)
    exact=collision!="bounds"
    fits={}
    if exact:
        from colliders import fitted,assembly
        check(callable(shape_call),"runtime.fitter","collision",
              "Pass shape_call=project.call for the SDK convex fitter")
    target=target or asset["id"]
    revision=int(asset["hash"][:8],16) or 1
    parts=asset["parts"]
    keys=sorted(k for k,p in parts.items() if p["mode"]!="cosmetic")
    bonds=sorted(asset["bonds"],key=lambda b:b["key"])
    n=len(keys)
    check(0<n<=N,"runtime.pieces",target,"A live collection needs 1–32 physical pieces")
    check(len(bonds)<=B,"runtime.links",target,"A live collection permits 96 structural joins")
    flags={k:1<<i for i,k in enumerate(keys)}
    groups={**flags}
    for group in [*asset["clusters"].values(),*asset["groups"].values()]:
        groups[group["id"]]=sum(flags[k] for k in group["leaves"] if k in flags)
    pins=0
    supports=set()
    for entry in asset["anchors"].values():
        supports.add(entry["target"])
        pins|=sum(flags[k] for k in entry["leaves"])
    check(len(supports)<=1 and not(free and pins),"runtime.support",target,
          "Each rigid collection has at most one support frame, free collections have none")
    support=next(iter(supports-{"world"}),None)
    check(support!=target,"runtime.cycle",target,"Collection cannot support itself")
    check(abs(math.hypot(*vec(rotation,4))-1)<1.e-6,"runtime.rotation",target,
          "Expected a unit quaternion")
    edges=[flags[b["first"]]|flags[b["second"]] for b in bonds]
    graph=adjacency(keys,edges)
    initial=list(components(graph))
    static=sum(m for m in initial if m&pins)
    moving=set(m for m in initial if not m&pins)
    check(type(pool_limit) is int and 1<=pool_limit<=P and len(moving)<=pool_limit,
          "runtime.pool",target,"Initial group count exceeds physical slots")
    if pool is None:
        slots,complete=expand(graph,moving,pool_limit)
    else:
        def bitset(names):
            v=0
            for k in names:
                check(k in groups,"runtime.pool",k,"Unknown member in requested pool")
                v|=groups[k]
            check(v!=0,"runtime.pool",names,"Empty physical body")
            return v
        slots=sorted({bitset(keys) for keys in pool}|moving)
        check(len(slots)<=pool_limit,"runtime.pool",target,"Supplied pool exceeds slot budget")
        complete=False
    active=min(N,asset["budgets"]["activeBodies"]) if active is None else active
    rate=min(B,asset["budgets"]["releasesPerTick"]) if rate is None else rate
    check(len(moving)<=active<=N,"runtime.active",target,"Initial count exceeds activation capacity")
    check(1<=rate<=B,"runtime.rate",rate,"Choose 1–96 changes per tick")
    hold=[None if free else (holder_ids or {}).get(k,f"{target}.pin{i}") for i,k in enumerate(keys)]
    pool_ids={m:(release_ids or {}).get(m,f"{target}.piece{m:x}") for m in slots}
    assigned=[x for x in hold if x]+list(pool_ids.values())+[target]
    check(len(set(assigned))==len(assigned),"runtime.duplicate",target,"Actor name collision")
    owners=[hold[i] if static&(1<<i) else pool_ids[next(m for m in moving if m&(1<<i))]
            for i in range(n)]
    game={}
    publication={}
    actors={}
    records={}
    velocity,spin=vec(velocity),vec(spin)
    centre=asset["intact"]["centre"]
    rest=vec(rest)

    def add(actor,members,dynamic):
        names=labels(keys,members)
        if collision=="compound":
            info=assembly(asset,names,dynamic,shape_call,fits)
        elif collision=="convex":
            info=fitted(asset,names,dynamic,shape_call)
        else:
            info=proxy(asset,names,dynamic)
        values=parts[names[0]]["profile"]["values"]
        enabled=actor in owners
        shape=info["shape"] if exact else dict(type="box",halfExtents=info["half"])
        config=dict(kind="dynamic" if dynamic else "kinematic",shape=shape,
                    enabled=enabled,layer=layer,mask=mask,friction=values["friction"],
                    restitution=values["restitution"])
        if dynamic:
            start_velocity=plus(velocity,cross(spin,rotate(rotation,sub(info["centre"],centre))))
            config.update(mass=info["mass"],inertia=info["inertia"],centerOfMass=info["centerOfMass"],
                          velocity=start_velocity,angularVelocity=spin)
            if exact:
                config["inertiaOrientation"]=info["inertiaOrientation"]
            if body:
                config.update(body)
        actors[actor]=dict(body=config,visible=enabled,at=plus(rest,rotate(rotation,info["pivot"])),
                     rotation=compose(rotation,info["rotation"]))
        publication[actor]=info
        game[actor]=dict(members=members,pivot=info["pivot"],rotation=info["rotation"],
                         centre=info["centre"] if dynamic else info["pivot"],dynamic=dynamic)
        records[actor]=dict(Node=dict(owner=target,members=members))

    for i,h in enumerate(hold):
        if h is not None:
            add(h,1<<i,False)
    for m in slots:
        add(pool_ids[m],m,True)
    def values(key,default=0):
        return pad((bond[key] for bond in bonds),B,default)
    positions=[parts[k]["physics"]["proxy"]["centre"] for k in keys]
    radius=[parts[k]["physics"]["proxy"]["halfExtents"] for k in keys]
    config=dict(revision=revision,count=n,bonds=len(bonds),free=free,
        part=pad((parts[k]["key"] for k in keys),N,0),local=pad(positions,N,ZERO),
        material=pad((tag(parts[k]["profile"]["preset"]) for k in keys),N,0),
        hold=pad(hold,N,None),radius=pad(radius,N,ZERO),rest=rest,rotation=rotation,
        support=support,original=pins,active=active,rate=rate,impulseScale=impulse_scale,
        impactRadius=impact_radius,impactFloor=impact_floor,layer=layer,mask=mask)
    if exact and not free:
        config.update(holderFrames=True,holderPivot=pad((game[id]["pivot"] for id in hold),N,ZERO),
                      holderRotation=pad((game[id]["rotation"] for id in hold),N,IDENTITY))
    links=dict(id=values("key"),edge=pad(edges,B,0),centre=values("centre",ZERO),
        material=pad((tag(bond["response"]["preset"]) for bond in bonds),B,0),
        threshold=values("strength"),original=values("strength"),
        retention=values("retention"),brittle=values("brittleness"))
    dispatch=dict(now=pad(owners,N,None),supported=static,pins=pins,goalPins=pins,
        members=pad(slots,P,0),bodies=pad((pool_ids[m] for m in slots),P,None),
        centre=pad((game[pool_ids[m]]["pivot"] for m in slots),P,ZERO),
        orientation=pad((game[pool_ids[m]]["rotation"] for m in slots),P,IDENTITY),
        poolSize=len(slots),load=len(moving))
    records[target]=dict(Collection=config,Links=links,Dispatch=dispatch,Scheduled={},History={},ContactTail={})
    if effects is not False:
        records[target].update(emitter(asset,**(effects or {})))
    controller=dict(target=target,revision=revision,rest=rest,rotation=rotation,
                    support=support,bodies=game,groups=groups,n=n,
                    bonds={bond["id"]:bond["key"] for bond in bonds})
    if motion=="query":controller["motion"]=motion
    return dict(source=asset["hash"],controller=controller,records=records,actors=actors,
                publication=publication,allConnectedSubsets=complete,
                initialOwners=owners,slots=len(slots),keys=keys,anchors=hold)


def probe(binding):
    target=binding["controller"]["target"]
    entities=[dict(id=target,components=binding["records"][target])]
    for k,a in binding["actors"].items():
        entities.append(dict(id=k,at=a["at"],rotation=a["rotation"],body=a["body"],
                           components=binding["records"][k]))
    return entities
STYLES=["chip","shard","splinter","grit","flake","prism"]
PIGMENTS=dict(glass=(.55,.82,.89),metal=(.26,.32,.35),stone=(.68,.54,.39),
        concrete=(.57,.55,.49),wood=(.53,.29,.12),brick=(.52,.17,.06),
        ceramic=(.87,.68,.43),ice=(.57,.81,.91),crystal=(.46,.27,.77))


# Roughness, metallic fraction, transmission tint weight and microtexture.
FINISH=dict(glass=(.13,.01,.78,.10),metal=(.32,.91,0.,.10),stone=(.81,.01,0.,.26),
            concrete=(.89,.02,0.,.18),wood=(.68,0.,0.,.22),brick=(.78,.01,0.,.19),
            ceramic=(.25,.01,.04,.07),ice=(.19,0.,.62,.16),crystal=(.15,.12,.52,.12))


def debris(asset,**options):
    """The base material table for clients reading the Debris component."""
    return emitter(asset,**options)["Debris"]


def emitter(asset,**options):
    from bonds import PRESETS
    origins=[(p["key"],p["profile"]) for p in asset["parts"].values()]
    origins.extend((b["key"],b["response"]) for b in asset["bonds"])
    profiles={p["preset"]:PRESETS[p["preset"]]["cosmetic"] for k,p in origins}
    from presentation import parameters,reflectance
    palette,options=parameters(asset["recipe"].get("effects",{}),options,profiles)
    names=sorted(profiles)
    styles=[]
    finishes=[]
    counts=[]
    for name in names:
        spec=dict(profiles[name],**palette.get(name,{}))
        style=spec["style"]
        check(style in STYLES,"debris.style",style,"Unknown fragment style")
        styles.append([*reflectance(spec.get("color",PIGMENTS[name]),name),STYLES.index(style)])
        finish=vec(spec.get("finish",FINISH[name]),4)
        check(0<=min(finish)<=max(finish)<=1,"debris.finish",name,"Finish coordinates are in [0,1]")
        finishes.append(finish)
        check(type(spec["count"]) is int and 0<=spec["count"]<=1024,
              "debris.count",name,"Use an integer in [0,1024]")
        counts.append(spec["count"])
    values=dict(revision=int(asset["hash"][:8],16) or 1,capacity=asset["budgets"]["cosmeticPieces"],
        materials=pad((tag(name) for name in names),16,0),styles=pad(styles,16,[0.]*4),
        counts=pad(counts,16,0),finish=pad(finishes,16,[0.]*4))
    values.update(options)
    records=dict(Debris=values)
    rules=[]
    for key,profile in origins:
        name=profile["preset"]
        row=dict(profile["values"]["cosmetic"],**palette.get(name,{}))
        check(row["style"] in STYLES,"debris.style",key,"Unknown fragment style")
        index=names.index(name)
        style=STYLES.index(row["style"])
        if styles[index][3]!=style or counts[index]!=row["count"]:
            rules.append((key,style,row["count"]))
    if rules:
        check(len(rules)<=N+B,"debris.rules","effects","Use at most 128 source exceptions")
        rules.sort()
        records["FragmentPolicy"]=dict(length=len(rules),
            keys=pad((k for k,s,c in rules),N+B,0),
            styles=pad((s for k,s,c in rules),N+B,0),
            counts=pad((c for k,s,c in rules),N+B,0))
    return records


def debris_only(asset,*,target=None,**options):
    """A cosmetic emitter with no structural solver, physics, joints or mass."""
    verified(asset)
    target=target or asset["id"]
    records=emitter(asset,**options)
    settings=records["Debris"]
    return dict(source=asset["hash"],controller=dict(target=target,revision=settings["revision"],
                support=None,bodies={},groups={},n=0,bonds={}),
                actors={},records={target:dict(records,History={})},
                publication={},allConnectedSubsets=True,initialOwners=[],slots=0,
                keys=[],anchors=[])
