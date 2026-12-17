"""Optional station controls for the clean-camera weather studies.

Pass the active or the core-only script to upgrade. All interface code is
compiled by ui.set. The matching controls do not require a development session.
"""
from pathlib import Path
import os
import json
from locations import Location, BRASS, IRON, TIMBER

ACTIONS = [
    dict(id="outbound", key="KeyA", label="Walk to gauge", button=3),
    dict(id="read", key="Space", label="Sample local weather", button=4),
    dict(id="inbound", key="KeyD", label="Bring sample back", button=5),
]

JSX = """// @use play
function handle(e,s,u){
 if(e.action==="control")emit(e.value)
 else options(e,s,u)
}
function Action(p){
 return <button id={p.action} value={p.action} class={p.lit?"station-action next":"station-action"} onPress="control">
   <text class="shortcut">{p.keycap}</text><text>{p.title}</text>
 </button>
}
function view(u){
 const g=u.game,s=g.state||{}
 if(g.phase==="menu")return <Menu chapter="FIELD NOTES   /   01" start="Start watch"
   summary="Take a reading at the exposed gauge and bring it back under cover."
   tips="A walks to the gauge. Space records a sample. D returns to shelter. You can also tap the controls."/>
 const a=s.walk,w=s.observed||s.reading||{},wind=w.wind
 const speed=wind&&wind.length===3&&w.windAvailable!==false?Math.round(Math.hypot(wind[0],wind[1],wind[2]))+" m/s":"N/A"
 const rain=w.rain||0,hail=w.hail||0,snow=w.snow||0
 const weather=Math.round(100*Math.max(rain,hail,snow))
 const kind=hail>Math.max(rain,snow)?"HAIL":snow>rain||(!weather&&s.snowStudy)?"SNOW":"RAIN"
 const view=s.flight?"Flight":["Lookout","Open","Shelter","Ground","Bank"][s.view||0]
 const task=!a?"Take an outdoor reading":a.delivered?"Filed  "+Math.round(100*a.peak)+"% outside / "+Math.round(100*Math.max(a.indoors.rain,a.indoors.snow,a.indoors.hail))+"% inside":
   a.site==="walk"?(a.direction<0?"Walking to gauge":"Returning to shelter"):
   a.site==="open"?(a.reading?"Sample ready":a.armed?"Armed for rain":"Record the gauge"):"Walk to the gauge"
 const status=!a?view:w.sheltered?"Sheltered":"Outside"
 const next=!a||a.delivered||a.site==="shelter"?"outbound":(a.site==="walk"||a.armed)?"":!a.reading?"read":"inbound"
 return <>
  <screen id="station">
   <panel class="score">
    <Pill value={status} label="SITE"/>
    <Pill value={weather+"%"} label={kind}/>
    <Pill value={speed} label={w.source==="core"?"CORE WIND":"WIND"}/>
   </panel>
   <panel id="station-deck">
    <text id="task" role="status">{task}</text>
    <panel class="rack">
      <Action action="outbound" title="Gauge" keycap="A" lit={next==="outbound"}/>
      <Action action="read" title="Read" keycap="Space" lit={next==="read"}/>
      <Action action="inbound" title="Return" keycap="D" lit={next==="inbound"}/>
      <Action action="camera" title="View" keycap="C"/>
      <Action action="fly" title="Fly" keycap="F" lit={!!s.flight}/>
      <Action action="shade" title={s.dimmed?"Dimmed":"Dim flash"} keycap="L" lit={!!s.dimmed}/>
    </panel>
   </panel>
  </screen>
  <Overlay success="Station filed" failure="Return to shelter"/>
 </>
}
"""

CSS = """/* @use play */
:root { --ink:#12242d;--accent:#ffd58a;--glass:#0c1c28e6; }
#title { font-size:62px; }
.landing { background:linear-gradient(to right,#08171ff7,#07122100); }
#station-deck { position:absolute; bottom:20px; left:0; right:0; align-items:center; flex-direction:column; gap:7px; }
.rack { flex-wrap:wrap; justify-content:center; gap:5px; }
#task { font-size:14px; padding:5px 13px; color:#fff7e3; background:var(--glass); border-radius:4px; }
.station-action { min-height:36px; gap:6px; padding:6px 11px; color:#f5f2e9; background:var(--glass); border-radius:5px; align-items:center; font-size:14px; }
.station-action:hover { background:#344451; }
.station-action:focus { border:2px solid #fff; }
.station-action.next { background:var(--accent); color:var(--ink); }
.shortcut { font-family:numbers; font-size:12px; color:#e4bb78; }
.next .shortcut { color:#6a4013; }
@media(max-height:550px){ #title { font-size:44px; } #station-deck { bottom:10px; } }
@media(max-width:720px){ .shortcut{ display:none; } .station-action{ padding:6px 8px; font-size:13px; } }
@media(max-width:420px){ #title { font-size:43px; } .station-action{ padding:6px 5px; font-size:12px; } .rack { gap:3px; } }
"""


def interface():
    sdk = Path(os.environ["ENGINE_HOME"])/"examples/programs/lib"
    jsx = (sdk/"play.jsx").read_text()+"\n"+JSX
    css = (sdk/"play.css").read_text()+"\n"+CSS
    return dict(version=1, jsx=jsx, css=css, fonts={"system":"builtin:mono", "numbers":"builtin:mono"},
                initial={"saved": False}, hotKeys={"Escape": "back", "Back": "back"})


def game(script, *, baseline=None):
    walk = Path(__file__).with_name("walk.psy").read_text()
    target = "const camera=weatherCamera(s,t,"
    assert target in script and "s.reading=weather.sample" in script
    result=walk+"\n"+script.replace(target, "prepareWalk(f)\n const camera=walkCamera(s,t,").replace(
        "s.reading=weather.sample", "s.reading=weather.sample\n logWalk(f,camera)").replace(
        "return {camera,state:s,ui:", "return {camera,actors:stationActors(s),state:s,ui:").replace(
        "!!(f.pressed.camera||f.pressed.fly)", "!!(f.pressed.camera||f.pressed.fly||f.pressed.outbound||f.pressed.inbound)")
    if baseline is None:
        return result
    payload=json.dumps(baseline,allow_nan=False,separators=(",",":"))
    hook="return {camera,actors:"
    assert result.count(hook)==1
    return result.replace(hook, "return {weather:t===1?"+payload+":null,camera,actors:")


def instruments(data):
    """Two original field instruments with a clear path along the X axis."""
    m = Location(data["name"])
    x, y, z = data["open"]["center"]
    x2, _, _ = data["covered"]["center"]
    steel, ivory, safety = "#203e48", "#e2dac3", "#b33e22"
    # Remote gauge with a brass scale and a striped anemometer mast.
    m.part([x,y+.055,z],[.7,.11,.7],IRON,"cylinder")
    m.part([x,y+.55,z],[.18,1.1,.18],steel,"cylinder")
    for j in range(4):
        m.part([x,y+.2+j*.2,z],[.2,.09,.2],safety,"cylinder")
    m.part([x,y+1.14,z],[.32,.68,.6],steel)
    m.part([x+.17,y+1.15,z],[.035,.44,.48],ivory)
    for j in range(9):
        m.part([x+.19,y+.98+j*.042,z-.05],[.022,.013,.18 if j%2 else .28],IRON)
    base = 6 if data["name"]=="mountain" else 0
    m.ops.append(dict(op="create",id="needle",at=[x+.218,y+.98-base,z],
        components={"Driver":{}, "Visual":dict(kind="box",size=[.031,.032,.38],
        color=safety,emission=.36)}))
    m.ops.append(dict(op="create",id="ack",at=[x2-.32,y+1.46-base,z],
        components={"Driver":{}, "Visual":dict(kind="box",size=[.025,.02,.68],visible=False,
        color="#95ffd4",emission=1.6)}))
    m.part([x,y+1.52,z],[.48,.08,.72],BRASS)
    m.part([x,y+1.69,z],[.09,.34,.09],IRON,"cylinder")
    for dz in (-.22,.22):
        m.part([x,y+1.55,z+dz],[.15,.19,.15],ivory,"sphere")
    m.glow([x,y+1.91,z],.135,.21)
    # Receiving console lives entirely beneath the shelter.
    m.part([x2,y+.48,z],[.42,.96,.8],TIMBER)
    m.part([x2,y+.12,z],[.56,.22,1],IRON)
    m.part([x2,y+1.15,z],[.55,.83,1],steel)
    m.part([x2-.28,y+1.28,z],[.05,.36,.83],IRON)
    for i in range(8):
        m.part([x2-.311,y+1.25,z+(i-3.5)*.084],
               [.02,.066+.084*(i%3),.052],"#7bcfbe",emission=1.23)
    for dz in (-.28,0,.28):
        m.part([x2-.32,y+.98,z+dz],[.105,.105,.105],BRASS,"sphere")
    m.part([x2,y+1.59,z],[.65,.07,1.12],BRASS)
    m.glow([x2,y+1.76,z+.26],.13,.215)
    m.flush("weather-stations")
    return m.ops


def upgrade(p, revision, data, script, *, baseline=None):
    """Upgrade the selected study, keeping its prior revision intact."""
    from locations import scene
    controls = next(op["value"]["controls"] for op in scene("", data["name"])
                    if op.get("field")=="play")
    controls["actions"].extend(ACTIONS)
    ops = [dict(op="game.set",field="play.controls",value=controls),
           dict(op="script.set",id="game",source=game(script,baseline=baseline)),
           dict(op="ui.set",source=interface()), *instruments(data)]
    return p.call("scene.patch",base=revision,ops=ops,requestKey="station/upgrade")["revision"]
