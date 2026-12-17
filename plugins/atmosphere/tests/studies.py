"""Verify the additional presentation tests and build a static evidence reader."""
from argparse import ArgumentParser
from hashlib import sha256
from html import escape
from pathlib import Path
import json

STYLE="""
:root{color-scheme:dark;background:#0e1920;color:#edf6f9;font:16px/1.6 system-ui,sans-serif}
body{margin:auto;padding:40px 5vw 10vh;max-width:1230px}
h1,h2,h3{line-height:1.12;font-weight:480;text-wrap:balance}
h1{font-size:clamp(42px,6vw,87px);margin:.27em 0}
h2{font-size:clamp(28px,3.2vw,47px);margin:.25em 0 .6em}
h3{font-size:23px;margin:1.3em 0 .5em}
p{max-width:83ch;color:#cadbe2}
a{color:#8bded4;text-underline-offset:.22em}
section{margin-top:58px;padding-top:32px;border-top:1px solid #30505a}
small{color:#fbc478;font:600 12px/1.7 system-ui;letter-spacing:.15em;text-transform:uppercase}
.grid{display:grid;gap:16px;grid-template-columns:repeat(auto-fit,minmax(min(400px,100%),1fr));margin:20px 0}
.three{grid-template-columns:repeat(auto-fit,minmax(min(320px,100%),1fr))}
figure{margin:0;min-width:0}img{width:100%;height:auto;display:block;border-radius:8px}
figcaption{font-size:14px;color:#bad6db;padding:6px 0}
.scroll{overflow:auto;margin-top:20px}
table{font-variant-numeric:tabular-nums;border-collapse:collapse;width:100%;font-size:14px}
td,th{text-align:left;border-bottom:1px solid #27404a;white-space:nowrap;padding:8px}
th{color:#f3ce95;font-weight:500}
code{overflow-wrap:anywhere;font-size:13px}
.pair{position:relative;overflow:hidden;aspect-ratio:16/9;border-radius:8px}
.pair img{position:absolute;inset:0}
.pair img+img{clip-path:inset(0 47% 0 0)}
.pair b{position:absolute;top:0;bottom:0;left:53%;border-left:2px solid #fff}
label{display:flex;align-items:center;gap:1em;color:#b6d4d8;font-size:14px}
input{flex:1;accent-color:#eeae64;min-width:3em;height:35px}
"""
def build(root):
    def read(name):
        return json.loads((root/(name+".json")).read_text())
    def checked(name,digest):
        assert sha256((root/name).read_bytes()).hexdigest()==digest,name
    def link(name,text):
        assert (root/name).is_file(),name
        return f'<a href="{name}">{text}</a>'
    def tile(name,caption):
        path=name+".png"
        return '<figure>'+link(path,f'<img loading="lazy" src="{path}" alt="{escape(caption)}">')+'<figcaption>'+escape(caption)+'</figcaption></figure>'
    def pair(base,active,alt):
        assert all((root/(key+".png")).is_file() for key in (base,active))
        return (f'<article><div class="pair"><img src="{active}.png" alt="{alt} with weather"><img src="{base}.png" alt="{alt} baseline"><b></b></div>'
                '<label>Baseline<input type="range" min="0" max="100" value="53" aria-label="Position comparison divider">Weather</label></article>')
    def table(headers,rows):
        return '<div class="scroll"><table><thead><tr>'+''.join(f'<th>{x}</th>' for x in headers)+'</tr></thead><tbody>'+''.join(
          '<tr>'+''.join(f'<td>{x}</td>' for x in row)+'</tr>' for row in rows)+'</tbody></table></div>'
    results=read("weather")
    field=read("field")
    assert all(v["status"]=="pass" for v in field["checks"].values())
    primary=results["harbour"]["active"]
    manifest=primary["inputs"]["manifest"]
    assert field["checks"]["installed"]["manifestSha256"]==manifest==read("light/bank")["manifest"]
    report={"manifest":manifest,"sdk":primary["inputs"]["pin"],"player":primary["player"],
            "package":primary["profiles"]["standard"]["installed"]["digest"],
            "field":list(field["checks"]),"particles":[],"cloud":{},"offline":{}}
    out=['<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">'
         '<title>Atmosphere · Weather studies</title><style>'+STYLE+'</style><body><main>'
         '<small>PsychoEngine • Atmosphere • WebGPU</small><h1>Weather studies</h1>'
         '<p>Two locations, one installed package. Drag the dividers to compare matched views from the clean and active games. Select any still for the original render.</p>']
    def section(num,title):
        out.append(f'<section><small>{num}</small><h2>{title}</h2>')
    proof=[]
    for name,folder,heading,idx in [("harbour","breakwater","Breakwater","01"),("mountain","pass","Pine Pass","02")]:
        record=results[name]
        active=record["active"]
        bases=folder+"/baseline/standard/"
        frames=folder+"/active/standard/"
        section(idx+" · "+name,heading)
        out.append(pair(bases+"storm",frames+"storm",heading+" at tick 540"))
        out.append('<div class="grid three">'+''.join(
             tile(frames+k,label) for k,label in [("exposed","Exposed · T540"),("sheltered","Under cover · T492"),("deck","Receiving surface · T690")])+'</div>')
        rows=[]
        for sample in active["samples"]:
            s=sample["sample"]
            rows.append((sample["tick"],s["tick"],*(f'{s[k]:.3f}' for k in ("rain","snow","wetness","standing","snowCover")),
                         f'{s["mean"][0]:+.2f}'))
        out.append(table(["Game tick","Field tick","Rain","Snow","Wetness","Standing","Snow cover","Mean X · m/s"],rows))
        out.append('<p>The game reads the prior committed field. '+link(folder+"/active.json","Recording and samples")+' · '+
                   link(folder+"/active/live.json","Live attachment")+' · '+link(folder+"/active/recovery.json","Graphics recovery")+'</p></section>')
        proof.append((heading,"Live and replay","Pass",f'{len(record["live"])} live captures, matched replay and recovery'))
        for quality in ("standard","compact"):
            r=record["matched"][quality]
            assert r["identical"]==r["images"]
            proof.append((heading,"Uninstall · "+quality,"Pass",str(r["images"])+" matched control images"))
    section("02A · Ground contact","Airborne and sheltered particles")
    rows=[]
    for folder,lanes in [("breakwater",[(0,"Rain",.9),(2,"Hail",.05)]),("pass",[(1,"Snow",.88)])]:
        for quality in ("standard","compact"):
            name=folder+"/active/"+quality+"/frames"
            frames=read(name)["frames"]
            by_id={r["id"]:r for r in frames}
            exposed=by_id["exposed"]
            for lane,kind,amount in lanes:
                gauge=exposed["receivers"][0][9+lane]
                indoor=exposed["receivers"][2][9+lane]
                assert abs(gauge-amount)<.0001 and indoor==0
                airborne,impacts,visible=[exposed["stats"][lane+delta] for delta in (0,3,28)]
                rejected=max(f["stats"][lane+6] for f in frames)
                assert min(airborne,impacts,rejected,visible)>0
                assert all(f["stats"][14]==0 for f in frames)
                report["particles"].append(dict(place=folder,quality=quality,kind=kind,field=gauge,
                       protected=indoor,airborne=airborne,impacts=impacts,visible=visible,
                       peakRejected=rejected,coveredImpacts=0))
                rows.append((kind,link(name+".json",quality),f'{gauge:.2f}',indoor,
                             airborne,impacts,visible,rejected))
                proof.append((kind,quality,"Pass","Open impacts and zero covered impacts"))
    out.append(table(["Type","Profile","Open","Covered","Airborne","Impacts","Visible","Rejected peak"],rows))
    out.append('<p>The first two values are field intensities at the receiving planes. The remaining columns count cosmetic particles. The open camera is at tick 540. Rejected peak is the largest number of blocked attempts across all study frames. Every frame had zero impacts at the covered site.</p></section>')
    section("03 · Cloud volume","From below to clear air")
    out.append('<p>The harbour bank is frozen at tick 2. Sun and moon passes share the same pose. The shader measures optical depth, transmittance, projected shadow, range and linear cloud radiance on eight pairs of scanlines.</p>')
    raw=read("light/bank")
    for q in ("standard","compact"):
        origin="light/"+q+"/"
        data=read(origin+"study")
        assert data["build"]==raw["build"]
        items=data["samples"]
        for key,x in items.items():
            checked(origin+key+".png",x["png"])
            assert x["digest"]==next(row["digest"] for row in raw["observations"] if row["tick"]==x["tick"])
        rows=[]
        for k in ["below","climb","inside","high","above","exit"]:
            day,night=(items[time+"-"+k] for time in ("day","moon"))
            assert day["optics"]["primary"]=="sun" and night["optics"]["primary"]=="moon"
            m=day["metrics"]
            assert m["depth"]==night["metrics"]["depth"]
            if q=="standard" and k!="high":
                out.append('<div class="grid">'+''.join(tile(origin+t+"-"+k,k.capitalize()+" · "+t)
                                                      for t in ("day","moon"))+'</div>')
            rows.append((k.capitalize(),m["n"],f'{m["depth"]["mean"]:.3f}',f'{m["depth"]["sd"]:.3f}',
                         f'{m["through"]["mean"]:.3f}',f'{m["shadow"]["max"]:.3f}',
                         f'{day["color"]["b"]["mean"]:.4f}',f'{night["color"]["b"]["mean"]:.4f}'))
        before,after=[items[key] for key in ("day-inside","return-cut")]
        assert before["png"]==after["png"]
        record=dict(inside=before["metrics"],cut=after["png"],
                    refresh={key:x["cache"][-2:] for key,x in items.items()})
        report["cloud"][q]=record
        proof.append(("Seeded bank",q,"Pass",str(len(items))+" readbacks, identical cut return"))
        out.append('<h3>'+link(origin+"study.json",q.capitalize())+'</h3>')
        out.append(table(["View","Samples","Depth","Depth SD","Through","Shadow max","Blue · day","Blue · moon"],rows))
    out.append("</section>")
    section("04 · Editing","Shape and light reuse")
    out.append('<div class="grid three">'+''.join(tile("light/standard/"+k,l) for k,l in [
        ("before","Bank at rest"),("move","Moved 89 m"),("erode","Erosion increased")])+'</div>')
    images=read("light/standard/study")["samples"]
    rows=[]
    for key in ["before","move","erode","restore","deform","drift","freeze","home"]:
        x=images[key]
        rows.append((key,x["tick"],x["bank"][4],f'{x["bank"][13]:.2f}',f'{x["bank"][15]:.2f}',
                     *x["cache"][-2:],f'{x["metrics"]["depth"]["mean"]:.3f}'))
    out.append(table(["Edit","Tick","X · m","Erosion","Deform","Shape rebuild","Relight","Mean depth"],rows))
    out.append('<p>Translation reused density and lighting. An erosion change rebuilt both. A camera cut can also refresh lighting when the primary intensity changes with observer altitude. The same camera rendered an identical PNG on return from the alternate lighting pass.</p></section>')
    section("05 · Offline","One simulation, three frame rates")
    rows=[]
    for place in ("breakwater","pass"):
        rootpath=place+"/active/"
        report["offline"][place]={}
        for stem in ("weather","flight"):
            results_by_rate={}
            for hz in (24,30,60):
                prefix=rootpath+stem+("" if hz==30 else "-"+str(hz))
                replay=read(prefix+"-replay")
                preview=read(prefix+"-preview")
                checked(prefix+"-offline.png",replay["sheetSha256"])
                item=replay["audit"]
                assert item["valid"] and item["differences"]==0
                assert preview["eventHash"]==item["events"] and preview["stateHash"]==item["stateHash"]
                results_by_rate[hz]=(item["stateHash"],item["events"],item["eventCount"],
                                     item["compared"],replay["ticks"])
                rows.append((place.title(),stem,link(prefix+"-offline.png",str(hz)+" fps"),
                            f'{preview["temporal"]} × {preview["spatial"]}',item["compared"],
                            item["eventCount"],link(prefix+"-replay.json",item["events"][:14])))
            assert results_by_rate[24]==results_by_rate[30]==results_by_rate[60]
            report["offline"][place][stem]=results_by_rate[30]
        out.append('<div class="grid">'+''.join(tile(rootpath+stem+"-24-offline",place.title()+" · "+stem+" · 24 fps")
                                                for stem in ("weather","flight"))+'</div>')
    out.append(table(["Place","Take","Contact sheet","Temporal × spatial","States","Events","Event hash"],rows))
    out.append('<p>The 30 fps shot keeps a continuous camera timeline. The 24 and 60 fps sequences cut to the same source ticks with a 180° shutter. Each row audits the complete take, including the ticks outside the selected frames.</p></section>')
    section("06 · Synchronized sound","A single thunder cue")
    rows=[]
    for place in ("breakwater","pass"):
        records=[]
        for hz in (24,60):
            name=place+"/active/thunder-"+str(hz)
            x=read(name)
            ledger=x["ledger"]
            cue=ledger["rows"][0]
            wav=place+"/blank/"+x["root"]+"/mix.wav"
            checked(wav,x["sha256"])
            assert ledger["total"]==1 and x["repeated"]["rows"]==ledger["rows"]
            assert cue["sample"]==1600 and ledger["samples"]==4000
            assert ledger["maxDriftSamples"]==ledger["clipped"]==0
            records.append((x["sha256"],cue["sample"],cue["sourceTick"]))
            rows.append((place.title(),link(name+".json",str(hz)+" fps"),cue["sourceTick"],cue["frame"],
                         cue["sample"],cue["inFrame"],link(wav,x["sha256"][:14])))
        assert records[0]==records[1]
        report["offline"][place]["pcm"]=records[0]
    out.append(table(["Place","Cues","Source tick","Film frame","Sample","In frame","WAV hash"],rows))
    out.append('<p>Each in-engine master covers five game ticks at 48 kHz. Trigger timing and WAV bytes agree at both rates. Repeated frame selections return one cue. The separate 343 m test exercises a delay of exactly 60 ticks.</p></section>')
    section("07 · Cost","Recorded workload")
    rows=[]
    for label,vers in [("Harbour · off",results["harbour"]["baseline"]),
                       ("Harbour · on",primary),("Harbour · upper",results["upper"]),
                       ("Mountain · off",results["mountain"]["baseline"]),
                       ("Mountain · on",results["mountain"]["active"])]:
        for quality,profile in vers["profiles"].items():
            w=profile["workload"]
            assert w["warm"]==18 and w["frames"]==48
            def timing(resource):
                x=w["timingMs"][resource]
                return f'{x["p50"]:.2f} / {x["p95"]:.2f}' if x["p50"] is not None else "Unavailable"
            rows.append((label,quality,f'{profile["width"]} × {profile["height"]}',
                         profile.get("layers",0),timing("cpu"),timing("gpu"),
                         w["timingMs"]["gpu"]["samples"],f'{w["peakBytes"]/1048576:.2f}'))
    out.append(table(["Preset","Profile","Resolution","Layers","CPU ms","GPU ms","GPU n","Peak MiB"],rows))
    dev=primary["profiles"]["standard"]["device"]
    details=primary["samples"][-1]["budget"]
    out.append(f'<p>{escape(dev["adapter"]["vendor"])} · {escape(dev["adapter"]["arch"])} · {escape(dev["browser"].split()[-2])}. '
          'Timing cells report median and p95 over 48 frames after 18 warm-up frames. CPU covers simulation and submission. Memory is a frame estimate. The adapter model was unavailable. Shared-device load can change these results.</p>')
    out.append(f'<p>At field tick {details["tick"]}, the guest reported {details["hostCalls"]} host calls, '
               f'{details["climateBytes"]:,} climate bytes and {details["stormBytes"]+details.get("travelBytes",0):,} presentation bytes. '
               f'The second layer is an explicit benchmark request. Standard rendered two layers. Compact retained one. A sustained project frame budget has yet to be certified.</p></section>')
    section("08 · Verification","Evidence and limits")
    proof.extend([("Field",k,"Pass",link("field.json","Native checks")) for k in report["field"]])
    proof.extend([("Cinema",k.title(),"Pass","Matched full replay and PCM") for k in report["offline"]])
    out.append(table(["Fixture","Study","Result","Evidence"],proof))
    out.append('<p>The figures show in-engine output. Cloud texture, silhouette readability, storm motion and material appearance remain visual review items. The cross-package consumer study is separate. This report covers the examples and the weather package in isolation.</p>')
    out.append('<p>'+link("weather.json","Combined observations")+" · "+link("direction.json","Weather direction")+
               " · "+link("light/bank.json","Controlled cloud edits")+"</p>")
    for key in ("manifest","sdk","player","package"):
        out.append(f'<p>{key.upper()}<br><code>{report[key]}</code></p>')
    out.append('''</section></main><script>
for(const range of document.querySelectorAll('input[type="range"]')){
 const pane=range.closest('article'),mask=pane.querySelector('img+img'),line=pane.querySelector('b')
 range.oninput=()=>{mask.style.clipPath='inset(0 '+(100-range.value)+'% 0 0)';line.style.left=range.value+'%'}
}
</script></body></html>''')
    (root/"studies.json").write_text(json.dumps(report,indent=2)+"\n")
    (root/"index.html").write_text("\n".join(out))
    print("Verified",root/"index.html")


if __name__=="__main__":
    parser=ArgumentParser()
    parser.add_argument("out",type=Path)
    build(parser.parse_args().out.resolve())
