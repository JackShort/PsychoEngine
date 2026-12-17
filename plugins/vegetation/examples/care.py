"""Playable forestry study with portable controls and moving contact shapes."""
from math import sin, cos, pi
from pathlib import Path
import json
import os

EXAMPLES=Path(__file__).resolve().parent
JSX="""
function handle(e,s,u){
 if(e.action==="visit")emit(e.value)
 else options(e,s,u)
}
function Command(p){
 return <button id={p.action} class={p.active?"visit active":"visit"} onPress="visit" value={p.action}>
  <text class="cap">{p.keycap}</text><text>{p.label}</text>
 </button>
}
function view(u){
 const g=u.game,s=g.state||{}
 if(g.phase==="menu")return <Menu chapter="RIVER WOODLAND   /   FIELD STUDY" start="Enter grove"
   summary="Open a clearing, sow it and watch the canopy recover. Follow the walker or cart to see the grass bend."
   tips="D opens a gap. G sows it. Space changes season. C moves the camera. Tap any control to try it."/>
 const c=s.care,season=s.seasonName||"Autumn"
 const task=!c?"Open a canopy gap":c.complete?"Grove restored":!c.seeded?"Sow the clearing":
    "Recovery   "+s.living+" / "+c.target
 const status=s.shape==="walker"?"Walker":s.shape==="cart"?"Cart":s.retired?"Felled":s.wind?"Gust":s.growing?"Growing":"Paused"
 return <>
  <screen id="river">
    <panel class="score">
      <Pill value={s.growing?"Day "+s.day:season} label="Season"/>
      <Pill value={s.plots?s.living+"/"+s.plots:"..."} label="Plots"/>
      <Pill value={status} label="Field"/>
    </panel>
    <panel id="tools">
      <text id="task" role="status">{task}</text>
      <panel class="commands">
        <Command action="gap" keycap="D" label="Gap" active={!c}/>
        <Command action="grow" keycap="G" label={s.growing?"Pause":"Sow"} active={!!c&&!c.complete}/>
        <Command action="season" keycap="Space" label="Season"/>
        <Command action="camera" keycap="C" label="View"/>
        <Command action="wind" keycap="W" label="Gust" active={!!s.wind}/>
        <Command action="coating" keycap="T" label={["Dry","Wet","Snow"][s.coating||0]}/>
        <Command action="foot" keycap="F" label="Walk" active={s.shape==="walker"}/>
        <Command action="wheel" keycap="V" label="Cart" active={s.shape==="cart"}/>
        <Command action="harvest" keycap="R" label={s.retired?"Felled":"Fell"}/>
      </panel>
    </panel>
  </screen>
  <Overlay success="Grove restored" failure="Lost season"/>
 </>
}
"""
CSS="""
:root {--glass:#10241de6; --accent:#dfeb9b; --ink:#0d291f;}
.landing{background:linear-gradient(to right,#061811ef,#0c271100);}
#title{font-size:66px;}
#tools{position:absolute;bottom:20px;left:0;right:0;align-items:center;flex-direction:column;gap:7px;}
#task{padding:5px 14px;border-radius:4px;background:var(--glass);font-size:14px;}
.commands{justify-content:center;flex-wrap:wrap;gap:4px;max-width:96%;}
.visit{border-radius:5px;min-height:37px;padding:6px 9px;font-size:14px;align-items:center;gap:6px;background:var(--glass);}
.visit:hover{background:#34584a;}
.visit.active{background:var(--accent);color:var(--ink);}
.visit:focus{border:2px solid #fff;}
.cap{font-family:numbers;color:#d5ef95;font-size:12px;}
.active .cap{color:#47552b;}
@media(max-width:860px){.cap{display:none;}.visit{font-size:13px;padding:6px 8px;}}
@media(max-width:540px){#title{font-size:43px;}.commands{max-width:318px;}.visit{padding:6px;min-width:53px;justify-content:center;}}
@media(max-height:560px){#tools{bottom:10px;}#title{font-size:44px;}}
"""


def interface():
    sdk=Path(os.environ["ENGINE_HOME"])/"examples/programs/lib"
    return dict(version=1,jsx=(sdk/"play.jsx").read_text()+"\n"+JSX,
                css=(sdk/"play.css").read_text()+"\n"+CSS,initial={"saved":False},
                fonts={"system":"builtin:mono","numbers":"builtin:mono"},
                hotKeys={"Escape":"back","Back":"back"})


def script(traits,library):
    # The original project remains a selectable control revision. Specialize
    # just its sweep block and camera response for this version of the study.
    original=(EXAMPLES/"grove.game.psy").read_text()
    start=original.index(" if(f.pressed.foot||f.pressed.wheel)")
    end=original.index(" const label=",start)
    body=original[:start]+" tend(f,s,obs,m)\n crossMeadow(f,s,actors,camera)\n"+original[end:]
    changes=[
        (" const [eye,target,fov]"," if(f.pressed.harvest||f.pressed.gap)s.view=0\n"
            " if(f.pressed.foot||f.pressed.wheel)s.view=4\n const [eye,target,fov]"),
        ("cut:!!f.pressed.camera",
            "cut:!!(f.pressed.camera||f.pressed.harvest||f.pressed.gap||f.pressed.foot||f.pressed.wheel)"),
        ("[-7.8,1.74,8.1],[-7,1.31,3.6],53","[-6.7,3.24,8.1],[-7.4,1.65,4.2],48"),
        (" if(f.pressed.gap)m.disturb"," if(f.pressed.gap)s.growing=false\n if(f.pressed.gap)m.disturb"),
        (" if(f.pressed.grow){"," if(f.pressed.grow&&!f.pressed.gap){"),
        (" if(f.pressed.season){s.season=",
            " if(f.pressed.season&&s.steps>0)s.season=(obs.season+1)%4\n if(f.pressed.season){s.season=")
    ]
    for original,edited in changes:
        if body.count(original)!=1:
            raise ValueError("Recheck the Grove revision at "+original)
        body=body.replace(original,edited)
    return "\n".join([library,"const plantProfiles="+json.dumps(traits,separators=(",",":")),
                      (EXAMPLES/"transect.psy").read_text(),body])


def pieces():
    """Presentation-only joint pieces follow the existing collision bodies."""
    def part(x,y,z,w,h,d,color,kind="box",rot=None):
        p=dict(kind=kind,color=color,translation=[x,y,z],size=[w,h,d],roughness=.71)
        if rot:
            p["rotation"]=rot
        return p
    def rot(a):
        return [0,0,sin(a*.5),cos(a*.5)]
    coat,skin,hat,shoe,vest,band="#bb5b34","#a96d4f","#b78b48","#3b2926","#254844","#daa23a"
    brass,board="#ac7b3c","#8d4f2a"
    tire="#202730"
    turn=[sin(pi/4),0,0,cos(pi/4)]
    trunk=[
        part(0,.215,0,.31,.53,.398,coat,"capsule"),
        part(-.018,.394,0,.35,.3,.416,coat,"sphere"),
        part(0,.11,0,.33,.084,.4,shoe),
        part(0,.53,0,.19,.19,.18,skin,"cylinder"),
        part(.048,.694,0,.277,.338,.247,skin,"sphere"),
        part(-.027,.701,0,.235,.31,.27,shoe,"sphere"),
        part(.18,.68,0,.035,.05,.042,skin),
        part(.06,.801,0,.438,.03,.438,hat,"cylinder"),
        part(.03,.861,0,.31,.098,.31,hat,"cylinder"),
        part(.03,.828,0,.32,.032,.32,shoe,"cylinder"),
        part(-.196,.319,0,.137,.365,.339,vest),
        part(-.218,.453,0,.154,.065,.37,band),
        part(-.233,.51,0,.103,.103,.44,board,"cylinder",turn),
    ]
    for side in [-1,1]:
        trunk.append(part(.152,.72,.067*side,.035,.019,.023,shoe,"sphere"))
        trunk.append(part(.141,.321,.123*side,.029,.353,.045,vest))
    hands=[part(.01,-.135,0,.128,.354,.124,coat,"capsule"),
           part(.054,-.382,0,.107,.26,.11,coat,"capsule",rot(.28)),
           part(.091,-.487,0,.109,.054,.114,band),
           part(.112,-.564,0,.108,.14,.095,skin,"sphere")]
    boots=[part(.005,-.193,0,.173,.427,.164,vest,"capsule"),
           part(-.002,-.511,0,.137,.39,.137,vest,"capsule"),
           part(0,-.696,0,.17,.184,.16,shoe),
           part(.044,-.749,0,.256,.111,.159,shoe)]
    wagon=[part(0,0,0,1.21,.103,.84,vest),part(0,-.025,0,.11,.11,1.09,shoe,"cylinder",turn)]
    for side in (-1,1):
        for i in range(3):
            wagon.extend([part(0,.086+i*.105,.4*side,1.18,.09,.043,board),
                          part(.57*side,.086+i*.105,0,.043,.09,.79,board)])
        wagon.extend([part(.53*side,.21,.417,.068,.37,.045,brass),
                      part(.53*side,.21,-.417,.068,.37,.045,brass)])
    for i in range(3):
        wagon.append(part(-.32+i*.32,.34,0,.3,.53,.58,hat if i else band))
        wagon.append(part(-.32+i*.32,.49,0,.31,.075,.59,shoe))
    tyres=[part(0,0,0,.631,.16,.631,tire,"cylinder",turn),
           part(0,0,0,.48,.172,.48,vest,"cylinder",turn),
           part(0,0,0,.13,.213,.13,brass,"cylinder",turn)]
    for i in range(4):
        tyres.append(part(0,0,0,.45,.036,.18,board,"box",rot(pi*i/4)))
    return dict(tender=trunk,handL=hands,handR=hands,bootL=boots,bootR=boots,
                barrow=wagon,tyreL=tyres,tyreR=tyres)


def upgrade(p,rev,traits,library):
    ops=[dict(op="ui.set",source=interface()),
         dict(op="script.set",id="game",source=script(traits,library))]
    for actor,parts in pieces().items():
        ops.append(dict(op="create",id=actor,at=[0,0,0],
                        components={"Driver":{},"Visual":dict(kind="group",visible=False,parts=parts)}))
    return p.call("scene.patch",base=rev,ops=ops,requestKey="grove/tending")["revision"]
