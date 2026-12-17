"""Verify archived observations. Write a local gallery and measured budgets."""
from hashlib import sha256
import argparse
import json
import os
from pathlib import Path
import platform
import sys

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT))
from authoring.preview import preview
from authoring.workshop import save

def render(base):
    get=lambda name:json.loads((base/name).read_text())
    digest=lambda name:sha256((base/name).read_bytes()).hexdigest()
    module=(ROOT/"lib/vegetation.wasm").read_bytes()
    meta=dict(sdk=os.getenv("PIN","unavailable"),guestHash=sha256(module).hexdigest(),guestBytes=len(module),
        hardware=dict(cpu=os.getenv("CPU_MODEL",platform.processor()),os=platform.system(),
            version=platform.mac_ver()[0] or platform.release(),ramBytes=os.getenv("RAM_BYTES","unavailable")),
        landscapes={})
    table=[]
    sections=[]
    def check(folder):
        row=get(folder+"/report.json")
        for c in row["captures"]:
            assert not c["extensions"]
            assert digest(folder+"/"+c["key"]+".png")==c["image"]
        assert not row["errors"]
        return row
    def tiles(rows):
        return '<div class="grid">'+''.join(
            f'<a href="{p}.png"><img loading="lazy" alt="{k}" src="{p}.png"><span>{k}</span></a>'
            for p,k in rows)+'</div>'
    oaks=get("oaks/species.json")
    model=next(r["id"] for r in oaks["specimens"] if r["age"]==1 and r["variant"]==0)
    captures={}
    for light in ["amber","rim"]:
        observed=get("oaks/"+light+"/capture.json")
        assert len(observed["frames"])==60
        for frame in observed["frames"]:
            assert digest("oaks/"+light+"/"+frame["id"]+"-"+frame["view"]+".png")==frame["sha256"]
        captures[light]=observed["build"]
    wood=get("oaks/wood.json")
    assert wood["revisionPreserved"] and wood["blockedTrunk"] and wood["staleRejected"]
    assert len(wood["wind"])==13 and all(x["misses"]==0 and x["degenerate"]==0 for x in wood["wind"])
    assert wood["premium"]["topology"]==wood["regular"]["topology"]
    assert wood["shortRoots"]["contact"] is None and wood["obstacles"]["contact"] is None
    assert wood["premium"]["contact"]["high"]<0<wood["premium"]["contact"]["neck"]
    for k in ("regular","defaultShort","lowDetail","defaultObstacles","premium","shortRoots","obstacles"):
        assert wood[k]["stemHigh"]<0
    footprint=get("oaks/range.json")
    assert footprint["build"]==captures["amber"]
    meta["premium"]=dict(contactCount=sum(x["comparisons"] for x in wood["wind"]),
                        collars=wood["wind"][0]["collarCount"],rootSamples=wood["premium"]["contact"]["samples"],
                        models={k:wood[k]["stats"] for k in ("regular","premium")},coverage={})
    for sample in footprint["results"]:
        assert len(sample["pairs"])==22
        crowns=[p["parts"]["crown"] for p in sample["pairs"] if p["after"]["partsFine"]]
        assert crowns and len(crowns)<22
        meta["premium"]["coverage"][sample["profile"]]=dict(
          refined=len(crowns),maxAreaError=max(abs(x["delta"]) for x in crowns),
          minOverlap=min(x["overlap"] for x in crowns),
          interiorLoss=sum(x["lost"] for x in crowns)/sum(x["inner"] for x in crowns))
    assert set(meta["premium"]["coverage"])=={"compact","standard"}
    lights=get("oaks/amber/capture.json")["frames"]
    cam=next(r["cam"] for r in lights if r["view"]=="front" and r["id"]==model)
    preview(base/"oaks","amber/"+model+"-front.png",cam,get("oaks/models/"+model+".json"),get("oaks/weights.json"))
    meta["oaks"]=dict(builds=captures,specimens=len(oaks["specimens"]),views=120,
        ageBranches=get("oaks/stats.json")["ageBranches"],weights={k:v["checked"] for k,v in get("oaks/weights.json").items()})
    sections.append('<section><small>01 · Morphology</small><h2>Valley oak</h2><p>Four specimens at three ages. The first three views on each sheet share a world scale.</p>'
        +tiles([("oaks/"+light+"/"+model+"-"+view,label) for light,view,label in
        [("amber","front","Mature"),("amber","close","Bark"),("rim","underside","Backlit canopy")]])+
        '<p><a href="oaks/amber/sheet.png">Side light sheet</a> · <a href="oaks/rim/sheet.png">Backlight sheet</a> · '
        '<a href="oaks/guides.html">Branch, skin and collider guides</a> · <a href="oaks/slope.json">Slope fit</a> · '
        '<a href="oaks/import.json">Imported sample</a> · <a href="oaks/stats.json">Recipe checks</a> · <a href="oaks/wood.json">Collar and slope checks</a> · <a href="oaks/range.json">Crown coverage</a></p></section>')
    for n,(tag,title) in enumerate([("woodland","Old-growth woodland"),("jungle","Tropical floodplain"),
                                     ("meadow","Flower meadow"),("alien","Lumen gorge")],2):
        data=get(tag+"/plan.json")
        seq=get(tag+"/sequence/route.json")
        summary=meta["landscapes"][tag]=dict(accepted=data["accepted"],estimate=data["stats"],
             surfacesBytes=sum(json.loads(p.read_text())["diff"][0]["after"]["bytes"]
                                for p in (base/tag/"materials").glob("*.json")),
             generationMs=data["generationMs"],clipSha=digest(tag+"/sequence/canopy.webm"),profiles={})
        assert len(seq["frames"])==90 and seq["review"]["duration"]==6
        rows=[]
        for profile in ["standard","compact"]:
            loc=tag+"/screens/"+profile
            source=check(loc)
            rows.append([r["digest"] for r in source["captures"]]+[source["timing"]["digest"]])
            assert len(source["timing"]["rows"])==80 and source["build"]==seq["build"]
            samples=source["timing"]["summary"]
            summary["profiles"][profile]=dict(build=source["build"],revision=source["revision"],
                browser=source["browser"],adapter=source["captures"][0]["adapter"],
                width=source["width"],height=source["height"],stats=samples,
                wasmBytes=source["timing"]["wasmBytes"])
            def metric(k,p="p50"):
                x=samples[k].get(p)
                return "—" if x is None else f"{x:.2f}"
            table.append(f'<tr><td><a href="{loc}/report.json">{tag} · {profile}</a></td>'
                 f'<td>{metric("cpuMs")} / {metric("cpuMs","p95")}</td>'
                 f'<td>{metric("gpuMs")} / {metric("gpuMs","p95")}</td><td>{samples["gpuMs"].get("samples",0)}</td>'
                 f'<td>{samples["draws"]["p50"]}</td><td>{samples["triangles"]["p50"]:,}</td>'
                 f'<td>{metric("shadowNearMs")} / {metric("shadowFarMs")}</td>'
                 f'<td>{samples["memory"]["p50"]/1048576:.1f}</td></tr>')
        assert rows[0]==rows[1]
        sections.append(f'<section><small>{n:02d} · Baked habitat</small><h2>{title}</h2>'
            f'<p>{data["accepted"]:,} committed placements · <a href="{tag}/plan.json">View plan</a> · '
            f'<a href="{tag}/sequence/route.json">Camera and ticks</a></p>'
            f'<video muted loop playsinline controls preload="none" poster="{tag}/screens/standard/ground.png" src="{tag}/sequence/canopy.webm"></video>'
            +''.join(f'<p>{pr.capitalize()}</p>'+tiles([(f"{tag}/screens/{pr}/{k}",k.capitalize())
               for k in ["ground","canopy","aerial","blend"]]) for pr in ["standard","compact"])+'</section>')
    trail=get("trail/result.json")
    meta["trail"]={k:trail[k] for k in ["accepted","affectedCells","stationaryGroupCount","distantHash","restoredSceneHash","cellOrderInvariant","local","cold"]}
    assert trail["local"]["examined"]+trail["local"]["retained"]==trail["cold"]["terrainSamples"]
    assert trail["local"]["terrainSamples"]==0
    for phase in ["before","after"]:
        check(f"trail/{phase}/standard")
    sections.append(f'<section><small>06 · Placement</small><h2>Rerouting the trail</h2><p>{trail["accepted"]} placements in 16 cells. '
         f'The reroute changed {len(trail["affectedCells"])} cells and preserved {trail["stationaryGroupCount"]} distant groups. '
         f'Competition was retested for {trail["local"]["examined"]} of {trail["cold"]["terrainSamples"]} candidates. '
         '<a href="trail/result.json">Read the placement explanation and undo checks</a></p>'+
         tiles([("trail/"+stage+"/standard/"+view,stage.capitalize()+" · "+view)
                 for view in ["aerial","trail"] for stage in ["before","after"]])+'</section>')
    all_groves=get("grove/grove.json")
    active=get("grove/screens/active/capture.json")
    for tag in ["control","active","active-compact","removed"]:
        expected=all_groves[tag.split("-")[0]]
        observed=get("grove/screens/"+tag+"/capture.json")
        assert [f["digest"] for f in observed["frames"]]==[f["digest"] for f in expected["samples"]]
        assert all(observed["restore"].values())
    assert all_groves["control"]["build"]==all_groves["removed"]["build"]
    diff=get("grove/differences.json")
    assert len(diff)==len(active["frames"]) and all(d["meanAbsoluteRgb"]<1 and d["largeFraction"]<.01 for d in diff)
    plots=get("live/results.json")
    handoff=get("cells/handoff/change.json")
    assert handoff["state"]["after"]["status"]=="ready"
    archive=get("archive/128/travel.json")["samples"]
    denial=get("archive/128/moor.json")["failure"]
    assert archive["12"]["records"]["dormant"]==128
    assert archive["6"]["plants"][0][1]==archive["18"]["plants"][0][1]
    assert "status 25" in denial["message"] and denial["lastValidTick"]==19
    meta["live"]=dict(builds={k:v["build"] for k,v in all_groves.items()},checkpoints=len(active["frames"]),
        dormant=archive["12"]["records"]["dormant"],refusal=denial,
        restore=active["restore"],peakFuel=max(r["peakFuel"] for r in plots["rows"]),handoff=handoff["state"],
        worstMeanRGB=max(d["meanAbsoluteRgb"] for d in diff))
    sections.append('<section><small>07 · Live plots</small><h2>Alder Bend</h2><p>128 plots with six project-defined profiles. '
        'The four wind and coating controls in row two use the same camera at tick 17.</p>'
        +''.join(tiles([("grove/screens/active/"+key,key.replace("control-","").capitalize()) for key in row])
             for row in [["winter","spring","summer","autumn"],["control-bare","control-rain","control-snowpack","control-wind"],
                         ["walker","foot-rest","vehicle","wheel-rest"]])+
        '<p><a href="grove/screens/active/capture.json">Browser observations</a> · <a href="live/results.json">Fuel test</a> · '
        '<a href="cells/stream.json">Streaming</a> · <a href="cells/handoff/change.json">Collider and navigation</a> · '
        '<a href="archive/128/travel.json">128 sleeping plots</a> · '
        '<a href="archive/128/moor.json">Capacity refusal</a> · '
        '<a href="grove/differences.json">Removal comparison</a></p></section>')
    save(base/"evidence.json",meta)
    profile=meta["landscapes"]["woodland"]["profiles"]["standard"]
    page="""<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Vegetation · Field studies</title>
<style>
*{box-sizing:border-box}body{margin:auto;max-width:1160px;padding:6vw 3vw;background:#101e1d;color:#e9ecdf;font:16px system-ui}
small{color:#b5cc94;font-size:13px;text-transform:uppercase;letter-spacing:.13em}
h1,h2{font:400 clamp(38px,7vw,84px)/1 Georgia,serif;margin:20px 0}h2{font-size:clamp(28px,5vw,55px)}
p{line-height:1.65;color:#b4c6bd;max-width:850px}a{color:#f1c585;text-underline-offset:4px}
section{border-top:1px solid #42514b;padding-top:2.5em;margin-top:3.5em}
img,video{display:block;width:100%}.grid{display:grid;grid-auto-flow:column;grid-auto-columns:1fr;gap:10px;margin-bottom:14px}
.grid a{text-decoration:none}span{font-size:14px;display:block;margin:.45em 0}table{border-collapse:collapse;font-size:13px;width:100%;font-variant-numeric:tabular-nums;white-space:nowrap}
td,th{padding:.6em;text-align:right;border-bottom:1px solid #42514b}th:first-child,td:first-child{text-align:left}
@media(max-width:700px){.grid{grid-auto-flow:row;grid-template-columns:repeat(2,1fr)}}
</style><small>OuterEngine · Vegetation 0.2.1</small><h1>Field studies</h1>
<p>Procedural plants from first branch to ecosystem. Every still comes from the browser game. The four clips follow a six-second ascent rendered as 90 fixed samples and encoded at 15 fps. Select any still for the full frame.</p>"""
    page+=''.join(sections)
    page+=f"""<section><small>08 · Performance</small><h2>Camera ascent</h2>
<p>Chromium {profile['browser']} · Browser WebGPU. The browser masks the adapter name.
Standard uses 1920 × 1080 and Compact uses 1280 × 720. The test samples 80 frames after 20 warm frames.
Times are milliseconds. CPU covers simulation and submission. GPU timestamps are joined to submitted frames when available.
The near and far shadow columns are medians. Memory is the renderer estimate in MiB.
The samples describe this run and do not establish a frame-rate guarantee.</p>
<div style="overflow-x:auto"><table><thead><tr><th>Capture</th><th>CPU 50 / 95</th><th>GPU 50 / 95</th><th>GPU n</th><th>Draws</th>
<th>Triangles</th><th>Shadows</th><th>Memory</th></tr></thead><tbody>{''.join(table)}</tbody></table></div>
<p><a href="evidence.json">Builds, hardware, plans, budgets and summary</a></p></section></html>"""
    (base/"index.html").write_text(page)
    print("Verified",base/"index.html")

if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("out",type=Path)
    render(ap.parse_args().out.resolve())
