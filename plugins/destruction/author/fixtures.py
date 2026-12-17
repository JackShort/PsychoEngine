"""Small installation fixtures. Whole-body transitions require the gameplay adapter."""
import json
from pathlib import Path
from bind import binding,probe
from recipe import prepare

ROOT=Path(__file__).resolve().parents[1]


def panel(material="stone",**options):
    a,_=prepare(dict(id="panel",source=dict(kind="box",size=[2,1,.4]),
               fracture=dict(pattern="planar",spacing=1.),anchors=[dict(group="panel.slab0")],
               material=material))
    return binding(a,rest=[0,1.2,0],**options)


def create():
    panel_cfg=panel()
    rev=panel_cfg["controller"]["revision"]
    bond=next(iter(panel_cfg["controller"]["bonds"].values()))
    env=dict(target="panel",revision=rev)
    entities=probe(panel_cfg)
    def case(name,args=(),ticks=1,**dispatch):
        return dict(name=name,case=dict(ticks=ticks,terrain=dict(form="void",water="dry"),
                           entities=entities,calls=list(args)),
                    expect=dict(tick=ticks,entities=dict(panel=dict(components=dict(Dispatch=dispatch)))))
    def req(method="apply",**attrs):
        return dict(tick=1,method=method,args=dict(dict(env,request=1),**attrs))
    tests=[dict(name="empty",case=dict(ticks=1),expect=dict(tick=1,records=0)),
           case("intact",ticks=4,supported=3,load=0,pending=0),
           case("release",[req("detach",group=2)],nextSupported=1,pending=1,effective=2),
           case("retain",[req(amount=.1)],pending=0,lastCode=0,lastAffected=1),
           case("wrong-revision",[req(revision=rev^1,amount=50.)],pending=0,lastCode=0,lastRequest=0),
           case("unknown",[req("detach",bond=bond^8)],pending=0,lastCode=0,lastRequest=0)]
    shot=case("example",[req(amount=.2),dict(tick=2,method="connection",
                         args=dict(target="panel",bond=bond))],ticks=2)["case"]
    demo="""// Generated from the small two-cell panel recipe in author/fixtures.py.
const trial = await call("plugin.run", {id:"destruction",case:CASE})
const link = trial.report.methods[1].result
if(!link.available || link.failed || Math.abs(link.retained-.2)>.0001)
 throw Error("Unexpected bond response")
return link"""
    (ROOT/"examples/use.psy").write_text(demo.replace("CASE",json.dumps(shot,separators=(",",":")))+"\n")
    (ROOT/"tests/cases.json").write_text(json.dumps(tests,separators=(",",":"))+"\n")


if __name__=="__main__":
    create()
