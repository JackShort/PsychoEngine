"""Render a self-contained index for the unmodified SDK captures."""
from html import escape
import json,sys
from pathlib import Path
base=Path(sys.argv[1]).resolve()
def read(name):
 return json.loads((base/(name+".json")).read_text())
raw=read("measurements")
demo=read("demo")
cast=read("shadows")
frame=read("film-channels")
films=read("film")
plans={k:f"blank/.engine/films/{v['plan']}" for k,v in films.items()}
rider=read("rider/contact")["summary"]
profiles=read("browser")["profiles"]
sources={
 "Sail": ["Intact","Middle stitches","Open seam","Deck shadow","Cast disabled"],
 "Cloak": ["Fitted","Unfastened","Approach","Turn","At speed","Release","After rebase"],
 "Inspection": ["Pins","Structural links","Contact","Strain","Density","Shaded"],
 "Scale": ["Overview","Approach","Mounted actor","Return"],
 "Fallback": ["Live wide","Baked wide","Live close","Baked close"]
}
views=[]
def pictures(kind,names,files,meta):
 rows=[]
 for label,file,info in zip(names,files,meta):
  if "{mode}" in file:
   for mode in ["standard","compact"]:
    assert (base/file.format(mode=mode)).exists(),file
  else:assert (base/file).exists(),file
  rows.append((label,file,info))
 assert len(rows)==len(names)
 views.append((kind,rows))
pictures("Sail",sources["Sail"],["frames/"+name+".png" for name in [
 "{mode}-intact","{mode}-stitches","{mode}-torn","shadow-87","no-casters-87"]],
 ["Tick 42 · 54 linked vertices","Tick 70 · segments 3, 4 and 5",
  "Tick 109 · eight open segments","Tick 87.5 · overhead control camera",
  "Tick 87.5 · two Visual.castsShadow flags disabled"])
pictures("Cloak",sources["Cloak"],["frames/{mode}-fit.png","frames/{mode}-release.png"]+
 [f"rider/frames/courier-{tick}.png" for tick in [22,66,111,181,232]],
 ["Tick 144 · capsule contact","Tick 181 · released clasp"]+
 [f"Tick {tick} · skeletal courier" for tick in [22,66,111,181,232]])
pictures("Inspection",sources["Inspection"],["frames/player-"+name+".png" for name in [
 "pins","constraints","contact","strain","density","cloth"]],
 ["Live player · G cycles the inspection view"]*6)
shots=read("independent-results")["profiles"]["standard"]["shots"]
pictures("Scale",sources["Scale"],["frames/{mode}-independent-"+x["name"]+".png" for x in shots],
 [f"{x['live']} near · {x['reduced']} reduced · {x['procedural']} procedural · 4 live standards" for x in shots])
pictures("Fallback",sources["Fallback"],["frames/"+name+".png" for name in [
 "{mode}-intact","baked-42","{mode}-fit","baked-144"]],
 ["Tick 42 · public deformation streams","Tick 42 · core clips only","Tick 144 · public deformation streams","Tick 144 · core clips only"])
facts=[
 ("Collar error",f"{1e6*rider['pinErrorM']:.2f} µm","232 simulated poses"),
 ("Surface mapping",str(raw["cook"]["mapping"][0]["unmapped"])+" missed","208 cape vertices"),
 ("Tear width",f"{raw['replay']['widthCm']} cm","At tick 109"),
 ("Deck shadows",f"{min(x['added'] for x in cast['rows']):,}+ px","Overhead control"),
 ("Film samples","27 pairs","24 and 60 fps")]
tile="".join(f'<article><h3>{escape(tag)}</h3><strong>{escape(val)}</strong><span>{escape(detail)}</span></article>' for tag,val,detail in facts)
measures={str(k):[dict(frame=x["frame"],time=x["time"],subject=x["subject"],gap=x["gapPixels"],
 depth=round(x["depth_m"],3),motion=round(x["p95Motion_px"],3),shadow=cast["rows"][x["frame"]]["added"]) for x in entries] for k,entries in frame.items()}
source=r'''<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<link rel="icon" href="data:,"><title>Cloth · review</title>
<style>
:root{color-scheme:dark;--body:#111e21;--card:#17292d;--line:#35484c;--type:#e8edeb;--dim:#9fb7b5;--gold:#edc789}
*{box-sizing:border-box}body{margin:0;background:var(--body);color:var(--type);font:16px/1.5 system-ui,sans-serif}
main{width:min(calc(100% - 36px),1150px);margin:48px auto}small,h3{font:600 .78rem/1.5 ui-monospace,monospace;text-transform:uppercase;letter-spacing:.1em;color:var(--gold)}
h1,h2{font:400 clamp(38px,5vw,62px)/1.14 Georgia,serif;margin:12px 0}h2{font-size:34px}
p{max-width:80ch;margin:10px 0;color:var(--dim)}
#evidence{display:grid;grid-template-columns:repeat(auto-fit,minmax(175px,1fr));gap:1px;margin:25px 0;background:var(--line);border:1px solid var(--line)}
article{background:var(--card);padding:18px}h3{margin:0;font-size:.68rem}strong{display:block;font-size:26px;font-weight:500;margin:5px 0}article span,figcaption,#meta{font-size:.87rem;color:var(--dim)}
.row{display:flex;gap:8px;flex-wrap:wrap;align-items:center;justify-content:space-between}
nav,.control{display:flex;gap:6px;flex-wrap:wrap}button,select{color:var(--type);background:var(--card);border:1px solid var(--line);font:inherit;padding:8px 14px;border-radius:5px;cursor:pointer}
button:hover,select:hover{border-color:var(--gold)}button[aria-pressed=true]{background:var(--gold);border-color:var(--gold);color:#142123}
button:focus-visible,select:focus-visible,input:focus-visible{outline:3px solid #bbe8e0;outline-offset:2px}
figure{margin:16px 0}figcaption{margin:8px 0}img{display:block;max-width:100%;margin:auto}figure img{width:100%;height:auto;background:#081216}
#views button{padding:6px 12px;font-size:14px}section{margin:36px 0 16px;border-top:1px solid var(--line);padding-top:28px}
#projectors{display:grid;grid-template-columns:1fr 1fr;gap:14px}#projectors figure{background:var(--card)}#projectors figcaption{padding:0 12px}
input[type=range]{accent-color:var(--gold);flex:1;min-width:100px}a{color:var(--gold);text-underline-offset:4px}
code{overflow-wrap:anywhere}footer{border-top:1px solid var(--line);padding-top:20px;margin:32px 0}
@media(max-width:650px){#projectors{grid-template-columns:1fr}main{margin:20px auto}#evidence{grid-template-columns:repeat(2,minmax(0,1fr))}article{padding:10px}strong{font-size:21px}}
</style><body><main><small>OuterEngine / Cloth CLOTHVERSION / private build</small>
<h1>Windward</h1><p>Review the stitched sail, rider’s cloak and 200-wearer formation on the same portable simulation. The captures below come directly from the exported games and the in-engine film renderer.</p>
<div id="evidence">TILE</div>
<div class="row"><nav id="sets" aria-label="Scene"></nav>
<select id="profile" aria-label="Quality"><option value="standard">Standard</option><option value="compact">Compact</option></select></div>
<figure><a id="full"><img id="shot"></a><figcaption id="caption"></figcaption></figure>
<nav id="views" aria-label="Capture"></nav>
<section><small>In-engine cinematics</small><h2>One take, two shutter plans</h2>
<p>Scrub the three nine-frame shots. Each pair shows the same simulation time. The faster plan uses a single sample. The slower plan integrates three temporal samples.</p>
<div id="projectors"><figure><img id="left" alt="24 fps film still"><figcaption>24 fps · three samples</figcaption></figure>
<figure><img id="right" alt="60 fps film still"><figcaption>60 fps · one sample</figcaption></figure></div>
<div class="row"><button id="prev" aria-label="Previous frame">←</button><input type="range" id="seek" aria-label="Film frame" min="0" max="26" value="17"><button id="next" aria-label="Next frame">→</button></div>
<p id="meta" role="status"></p>
<p>The object, depth and motion statistics come from the centre of each exposure. The shadow result uses a separate overhead camera with the two cloth casters switched on and off.</p>
</section>
<section><small>Qualification</small><h2>Scope and evidence</h2>
<p>The parade route measures 200 independent wearers and four standards. It omits the battle and its other actors. Check the recorded budget misses before using these costs in a game.</p>
<p><a href="REPORT.md">Qualification report</a> · <a href="proof.json">Evidence index</a> · <a href="measurements.json">Simulation probes</a> · <a href="film-channels.json">Film passes</a> · <a href="zero-proof.json">Zero-plugin run</a></p>
<footer><p><code>SDKHASH</code></p><p><code>PACKAGEHASH</code></p></footer></section></main>
<script>
const [data,measures,plans]=CONFIG
const get=id=>document.getElementById(id)
let group=0,idx=0
function tabs(id,rows,selected,act){
 const parent=get(id)
 parent.replaceChildren()
 rows.forEach(([title],n)=>{
  const el=document.createElement("button")
  el.textContent=title
  el.setAttribute("aria-pressed",String(selected===n))
  el.onclick=()=>{act(n);parent.children[n].focus({preventScroll:true})}
  parent.append(el)
 })
}
function scene(){
 tabs("sets",data,group,n=>{group=n;idx=0;scene()})
 const family=data[group][1]
 tabs("views",family,idx,n=>{idx=n;scene()})
 const [title,pattern,info]=family[idx]
 const profile=get("profile")
 profile.disabled=!pattern.includes("{mode}")
 const shot=get("shot")
 shot.src=pattern.replace("{mode}",profile.value)
 shot.alt=title+" · "+info
 get("full").href=shot.src
 get("caption").textContent=shot.alt
}
function film(){
 const n=Number(get("seek").value)
 const row=measures["24"][n]
 for(const [id,rate] of [["left","24"],["right","60"]])
   get(id).src=plans[rate]+"/png/"+String(n).padStart(6,"0")+".png"
 get("prev").disabled=n===0;get("next").disabled=n===26
 const spot=["Middle stitches","Open seam","Clasp release"][Math.floor(n/9)]
 get("meta").textContent=[spot,"Frame "+n,"Tick "+row.time,row.subject+" depth "+row.depth+" m",
   "p95 motion "+row.motion+" px","shadow "+row.shadow+" px"].join("  ·  ")
}
get("profile").onchange=scene
get("seek").oninput=film
get("prev").onclick=()=>{get("seek").stepDown();film()}
get("next").onclick=()=>{get("seek").stepUp();film()}
scene();film()
</script></body></html>'''
source=source.replace("CLOTHVERSION",escape(raw["package"]["version"]))
source=source.replace("TILE",tile).replace("SDKHASH","SDK SHA-256 · "+raw["sdk"]["sha256"])
source=source.replace("PACKAGEHASH","Cloth SHA-256 · "+raw["package"]["package"])
source=source.replace("CONFIG",json.dumps([views,measures,plans],ensure_ascii=False))
(base/"review.html").write_text(source)
