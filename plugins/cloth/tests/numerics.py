"""Physical checks against the installed package through public plugin.run."""
from pathlib import Path
import math
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from build import ROOT, LIMITS, PERMISSIONS, guestbuild
from examples.yard.assets import prepare, banner, sail, sheet, mantle, curtain, mesh_net

ZERO = [0, 0, 0]
RIG = dict(kind="dynamic", gravityScale=0, mass=100, canSleep=False,
           shape=dict(type="box", halfExtents=[2.1, .3, 1.4]))


def method(at, name="inspect", target="rig", **args):
    return dict(tick=at, method=name, args=dict(target=target, **args))


def actor(asset, body=None, at=(0, 3, 0), name="rig", **kwargs):
    row = dict(id=name, at=at, components=asset["records"], **kwargs)
    if body:
        row["body"] = body
    return row


def capsule(radius, half):
    return dict(kind="static", shape=dict(type="capsule", radius=radius, halfHeight=half))


def probe(p, entities, ticks=42, calls=None, **options):
    case = dict(ticks=ticks, terrain=dict(form="flat", water="dry"), entities=entities,
                calls=calls if calls is not None else [method(ticks)], **options)
    r = p.call("plugin.run", id="cloth", case=case)["report"]
    assert r["tick"] == ticks and r["stateBytes"] == 65536
    r["peak"] = max(h["postPhysics"]["fuel"] for h in r["hooks"])
    assert r["peak"] <= LIMITS["fuel"]
    r["observed"] = [m["result"] for m in r["methods"]]
    return r


def pressure(p):
    top = [dict(id="yard", group="rail")]
    cloth = prepare(sheet(4, 4), material=dict(preset="cotton", density=.35), attachments=top)
    cloth["records"]["Fabric"] = dict(climate=ZERO, terrain=False, skin=0)
    def simulate(z, rotate=False):
        cloth["records"]["Fabric"].update(wind=[0, 0, z])
        orientation = [0, math.sqrt(.5), 0, math.sqrt(.5)] if rotate else [0, 0, 0, 1]
        r = probe(p, [actor(cloth, rotation=orientation)], 2,
                  [method(2), method(2, "budget")], gravity=ZERO)
        return r["observed"]
    loaded, budget = simulate(5)
    calm, _ = simulate(0)
    gale, _ = simulate(10)
    reverse, _ = simulate(-5)
    edge, _ = simulate(5, True)
    assert abs(budget["mass"]-.35) < .00035
    assert math.dist(calm["air"], ZERO) < .00001
    assert math.dist(edge["air"], ZERO) < .001
    assert loaded["air"][2] > 14 and gale["air"][2] > 3 * loaded["air"][2]
    assert abs(loaded["air"][2] + reverse["air"][2]) < .001
    assert loaded["pins"] == 5
    # A moving sheet with matching airflow has no air-relative pressure.
    moving = prepare(sheet(2, 2), material=dict(preset="cotton", density=.35, damping=0),
                     fabric=dict(wind=ZERO, climate=ZERO, terrain=False))
    cmd = [method(2, "pluck",point=[0, 2.5, 0], delta=[0, 0, 3], radius=20),
           method(2, "airflow", enabled=True, mean=[0, 0, 3], gust=ZERO, sourceTick=1, responseTicks=0),
           method(3)]
    reading = probe(p, [actor(moving)], 3, cmd, gravity=ZERO)["observed"][-1]
    assert reading["speed"] > 2.98 and math.dist(reading["air"], ZERO) < .0001
    return dict(massKg=budget["mass"], steady=loaded, moving=reading,
                forceZ_N=dict(calm=calm["air"][2], edgeOn=edge["air"][2],
                              gale=gale["air"][2], reversed=reverse["air"][2]))


def transfer(p):
    def vessel(z, auto):
        a = sail(threshold=0, automatic=auto, rows=5)
        a["records"]["Fabric"].update(wind=[0, 0, z], climate=ZERO)
        return a
    def motion(z, auto):
        a = vessel(z, auto)
        r = probe(p, [actor(a, RIG)])
        b = r["entities"]["rig"]["body"]
        return dict(linear=b["velocity"], angular=b["angularVelocity"],
                    delivered=r["observed"][0]["transferred"])
    forward, backward, idle = motion(5.5, True), motion(-6, True), motion(5.5, False)
    assert forward["delivered"] and forward["linear"][2] > .15 and forward["angular"][0] < -.2
    assert backward["delivered"] and backward["linear"][2] < -.15 and backward["angular"][0] > .2
    assert not idle["delivered"] and idle["linear"] == idle["angular"] == ZERO

    # Probe calls precede hooks, so a tick-2 query covers tick 1. The full
    # 1/60 s impulse and moment must match the body's integrated velocities.
    a = vessel(5.5, True)
    rig = actor(a, RIG)
    first = probe(p, [rig], 1, [])["entities"]["rig"]["body"]
    targets = list(a["ids"]["attachments"].values())
    calls = [method(2,"attachment",attachment=slot) for slot in targets]
    calls += [method(2,"submit",attachment=targets[0],tick=1,scale=1)]
    *loads, duplicate = probe(p, [rig], 2, calls)["observed"]
    assert not duplicate["accepted"] and all(s["submitted"] and s["automatic"] for s in loads)
    impulse = [v * 100 for v in first["velocity"]]
    torque = first["angularVelocity"][0]*100*(.3**2+1.4**2)/3
    error = math.dist(impulse, [sum(s["reaction"][i] for s in loads)/60 for i in range(3)])
    angular_error = abs(torque - sum(s["torque"][0] for s in loads)/60)
    assert max(error, angular_error) < 1.e-5, (error, angular_error)
    manual = actor(vessel(5.5,False),RIG)
    submit = method(2,"submit",attachment=targets[0],tick=1,scale=1)
    rr = probe(p,[manual],2,[submit,submit])
    assert [m["accepted"] for m in rr["observed"]] == [True, False]
    assert math.dist(rr["entities"]["rig"]["body"]["velocity"],ZERO) > 0
    return dict(forward=forward, backward=backward, disabled=idle, loads=loads,
                impulseErrorNs=error, angularImpulseErrorNms=angular_error,
                doubleSubmission=duplicate)


def seams(p):
    a = sail(threshold=0)
    a["records"]["Fabric"].update(wind=[1.4, 0, 5.5], climate=ZERO)
    seam = a["ids"]["seams"]["curved"]
    split = method(21,"cut",first=3,last=5,seam=seam)
    sequence = [method(20,"budget"), split, method(65,"events"),
                method(65,"nodes"), method(65,"budget"), method(65)]
    r = probe(p,[actor(a)],65,sequence)
    repeat = probe(p,[actor(a)],65,sequence)
    for key in ("digest","stateDigest","observed","channels"):
        assert r[key] == repeat[key]
    before, cut, events, cloth, after, opened = r["observed"]
    assert cut["accepted"] and opened["torn"] == 56
    assert events["count"] == 3 and events["timestamps"][:3] == [21]*3
    assert events["segments"][:3] == [3,4,5] and events["seams"][:3] == [seam]*3
    assert events["causes"][:3] == [1]*3
    assert before["mass"] == after["mass"]
    x = cloth["positions"]
    pairs = a["records"]["Stitches"]["pairs"]
    gap = [math.dist(x[i],x[j]) for i,j in zip(pairs[:18:2],pairs[1:18:2])]
    assert max(gap[:3]+gap[6:]) < 1e-5 and max(gap[3:6]) > .04
    assert abs(max(gap)-opened["opening"]) < 1.e-5
    assert after["anchorError"] <= .001

    failed = method(2,"cut",first=3,last=9,seam=seam)
    repaired = probe(p,[actor(a)],25,[failed,method(3,"events"),split,
        method(22,"reset",preserve=False),method(23),method(24,"events")])["observed"]
    assert not repaired[0]["accepted"] and repaired[1]["count"] == 0
    assert repaired[4]["torn"] == repaired[5]["count"] == 0
    # Only middle segments may fail under a three-tick overload.
    st = a["records"]["Stitches"]
    st["load"][3:6] = [.01]*3
    automatic = probe(p,[actor(a)],50,[method(50,"events"),method(50),method(50,"budget")])
    report, tensioned, budget = automatic["observed"]
    assert report["count"] == 3 and sorted(report["segments"][:3]) == [3,4,5]
    assert report["causes"][:3] == [2]*3 and min(report["timestamps"][:3]) >= 3
    assert tensioned["opening"] > .02 and before["mass"] == budget["mass"]
    return dict(gapsM=gap, commanded=events, automatic=report, massKg=budget["mass"],
                mended=repaired[4]["opening"], repeatedDigest=r["digest"], thresholdM=tensioned["opening"])


def garment(p):
    outfit = mantle()
    body = capsule(.282,.365)
    foot = dict(id="foot",at=[1.96,.695,.21],body=capsule(.105,.473))
    rows = [actor(outfit,body,at=(1.96,1.79,.21)),foot]
    runs = []
    for wind in ([1.4,0,-3.8],[.3,0,-4.5],[0,0,-6],[0,0,-2.8],[.05,0,-3.2]):
        outfit["records"]["Fabric"].update(wind=wind,climate=ZERO)
        m, cloth, metrics = probe(p,rows,59,[method(59),method(59,"nodes"),method(59,"contacts")])["observed"]
        assert cloth["ready"] and cloth["tick"] == m["tick"] == 58
        assert cloth["count"] == 49 and sum(cloth["pinned"]) == 7
        def clearance(y,half,radius):
            def delta(pt):
                nearest = (1.96,max(y-half,min(pt[1],y+half)),.21)
                return math.dist(pt,nearest)-radius
            gaps = [delta(pt) for pt in cloth["positions"][:cloth["count"]]]
            assert min(gaps) > .05799, min(gaps)
            return dict(minimumM=min(gaps),touching=sum(x<.05801 for x in gaps))
        runs.append(dict(wind=wind,contacts=m["contacts"],torso=clearance(1.79,.365,.282),
                         stand=clearance(.695,.473,.105),residual=metrics["residual"]))
    assert any(case["stand"]["touching"] and case["torso"]["touching"] for case in runs)
    clasp = outfit["ids"]["attachments"]["clasp"]
    collar = outfit["ids"]["attachments"]["collar"]
    calls = [method(22,"release",attachment=clasp),method(23,"attachment",attachment=clasp),
             method(24,"attachment",attachment=collar),
             method(26,"attach",attachment=clasp,mode=0,space=0,point=ZERO,entity="rig"),
             method(27,"attachment",attachment=clasp)]
    result = probe(p,rows,28,calls)["observed"]
    assert result[0]["accepted"] and not result[1]["attached"] and result[2]["pinned"] == 6
    assert result[3]["accepted"] and result[4]["attached"] and result[4]["error"] <= .001
    return dict(dressForm=runs, clasp=result)


def folded(p):
    def piece(u,v):
        return [u-.5,-v,0] if v<=.5 else [u-.5,v-1-.002,.01]
    result = {}
    for enabled in (False,True):
        cloth = prepare(sheet(2,4,warp=piece),material=dict(preset="cotton",thickness=.018),
                        fabric=dict(terrain=False,climate=ZERO),
                        solver=dict(selfContact=enabled,continuous=True))
        contact, nodes = probe(p,[actor(cloth)],3,[method(2,"contacts"),method(2,"nodes")],
                               gravity=ZERO)["observed"]
        pos = nodes["positions"]
        distances = [math.dist(pos[i],pos[12+i]) for i in range(3)]
        result["active" if enabled else "control"] = dict(separationM=distances,
            selfHits=contact["selfHits"], residual=contact["residual"],exhausted=contact["exhausted"])
    assert not result["control"]["selfHits"] and result["active"]["selfHits"] > 0
    assert max(result["active"]["separationM"]) > 2*max(result["control"]["separationM"]), result
    return result


def crossing(p):
    results = {}
    for kind, x, y, continuous in (("strip",0,2.5,True),("hole",-.25,2.75,True),
                                  ("capsule",0,2.5,True),("discrete",0,2.5,False)):
        a = mesh_net() if kind in ("hole","strip") else prepare(sheet(4,4),fabric=dict(climate=ZERO))
        shape = (dict(type="sphere",radius=.043) if kind in ("hole","strip")
                 else dict(type="capsule",radius=.05,halfHeight=.21))
        a["records"]["Surface"].update(continuous=continuous,substeps=1,returnImpulse=1)
        a["records"]["Fabric"].update(supports=["prop",None],terrain=False)
        prop = dict(id="prop", at=[x,y,-.6],components={"ReactionBody":dict(accept=True)},
                    body=dict(kind="dynamic",shape=shape,gravityScale=0,mass=.12,velocity=[0,0,24]))
        calls = [method(3,"contacts"),method(3,"nodes")]
        r = probe(p,[actor(a),prop],3,calls,gravity=ZERO)
        contact, cloth = r["observed"]
        peak = max(x[2] for x in cloth["positions"][:cloth["count"]])
        results[kind] = dict(swept=contact["swept"], hits=contact["hits"],
                             peakZ=peak, speed=r["entities"]["prop"]["body"]["velocity"][2],
                             residual=contact["residual"])
    assert results["hole"]["hits"] == 0 and results["hole"]["speed"] == 24, results
    assert results["strip"]["swept"] and results["strip"]["speed"] < 24, results
    assert results["capsule"]["swept"] and results["capsule"]["peakZ"] >= .249, results
    assert results["discrete"]["hits"] == 0, results
    return results


def ground(p):
    horizontal = sheet(2,2,warp=lambda x,v:[x-.5,0,v-.5])
    cloth = prepare(horizontal,material=dict(preset="cotton",thickness=.018),
                    fabric=dict(pressure=0,skin=0,climate=ZERO),solver=dict(continuous=True))
    support = dict(id="ledge",at=[0,1.25,0],body=dict(kind="static",shape=dict(
        type="mesh",vertices=[[-2,0,-2],[-2,0,2],[.75,0,2],[.75,0,-2]],triangles=[[0,1,2],[0,2,3]])))
    facts = {}
    for scene in (False,True):
        cloth["records"]["Surface"]["sceneContact"] = scene
        rows = [actor(cloth,at=(0,1.65,0)),support] if scene else [actor(cloth,at=(0,.4,0))]
        y = 1.25 if scene else 0.
        calls = [method(23,"pluck",point=[0,y+.018,0],delta=[2,0,0],radius=10),
                 method(30,"contacts"),method(30,"nodes"),method(53,"nodes")]
        pushed, hits, mid, end = probe(p,rows,53,calls)["observed"]
        low = min(x[1] for x in mid["positions"][:mid["count"]])
        last = end["positions"][:end["count"]]
        facts["ledge" if scene else "terrain"] = dict(heightM=low,contacts=hits["hits"],
                  endMinY=min(x[1] for x in last),endMaxX=max(x[0] for x in last))
        assert pushed["accepted"] and hits["hits"] and low > y+.017, facts
    assert facts["ledge"]["endMaxX"] > .75 and facts["ledge"]["endMinY"] < 1.25, facts
    return facts


def wind(p):
    asset = banner()
    asset["records"]["Fabric"].update(wind=[2,1,-1],climate=[0,0,3])
    source = actor(asset)
    volume = dict(id="draft",kind="mist",center=[0,2,0],radii=[6,6,6],scale=3,density=1,
                  velocity=[0,0,2],seed=448)
    env = dict(wind=1,atmosphere=dict(volumes=[volume]))
    def feed(t,x,z,response=0,enabled=True):
        return method(t,"airflow",enabled=enabled,mean=[12,0,3],gust=[x,0,z],
                      sourceTick=t-1,responseTicks=response)
    calls = [method(2,"flow"),feed(2,1,-2),method(3,"flow"),feed(3,-3,2,3),
             method(4,"flow"),method(5,"flow"),feed(5,50,-3),method(6,"flow"),
             feed(6,0,0,enabled=False),method(7,"flow")]
    notes = probe(p,[source],7,calls,environment=env)["observed"]
    baseline, first, changed, later, clipped, disabled = [r for r in notes if "wind" in r]
    assert all(r.get("accepted",True) for r in notes)
    assert not baseline["active"] and baseline["wind"][2] > 2.5, baseline
    assert first["active"] and first["mean"] == [12,0,3] and first["wind"] == [13,0,1]
    assert first["receivedTick"] == first["tick"] == 2 and first["sourceTick"] == 1
    assert changed["wind"] == [12,0,2] and later["wind"] == [11.25,0,2.75]
    assert clipped["clipped"] and math.dist(clipped["wind"],[48,0,0]) < .0001
    assert not disabled["active"] and disabled["wind"][2] > 2.5
    # Identical physical input by direct vector or optional adapter.
    forced = probe(p,[source],24,[feed(1,1,-2),method(24)],environment=env)
    asset["records"]["Fabric"].update(wind=[13,0,1],climate=ZERO,advection=0)
    direct = probe(p,[source],24,[method(24)],environment=env)
    assert forced["observed"][1] == direct["observed"][0]
    return dict(local=baseline,override=first,smoothing=[changed,later],clipped=clipped,
                restored=disabled,equivalent=direct["observed"][0])


def concurrent(p):
    outfits = [banner(), mantle(), curtain(), mesh_net()]
    names = ["a","b","c","d"]
    rows = [actor(t,at=(idx*2,3,0),name=n) for idx,(n,t) in enumerate(zip(names,outfits))]
    rows.append(dict(id="foot",at=[2,1.9,0],body=capsule(.105,.473)))
    rows[1]["body"] = capsule(.282,.365)
    commands = [method(5,"release","b",attachment=outfits[1]["ids"]["attachments"]["clasp"]),
                method(7,"setConstraint","c",attachment=outfits[2]["ids"]["attachments"]["rail"],
                       strength=.82,compliance=.0001,distance=.02)]
    end = [method(24,"nodes",n) for n in names[1:]]
    removed = probe(p,rows,24,commands+[method(10,"activate","a",active=False)]+end)
    control = probe(p,rows,24,commands+end)
    assert all(v["accepted"] for v in removed["observed"][:3])
    assert all(v["ready"] for v in removed["observed"][-3:])
    assert removed["observed"][-3:] == control["observed"][-3:]
    assert control["channels"]["deformation"]["used"] == 4*22016
    assert removed["channels"]["deformation"]["used"] == 3*22016
    return dict(panels=names,removedAtTick=10,unaffected=names[1:],peakFuel=control["peak"],
                uploads=[r["channels"]["deformation"]["used"] for r in (control,removed)])


def mini_parity(p):
    from records import compact
    from copy import deepcopy
    asset = prepare(sheet(2,2),material=dict(preset="linen"),
       attachments=[dict(id="head",group="rail")],fabric=dict(terrain=False,climate=ZERO))
    small=deepcopy(asset)
    small["records"]=compact(asset["records"])
    group=asset["ids"]["attachments"]["head"]
    calls=[method(1,"airflow",enabled=True,mean=[1,0,5],gust=[0,1,2],sourceTick=9,responseTicks=0),
           method(2,"flow"),method(8),method(12,"release",attachment=group),
           method(14,"nodes"),method(17,"budget")]
    full=probe(p,[actor(asset)],17,calls)
    trimmed=probe(p,[actor(small)],17,calls)
    assert full["observed"]==trimmed["observed"]
    assert full["stateDigest"]==trimmed["stateDigest"]
    assert full["channels"]==trimmed["channels"]
    first,flow=trimmed["observed"][:2]
    assert first["accepted"] and flow["wind"]==[1,1,7]
    try:
        compact(mantle()["records"])
        raise AssertionError("Accepted a truncated material map")
    except ValueError:
        pass
    return dict(fullFuel=full["peak"],smallFuel=trimmed["peak"],state=trimmed["stateDigest"],
                methods=[x["cost"] for x in trimmed["methods"]])


def preview(p):
    from records import compact
    source=(ROOT/"examples/plan.psy").read_text()+"\n"+(ROOT/"examples/bind.psy").read_text()
    before=p.call("session.attach")["revision"]
    items=[actor(banner(),name="pole"+str(i)) for i in range(5)]
    invalid=p.call("script.run",source=source,input=dict(entities=items,commit=True),requestKey="full")["result"]
    assert not invalid["ok"] and invalid["errors"]==[dict(resource="panels",requested=5,capacity=4,
                                                           affected=[r["id"] for r in items])]
    assert before==p.call("session.attach")["revision"]
    one=prepare(sheet(2,2),material=dict(preset="linen"))
    one["records"]=compact(one["records"])
    valid=p.call("script.run",source=source,input=dict(entities=[actor(one)]),requestKey="small")["result"]
    assert valid["ok"] and valid["totals"]["vertices"]==9
    assert before==p.call("session.attach")["revision"]
    return dict(denied=invalid["errors"],preview=valid)


def controls(p):
    """Controlled radial limits, one-sided backstop and editable material."""
    surface=sheet(2,2)
    tex=dict(preset="linen",density=.35)
    cloth=dict(climate=ZERO,terrain=False,pressure=0,skin=0)
    def piece(mode,**params):
        return prepare(surface,material=tex,fabric=cloth,attachments=[
            dict(id="root",group="rail",mode=mode,**params)])
    measurements={}
    for mode,args in [("tether",dict(maxDistance=.036)),
                      ("maxDistance",dict(maxDistance=.036)),
                      ("drive",dict(compliance=.00025)),
                      ("pin",dict(weight=.45))]:
        panel=piece(mode,**args)
        ident=panel["ids"]["attachments"]["root"]
        result=probe(p,[actor(panel)],40,[method(40,"attachment",attachment=ident)])["observed"][0]
        measured=result["error"]
        assert result["attached"] and measured>0
        if mode in ("tether","maxDistance"):
            assert .03599<=measured<=.03601, result
        elif mode=="pin":
            firm=piece("pin",weight=.9)
            firm_result=probe(p,[actor(firm)],40,[method(40,"attachment",attachment=ident)])["observed"][0]
            assert 0<firm_result["error"]<measured<.036, (result,firm_result)
            measurements["firmPin"]=firm_result["error"]
        else:
            assert 0 < measured < .002, result
        measurements[mode]=measured
    panel=piece("backstop",radius=.2,offset=.015)
    ident=panel["ids"]["attachments"]["root"]
    probe_calls=[method(23,"nodes")]
    held=probe(p,[actor(panel)],23,probe_calls,gravity=[0,0,-6])["observed"][0]
    free=probe(p,[actor(panel)],23,probe_calls,gravity=[0,0,6])["observed"][0]
    center=panel["ids"]["nodes"]["1_0"]
    z=[r["positions"][center][2] for r in [held,free]]
    radius=math.dist(held["positions"][center],[0,3,-.215])
    assert abs(radius-.2)<1e-4 and z[0]>-.05 and z[1]>.2, (z,radius)
    measurements["backstopRadius"]=radius
    measurements["backstop"]=z
    panel=piece("pin")
    updates=[method(2,"setMaterial",property=1,value=.73,region=0),method(3,"budget"),
             method(4,"setMaterial",property=3,value=1.5,region=0),
             method(5,"attach",attachment=ident,mode=0,space=0,point=[0,.05,0]),
             method(7,"attachment",attachment=ident),
             method(7,"setConstraint",attachment=ident,strength=.72,distance=.03,compliance=.00012),
             method(8,"attachment",attachment=ident)]
    a,b,bad,move,shift,c,after=probe(p,[actor(panel)],8,updates)["observed"]
    assert all(x["accepted"] and x["changed"] and not x["recook"] for x in (a,move,c))
    assert not bad["accepted"] and abs(b["mass"]-.73)<.00001
    assert abs(shift["point"][1]-3.05)<.00001 and abs(after["strength"]-.72)<1e-6
    measurements.update(massAfterKg=b["mass"],pointAfter=shift["point"],strength=after["strength"])
    return measurements


def exhaustion(p):
    """An intentionally undersized budget should report the unmet contact."""
    panel=prepare(sheet(3,3,warp=lambda u,v:[u-.5,0,v-.5]),
                  material=dict(preset="linen",thickness=.02),fabric=dict(climate=ZERO),
                  solver=dict(contactBudget=1))
    rows=[actor(panel,at=(0,.005,0))]
    calls=[method(2,"contacts"),method(2,"budget")]
    a,b=probe(p,rows,2,calls)["observed"]
    assert a["hits"]==1 and a["exhausted"] and a["residual"]>.01
    assert b["limitation"]==4 and b["requested"]==2 and b["capacity"]==1
    return dict(instance=b["instance"],limit=b["capacity"],requested=b["requested"],
                hits=a["hits"],exhausted=a["exhausted"],residualM=a["residual"])


def cosmetic(p):
    """The cosmetic solver draws and exposes a budget without gameplay authority."""
    a=sail(threshold=0,rows=5)
    a["records"]["Surface"].update(authority=False,quality=1)
    seam=a["ids"]["seams"]["curved"]
    attach=a["ids"]["attachments"]["yard"]
    calls=[method(1,"airflow",enabled=True,mean=[1,0,5],gust=ZERO,sourceTick=1,responseTicks=0),
           method(2,"cut",seam=seam,first=1,last=2),method(8,"budget")]
    calls.extend(method(8,name) for name in ("nodes","inspect","mesh","contacts","events","flow"))
    calls.extend([method(8,"vertex",index=2),method(8,"attachment",attachment=attach),
                  method(8,"stitch",seam=seam,segment=1),
                  method(8,"submit",attachment=attach,tick=7,scale=1)])
    r=probe(p,[actor(a,RIG)],8,calls)
    change,cut,b,nodes,state,mesh,contacts,events,flow,v,mount,link,submit=r["observed"]
    assert change["accepted"] and cut["accepted"] and not submit["accepted"]
    assert b["ready"] and not b["authority"] and b["quality"]==1 and b["tearCount"]==0
    assert all(not item["ready"] for item in (state,mesh,nodes,contacts,events,flow,v,mount,link))
    assert mesh["torn"]==events["count"]==0 and not mount["available"] and not link["available"]
    assert state["wind"]==flow["wind"]==state["air"]==v["position"]==ZERO
    assert r["channels"]["deformation"]["used"]==22016
    assert r["entities"]["rig"]["body"]["velocity"]==ZERO
    return dict(quality=b["quality"],iterations=b["iterations"],substeps=b["substeps"],
                active=b["active"],available=state["ready"],transferred=submit["accepted"])
