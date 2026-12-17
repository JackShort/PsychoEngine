"""Author and export a playable lock crossing on a fresh public SDK project."""
import argparse
import sys
import os
import json
from pathlib import Path

HERE=Path(__file__).resolve().parent
AUTHOR=HERE.parent/"author"
SDK=Path(os.environ["ENGINE_HOME"])
sys.path[:0]=[str(AUTHOR),str(SDK/"scripts"),str(HERE)]
from author import with_libraries
from session import world,gb
from cache import _AUDIO
from quarry import maps_for
from publish import publish
from quay import village

TITLE="Citrine Lock"
BRIEF="Move the stone seal aside. Get the mail cart across the canal and close the gate behind it."
BUTTONS=[("release","Open lock","KeyE"),("dispatch","Send cart","Space"),
         ("restore","Close lock","KeyR"),("view","Camera","KeyC")]


def make(p,active=True,*,scoped=True):
    a,b=village()
    if active and scoped:
        b["controller"].update(motion="query",ownerReads="changes")
    maps=maps_for(p)
    styles=dict(limestone=maps["stone"],keystone=maps["carved"],clay=maps["azure"],brick=maps["azure"])
    visuals=publish(p,a,b["publication"],materials=styles)["visuals"]
    control=dict(move=False,look=False,actions=[dict(id=k,label=v,key=c,button=i) for i,(k,v,c) in enumerate(BUTTONS)])
    ui=HERE/"crossing.ui"
    title=TITLE if active else TITLE+" · still"
    desc=BRIEF if active else "This project has no Destruction package. The original gate is secured."
    state=dict(book={},closed=True,offline=not active,note="",until=0,free=False,travelling=False,
               sent=0,arrived=0,lastDrop=0,camera=0,checked=0,sounds=0,blocked=0,exits=0,retries=0,
               crossing=False,target=0,restores=0,receipt={},delivered=False)
    options=dict(eye=[-3.5,4.5,9.9],focus=[1.28,1.03,0],fov=37,title=title,description=desc,
          environment=dict(sun=[-.50,.48,.74],wind=.32,clouds=.27,vegetation=0,rain=0,
                           sunStrength=4.6,fog=.45,exposure=1.04),
          play=dict(controls=control,ui=dict(title=title),audio=_AUDIO,
                    sdk=dict(version=1,actorView=dict(components=[],fields=["translation"] if scoped else ["translation",
                        "rotation","worldCenterOfMass","velocity","angularVelocity","enabled"])
                        if active else "none")))
    terrain=dict(form="void",water="dry",waterColor="#17535c",hydrology=dict(bodies=[
        dict(id="canal",kind="ocean",height=-.68,flow=[.12,.07],drag=2.1,
             waves=[dict(direction=[.8,.32],amplitude=.049,wavelength=5.73,speed=.71,phase=1.24),
                    dict(direction=[.59,.81],amplitude=.028,wavelength=2.17,speed=1.08),
                    dict(direction=[-.37,.92],amplitude=.017,wavelength=1.47,speed=.88,phase=.29),
                    dict(direction=[-.86,-.54],amplitude=.013,wavelength=.63,speed=.82,phase=1.1)])]))
    momentum=round(a["clusters"]["seal"]["physics"]["mass"]*6.08,4)
    program=(HERE/"crossing.game.psy").read_text().replace("SLIDE_NS",str(momentum))
    rev=world(p,b,program,functions=(AUTHOR/"control.psy").read_text(),
          extras=(HERE/"crossing.psy").read_text(),visuals=visuals,terrain=terrain,
          state=state,options=options,active=active)
    interface=json.loads((ui/"config.json").read_text())
    interface.update(jsx=with_libraries(ui/"game.jsx"),css=with_libraries(ui/"game.css"))
    rev=p.call("ui.set",base=rev,source=interface,requestKey="crossing-interface")["revision"]
    return b,rev


def deliver(folder,active=True):
    folder=Path(folder).resolve()
    folder.mkdir(exist_ok=False,parents=True)
    p=gb.Project(folder,"crossing")
    binding,rev=make(p,active)
    p.call("workspace.sync",base=rev,requestKey="crossing-sync")
    dist=p.export(rev)
    receipt=dict(project=str(p.root),web=str(dist),revision=rev,build=p.build,
            package=p.call("plugin.package.list")["lock"],collection=binding["source"],
            actions={op:key for op,label,key in BUTTONS})
    gb.write(folder/"release.json",receipt)
    print(json.dumps(receipt))
    return p,binding,receipt


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path,required=True)
    parser.add_argument("--without",action="store_true",help="Seal a fallback without the package")
    args=parser.parse_args()
    deliver(args.out,not args.without)
