"""Summarize an isolated qualification run. Missing observations stay explicit."""
from argparse import ArgumentParser
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys


def ensemble(directory,sdk,lock):
    private=os.environ.get("ENSEMBLE_PROOF")
    if not private:
        return None
    path=Path(private).resolve()
    def doc(name):
        return json.loads((path/(name+".json")).read_text())
    native,web,game=map(doc,("native","browser","ensemble"))
    assert native["package"]==web["package"]==game["package"]==lock
    assert game["sdk"]==sdk and game["build"]==web["build"]
    assert native["restored"] and native["replayed"] and "fuel" in native["rollback"]
    assert len(native["placements"])==240 and native["channels"]["emblems"]["used"]==576
    stats=dict(build=game["build"],package=lock,sdk=sdk,cap=native["cap"],rollback=True,
               seek=True,restore=True,subjects=240,soldiers=200,mounts=40,standards=4,profiles={})
    for mode in ("standard","compact"):
        v=web["profiles"][mode]
        rows=v["results"]
        track=v["track"]
        assert track["digest"]==track["repeat"]==native["frames"]["120"]==v["restore"]
        assert sum(r["count"]==240 for r in rows)>=3
        assert all(r["people"]==200 and r["mounts"]==40 and sum(r["counts"])==240
                   and r["motifs"]==[3,4,5,6] and r["digest"]==native["frames"][str(r["tick"])]
                   and r["error"]<.00005 and r["seat"]<.001 for r in rows)
        stats["profiles"][mode]=dict(worstJointM=max(r["error"] for r in rows),
            shots=[dict(tick=r["tick"],view=r["shot"],tiers=r["counts"],baked=0) for r in rows],
            stats=v["stats"],within=v["within"])
    if (path/"timing.json").exists():
        timing=doc("timing")
        assert timing["package"]==lock
        stats["timing"]={}
        for mode in ("standard","compact"):
            data=timing["plans"].get("ensemble/"+mode)
            if data:
                assert data["build"]==game["build"]
                stats["timing"][mode]={k:x for k,x in data.items() if k not in ("link","build")}
    # Keep source, actor identities, palette samples and images inside the
    # original proof. Only aggregate results may accompany the plugin report.
    (directory/"ensemble-summary.json").write_text(json.dumps(stats,indent=2,allow_nan=False)+"\n")
    return stats


def main(directory):
    def read(relative):
        file=directory/relative
        return json.loads(file.read_text()) if file.exists() else None
    def link(label,item):
        return f"[{label}]({item})" if (directory/item).is_file() else "unavailable"
    def value(x,unit=""):
        return "unavailable" if x is None else f"{x:.3f}{unit}"
    raw=read("measurements.json")
    if not raw:
        raise ValueError("Run tests/verify.py in a fresh directory first")
    sdk,package=raw["sdk"],raw["package"]
    before=read("sdk-after.json")
    home=Path(os.environ["ENGINE_HOME"])
    check=json.loads(subprocess.check_output([sys.executable,"-B",str(home/"scripts/plugin-sdk.py"),
        str(home),"--verify","--expect",sdk["sha256"]]))
    intact=before==sdk and check["sha256"]==sdk["sha256"]
    browser=read("browser.json") or {}
    rider=read("rider/courier.json")
    zero=read("zero-proof.json")
    cast=read("shadows.json")
    plans=read("film.json")
    channels=read("film-channels.json")
    transition=read("transition/comparison.json")
    muster=read("muster-results.json")
    split=read("independent-results.json")
    shots=read("visual.json")
    receipts={name:read(name+".json") for name in ("demo","baked","rider/rider","muster","independent","control")}
    bound=receipts["demo"] and receipts["demo"].get("stream",{}).get("bound")==2
    if browser:
        assert browser["build"]==receipts["demo"]["build"] and browser["baseline"]==receipts["baked"]["build"]
    table=[]
    statuses={}
    def fixture(name,ok,path,claim,complete=True):
        state="blocked" if ok is None or not complete else ("pass" if ok else "fail")
        statuses[name]=dict(result=state,evidence=path,observed=claim)
        table.append(f"| {name} | {state} | {link('Evidence',path)} · {claim} |")
    cook=raw["cook"]
    errors=[v["maxRestErrorM"] for v in cook["mapping"]]
    fixture("Irregular cape",max(errors)<=.001 and all(x["unmapped"]==0 for x in cook["mapping"]),
            "cook/report.json",f"98 and 122 faces, maximum rest error {value(max(errors)*1000,' mm')}")
    mass=raw["pressure"]["massKg"]
    fixture("Material and controls",abs(mass-.35)<.00035 and len(cook["stretch"])==4 and bool(raw["controls"]),
            "measurements.json",f"{value(mass,' kg')} with grain and map controls")
    contact=raw["rider"]["summary"]
    fixture("Courier",rider and contact["penetrationTicks"]==0 and contact["pinErrorM"]<.001
            and len(raw["rider"].get("parts",[]))==5 and all(not row["crossings"] for row in raw["rider"]["parts"]),
            "rider/contact.json",f"{contact['ticks']} ticks, max collar error {value(contact['pinErrorM']*1e6,' μm')}, "
            f"{contact['penetrationTicks']} sampled crossings")
    fixture("Collision",raw["folded"]["active"]["selfHits"]>0 and raw["crossing"]["capsule"]["swept"]>0
            and raw["exhaustion"]["exhausted"],"measurements.json",
            "Self-contact, high-speed capsule, ledge, terrain and contact limit")
    impulse=raw["transfer"]["impulseErrorNs"]
    fixture("Sail and wind",bool(raw["wind"]["equivalent"]) and impulse<1e-5,
            "measurements.json",f"External vector override, hull impulse error {impulse:.3g} N·s")
    gap=max(raw["seams"]["gapsM"])
    fixture("Seams",gap>.04 and raw["seams"]["automatic"]["count"]==3,"measurements.json",
            f"Three released segments with {value(gap,' m')} largest opening")
    equal=transition and all(a["observed"]==b["observed"] for a,b in zip(transition["transition"],transition["control"]))
    fixture("Independent panels",equal and raw["crossing"]["hole"]["hits"]==0,
            "transition/comparison.json","One owner unloaded at tick 10. Three surviving histories compared.")
    fixture("Baked fallback",zero and browser.get("baked") and all(not x["passes"] for x in browser["baked"]),
            "zero-proof.json","No plugin passes, bindings or allocations. Both baked silhouettes move.")
    fixture("Isolation",intact and "status 77" in raw["rider"]["unavailable"] and bool(raw["package"]["denied"])
            and not raw["cosmetic"]["available"],"measurements.json","Read grants, input limits, joint and kit integrity")
    rendered=browser.get("player") and all(x["restored"] and x["seek"] for x in browser["profiles"].values())
    fixture("Gameplay and streams",rendered and bound,"browser.json","Independent exports, keyed commands, restore and seek")
    complete=(channels and cast and plans and set(channels)==set(plans)=={"24","60"})
    matches=complete and all(len(rows)==27 for rows in channels.values()) and all(
        a["time"]==b["time"]==c["time"] and a["maskSha256"]==b["maskSha256"] and c["added"]>500
        for a,b,c in zip(channels["24"],channels["60"],cast["rows"]))
    fixture("Cinema and replay",matches,"film-channels.json",
            "Cross-rate object masks, normals, motion, depth and paired overhead shadow control",complete)
    full=bool(muster and split and all(set(entry["profiles"])=={"standard","compact"} for entry in [muster,split]))
    parities=full and all(p["route"]["digest"]==p["route"]["unrendered"]
        for scene in [muster,split] for p in scene["profiles"].values())
    fixture("200 wearers",parities,"muster-results.json",
            "Four live standards, grouped and independent roots, two cameras and a render-free control",full)
    battle=ensemble(directory,sdk,package["package"])
    reference="ensemble-summary.json"
    if battle:
        modes=battle["profiles"]
        worst=max(v["worstJointM"] for v in modes.values())
        fixture("Four Banners",True,reference,"200 soldier and 40 mount garments, four printed standards. "
                f"Max joint error {value(worst*1e6,' μm')}. Both camera paths matched headless and restored digests.")
        missed=any(not all(v["within"].values()) for v in modes.values())
        cases=battle.get("timing",{})
        missed|=any(row["failures"] for row in cases.values())
        complete=len(cases)==2 and all(row["warm"]==row["cold"]==5 and row["cost"] is not None
                                      and all(s>=58 for s in row["warmDuration"]) for row in cases.values())
        fixture("Four Banners timing",False if missed else (True if complete else None),reference,
                "Short moving-camera diagnostic and separate player startup, frame and GI protocol. "
                "Five full cold and warm trials per profile are required.")
    else:
        fixture("Four Banners",None,reference,"No private game proof was supplied for this run.")
    levels=[read("levels/"+mode+"/frames.json") for mode in ("standard","compact")]
    if all(levels):
        low,high=levels[0]["frames"][:2]
        good=all(row["frames"][0]["sum"]==row["frames"][1]["sum"]==row["frames"][-1]["sum"]
             and row["frames"][0]["part"]["lod"]=="coarse" and row["frames"][1]["part"]["lod"]=="fine"
             and all(frame["coverage"]>1200 for frame in row["frames"]) for row in levels)
        fixture("Projected model detail",good,"levels/standard/frames.json",
                f"{low['valid']} mapped vertices. Standard coverage {low['coverage']:,} to {high['coverage']:,} pixels.")
    else:
        fixture("Projected model detail",None,"levels/lod.json","Missing coarse and fine browser proof.")
    summary=[]
    archive=[]
    for key in ("baked","demo","muster","independent"):
        for profile in ("standard","compact"):
            path=f"performance/{key}/{profile}/summary.json"
            rows=read(path)
            if not rows:
                continue
            assert all(row["build"]==receipts[key]["build"] for row in rows)
            valid=[row for row in rows if row["metrics"] and row["result"]!="error"]
            warm=[row["metrics"] for row in valid if row["kind"]=="warm"]
            cold=[row["metrics"] for row in valid if row["kind"]=="cold"]
            gi=[row["metrics"] for row in valid if row["kind"]=="gi"]
            def worst(label,samples=warm):
                data=[x.get(label) for x in samples]
                return max(data) if data and None not in data else None
            results={row["result"] for row in rows}
            result="fail" if results.intersection(["error","fail"]) else (
                "pass" if results=={"pass"} and warm and gi and cold else "blocked")
            archive.append(dict(project=key,profile=profile,measurements=rows,result=result))
            summary.append("| " + " | ".join([link(key,path),profile,result,
                f"{len(cold)} / {len(warm)}",value(worst("firstMs",cold)),value(worst("p95")),
                value(worst("p99")),value(worst("simulation")),value(worst("vm")),
                value(worst("gpu")),value(worst("gi",gi)),str(worst("gpuBytes") or "—"),
                str(worst("wasm") or "—")])+" |")
    platform=archive[0]["measurements"][0] if archive else {}
    machine=platform.get("machine","unavailable")
    agent=platform.get("browser","unavailable")
    lines=["# Cloth qualification","",f"Run on {machine} with Chromium {agent}.",
           f"SDK {sdk['release']} · `{sdk['sha256']}`",f"Package {package['version']} · `{package['package']}`",
           f"Wasm · `{package['wasmSha256']}` · {package['wasmBytes']:,} bytes","",
           "## Functional evidence","","| Fixture | Result | Observation |","| --- | --- | --- |",*table,"",
           "## Performance","",
           "Standard uses 1920 × 1080. Compact uses 1280 × 720. Times are milliseconds. "
           "The table lists the worst measured warm p95 in each column except p99 and cold start. "
           "GI uses matched complete and direct-light frames. GPU and Wasm columns are distinct peak byte estimates. "
           "The detailed reports retain observations and limits for each trial.","",
           "| Player | Profile | Result | Cold / warm | Start | p95 | p99 | Tick | VM | GPU | GI | GPU bytes | Wasm bytes |",
           "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",*summary,"",
           f"Private solver state is 65,536 bytes. GPU declaration is {package['gpu']['bytes']:,} bytes. "
           f"The four-panel test consumed up to {raw['concurrent']['peakFuel']:,} fuel per hook. "
           "Full driver-private memory, thermal conditions and display scanout are unavailable."]
    if battle:
        lines+=["","### Four Banners","",
                "The private project keeps its own game logic and original roster. Live, reduced and procedural "
                "counts describe 240 cosmetic items. Four additional standards run their physical solver at every distance.",
                "","| Mode | View | Tick | Live | Reduced | Procedural | Baked |",
                "| --- | --- | --- | --- | --- | --- | --- |"]
        for mode,details in battle["profiles"].items():
            for r in details["shots"]:
                lines.append("| "+" | ".join([mode,r["view"],str(r["tick"])]+[str(x) for x in r["tiers"]]+["0"])+" |")
        lines+=["","A 120-tick camera tour recorded tier changes before repeating the track without GPU reads. "
                "Intervals measure consecutive browser callbacks. A separate full player protocol measures the scheduler.","",
                "| Mode | Tick p95 | Encode p95 | Frame p95 / p99 | Tier switch ticks |",
                "| --- | --- | --- | --- | --- |"]
        for mode,details in battle["profiles"].items():
            r=details["stats"]
            lines.append("| "+" | ".join([mode,value(r["tick"]),value(r["encode"]),
                     value(r["p95"])+" / "+value(r["p99"]),", ".join(map(str,r["switches"]))])+" |")
        for mode,r in battle.get("timing",{}).items():
            worst=r["worst"]
            lines+=["",f"{mode} · {r['cold']} cold and {r['warm']} warm player trials. "
                    f"Median first accepted input {value(r['acceptedMedian'],' ms')}. "
                    f"Worst p95 / p99 {value(worst['p95'])} / {value(worst['p99'],' ms')}. "
                    f"GPU {value(worst['gpu'],' ms')}. GI {value(r['cost'],' ms')}. "
                    f"Frames above 50 / 100 ms · {r['slow50']} / {r['slow100']}."]
    controls=read("cost-controls/measurements.json")
    if controls:
        assert controls["lock"]==package["package"]
        lines+=["","### CPU controls","","Raw one-tick calls without rendering. Two orders with 45 warm-up ticks each on "
                +controls["cpu"]+". "+link("Raw intervals","cost-controls/measurements.json"),"",
                "| Project | Samples | Median | p95 | p99 |","| --- | --- | --- | --- | --- |"]
        for name,row in controls["summary"].items():
            lines.append("| "+" | ".join([name,str(row["n"])]+[value(row[k]) for k in ("p50","p95","p99")])+" |")
    if (directory/"TIMING.md").exists():
        lines+=["",link("Player and rendering timings","TIMING.md")]
    fuel=read("fuel.json")
    if fuel:
        assert fuel["package"]==package["package"]
        lines+=["","### Metered hook fuel","","| Panel | Min | Median | p95 | Peak |",
                "| --- | --- | --- | --- | --- |"]
        for name,row in fuel["cases"].items():
            lines.append("| "+name+" | "+" | ".join(f"{x:,}" for x in row["fuel"].values())+" |")
        lines+=["",link("Raw costs","fuel.json")+" include host calls, transferred bytes and separate command costs."]
    if full:
        lines+=["","### Density and uploads","",
                "| Project | View | Live | Reduced | Distant procedural | Baked |",
                "| --- | --- | --- | --- | --- | --- |"]
        for title,scene in (("muster",muster),("independent",split)):
            for shot in scene["profiles"]["standard"]["shots"]:
                file="frames/standard-"+title+"-"+shot["name"]+".png"
                lines.append("| "+" | ".join([title,link(shot["name"],file)]+
                    [str(shot[k]) for k in ("live","reduced","procedural","baked")])+" |")
        channels_used=raw["muster"]["channels"]
        uploaded=sum(channels_used[key]["used"] for key in ("deformation","garments","scatterMap","cloth","emblems"))
        lines+=["",f"{uploaded:,} bytes of used GPU input per tick in the 200-wearer scene, "
                "excluding uniforms, alignment and staging. Four physical standards remain active at all distances. "
                "No compatible damaged garment clip was supplied. The far tier used procedural motion."]
    lines+=["","## Visual review","",
            " · ".join(link(name,"frames/"+file+".png") for name,file in [
                ("Intact","standard-intact"),("Partial cut","standard-stitches"),("Torn","standard-torn"),
                ("Fitted","standard-fit"),("Baked","baked-42"),("Constraints","player-constraints"),
                ("Shadows","shadow-87"),("Control","no-casters-87")]),
            "",link("Courier","rider/frames/courier-111.png")+" · "+
            link("Five proxy surfaces","rider/silhouette.json")+" · "+link("Review gallery","review.html")]
    if plans:
        lines.append(" · ".join(link(rate+" fps","blank/.engine/films/"+plan["plan"]+"/contact.png")
                                for rate,plan in plans.items()))
    if shots:
        assert shots["build"]==receipts["demo"]["build"]
        lines.extend(["",*shots["notes"]])
    else:
        lines+=["","Manual visual review has not been recorded."]
    lines+=["","## Source projects",""]
    for name,doc in receipts.items():
        if doc:
            lines.append(f"- {link(name,name+'.json')} · `{doc['build']}`")
    (directory/"REPORT.md").write_text("\n".join(lines)+"\n")
    evidence={str(item.relative_to(directory)):sha256(item.read_bytes()).hexdigest()
              for folder in ("","frames","rider","rider/frames","transition","cook","levels/standard","levels/compact","cost-controls")
              for item in (directory/folder).glob("*")
              if item.is_file() and item.suffix in (".json",".png",".md",".html") and item.name!="proof.json"}
    (directory/"proof.json").write_text(json.dumps(dict(sdk=sdk,package=package,
        fixtures=statuses,plans=archive,integrity=evidence),indent=2,allow_nan=False)+"\n")
    print(directory/"REPORT.md")


if __name__=="__main__":
    parser=ArgumentParser(description=__doc__)
    parser.add_argument("directory",type=Path)
    main(parser.parse_args().directory.resolve())
