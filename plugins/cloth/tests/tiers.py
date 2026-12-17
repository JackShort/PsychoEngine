"""Exercise typed cosmetic tiers together on a single installed owner."""
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
import math
import struct
from verify import add, guestbuild
from numerics import actor, method, probe, sail
from handoff import refine_pair, validate
from curves import refine
from example import curved, sheet, cape
from fabric import bind, stable
from topology import FabricError, digest


def banner(marker="p2_4"):
    source = curved()
    return refine(refine_pair(
        source, lower=dict(triangles=42), lower_steps=2, lower_iterations=1,
        marker=marker, near=6, far=12, distant=[16, 22], capture=True,
        attachments=[dict(id="port", group="port"), dict(id="starboard", group="starboard")],
        material=dict(preset="canvas"),
        fabric=dict(wind=[1.2, 0, 4.8], climate=[0, 0, 0], advection=0, terrain=False)))


def trace(report):
    channel = report["channels"]["qualityTrace"]
    words = struct.unpack("<16I", bytes(channel["preview"]))
    assert channel["used"] == 64 and words[0] == report["tick"]
    return dict(owner=words[1], count=words[4], level=words[5], pins=words[6],
                events=words[7] >> 8 & 255, edits=words[7] & 255,
                material=words[11], history=words[15])


def change(tick, value, target="rig"):
    return method(tick, "setDistance", target, distance=value)


def clip(p):
    flat=refine_pair(sheet(2,2), lower=dict(triangles=6), near=6, far=12, distant=[16,22],
          capture=True,fabric=dict(wind=[0,0,0],climate=[0,0,0],advection=0,terrain=False))
    def measure(a,t):
        ops=[change(1,22)]
        if t==3: ops.append(method(3,"representation"))
        return probe(p,[actor(a)],t,ops,gravity=[0,0,0])
    ref=measure(flat,2)
    packet=ref["channels"]["qualityMotion"]
    tick,owner,topology,binding,initial,final,n,solver=struct.unpack("<8I",bytes(packet["preview"])[:32])
    assert tick==2 and owner==stable("rig") and solver==102 and n==8
    words=[1,solver,topology,binding,tick,n,initial,final]+[0]*888
    def bits(x):return struct.unpack("<I",struct.pack("<f",x or 0.))[0]
    words[9]=words[12]=bits(3.)
    for i,pos in enumerate(flat["records"]["LowerSurface"]["rest"][:n]):
        offset=32+9*i
        words[offset:offset+6]=[bits(x) for x in pos]*2
    cached=deepcopy(flat)
    cached["records"]["ClipFrame"]=dict(enabled=True,words=words.copy())
    active=measure(cached,3)
    policy=active["observed"][-1]
    assert policy["mode"]==4 and policy["steps"]==0 and policy["refusal"]==0,policy
    live=measure(flat,3)
    assert active["channels"]==live["channels"]
    issues=[]
    for index,value in [(0,99),(5,97),(9,0x7fc00000),(17,0xff800000),(18,100),
                        (25,5),(32,0x7f800000),(35,0xff800000),(39,0x7fc00000),(895,1)]:
        changed=deepcopy(cached)
        changed["records"]["ClipFrame"]["words"][index]=value
        blocked=measure(changed,3)
        result=blocked["observed"][-1]
        assert result["mode"]==3 and result["refusal"]==13,result
        assert live["channels"]==blocked["channels"]
        issues.append(index)
    return dict(tick=tick,mode=policy["mode"],rejections=issues)


def run(p):
    cloth = banner()
    assert validate(cloth)
    assert bind(cloth, "rig")["value"]["cloth"]["Render"]["vertices"] == 350
    ops = [change(1, 12),
           method(1, "cut", seam=stable("curved"), first=3, last=5),
           method(1, "release", attachment=stable("starboard")),
           method(1, "setMaterial", region=stable("port"), property=4, value=6.5)]
    seq = ops + [method(2, "representation"),
                 change(5, 22), method(6, "representation"), change(6, 20),
                 method(7, "representation"), change(7, 16), method(8, "representation"),
                 change(8, 5), method(9, "representation")]
    out = probe(p, [actor(cloth)], 9, seq)
    results = [row for row in out["observed"] if "mode" in row]
    assert all(row.get("accepted", True) for row in out["observed"])
    assert [row["mode"] for row in results] == [2, 3, 3, 2, 1]
    assert [row["steps"] for row in results] == [2, 1, 1, 2, 2]
    assert [row["refusal"] for row in results] == [0, 1, 1, 0, 0]
    assert all(row["ready"] and not row["authority"] for row in results)
    assert out["channels"]["qualityMotion"]["used"] == 1568
    state = trace(out)
    assert (state["pins"], state["events"], state["edits"]) == (1, 3, 1)
    first = probe(p, [actor(cloth)], 2, ops[1:] + ops[:1])
    second = probe(p, [actor(cloth)], 2, ops)
    assert first["stateDigest"] == second["stateDigest"]
    assert first["channels"] == second["channels"]
    assert trace(first)["history"] == state["history"]
    # The wind filter retains its own history across transfers.
    filtered = [method(1, "airflow", enabled=True, sourceTick=1, responseTicks=4,
                       mean=[0, 0, 4], gust=[0, 0, 1]), change(3, 13), change(5, 5)]
    blend = probe(p, [actor(cloth)], 5, filtered)
    wind = struct.unpack("<16f", bytes(blend["channels"]["deformation"]["preview"]))[14]
    assert abs(wind - 5 * (1 - .8**5)) < 1.e-6, wind
    # A quality change cannot downgrade a gameplay surface.
    normal = probe(p, [actor(sail(0))], 2,
                   [change(1, 500), method(2, "budget"), method(2, "representation")])
    request, budget, policy = normal["observed"]
    assert not request["accepted"] and budget["quality"] == 0 and budget["authority"]
    assert not policy["ready"] and policy["authority"]
    # Pair a second panel with a different shape and a signed offset.
    def drape(x, y):
        return [(x - .5) * (.68 + .36*y), -y, .045*math.sin(math.pi*x)*math.sin(math.pi*y)]
    fitted = refine(refine_pair(sheet(5, 5, warp=drape), lower=dict(triangles=36),
                                material=dict(preset="linen"),
                                attachments=[dict(id="rail", group="rail")]), segments=2)
    assert max(abs(t[2]) for t in fitted["records"]["QualityRange"]["toUpper"]) > 1.e-5
    both = [actor(cloth), actor(fitted, at=(2, 3, 0), name="coat")]
    commands = [change(3, 14), change(3, 14, "coat"), change(6, 4), change(6, 4, "coat"),
                method(7, "budget"), method(7, "budget", "coat")]
    joint = probe(p, both, 7, commands)
    reverse = probe(p, list(reversed(both)), 7, commands)
    assert joint["channels"] == reverse["channels"]
    assert joint["stateDigest"] == reverse["stateDigest"]
    assert joint["channels"]["edgeCurves"]["used"] == 4160
    assert joint["channels"]["qualityTrace"]["used"] == 128
    assert [x["vertices"] for x in joint["observed"][-2:]] == [54, 36]
    # Reuse one dense imported-style cape mesh at both simulation densities.
    mantle = refine_pair(cape(), upper=dict(triangles=122), lower=dict(triangles=98),
              material=dict(preset="wool"), marker="0_0",
              attachments=[dict(id="neck", group="collar"), dict(id="clasp", group="clasp")])
    assert validate(mantle) and mantle["report"]["counts"]["renderVertices"] == 208
    assert mantle["tiers"]["lowerRestErrorM"] < .001
    for tick, level in ((4, 1), (6, 0)):
        exercise = [method(2, "release", attachment=stable("clasp")), change(4, 12), change(6, 5)]
        r = probe(p, [actor(mantle)], tick, [c for c in exercise if c["tick"] <= tick])
        assert trace(r)["level"] == level and trace(r)["pins"] == 1
    rejects = []
    for record, key, value, code in [
        ("QualityRange", "reconstruct", 53, 90), ("QualityRange", "distant", [15, 14], 91),
        ("LowerSurface", "binding", 0, 85), ("LowerSurface", "authority", True, 84),
        ("LowerEdgeCurves", "topology", 0, 80), ("LowerEdgeCurves", "map", [1]*512, 81),
        ("LowerRender", "mapA", [[256, 0, 0, 0]]*256, 49),
        ("QualityRange", "outward", [97]*96, 86), ("LowerStitches", "segment", [4]*64, 88)]:
        changed = deepcopy(cloth)
        changed["records"][record][key] = value
        refused = p.call("plugin.run", id="cloth",
                         case=dict(ticks=3, entities=[actor(changed)], calls=[change(3, 12)]),
                         reject=f"status {code}")
        rejects.append(dict(record=record, key=key, code=code, message=refused["message"]))
    for mutate in ("lost", "stale", "island", "amount", "marker"):
        changed = deepcopy(cloth)
        rec = changed["records"]
        if mutate == "lost":
            rec["LowerAnchors"]["slots"][0] = 0
        elif mutate == "stale":
            rec["LowerSurface"]["binding"] ^= 1
        elif mutate == "island":
            rec["LowerRender"]["uv"][0] = [12, 12]
        elif mutate == "amount":
            rec["LowerEdgeCurves"]["amount"] = .3
        else:
            rec["QualityRange"]["outward"][0] = 9664
        changed["assetSha256"] = digest(rec)
        try:
            bind(changed, "rig")
            raise AssertionError(mutate)
        except FabricError as err:
            rejects.append(err.diagnostic)
    return dict(modes=results, clip=clip(p), firstTick=state, filteredWind=wind, signedProjection=True,
                isolated=joint["stateDigest"], warmPeak=out["peak"], twoPeak=joint["peak"],
                rejected=rejects)


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        p = guestbuild.Project(Path(folder))
        add(p, p.base, "tiers")
        report = run(p)
        print("tier checks passed", p.call("plugin.package.list")["lock"]["cloth"]["sha256"],
              report["warmPeak"], report["twoPeak"], len(report["rejected"])+len(report["clip"]["rejections"]))
