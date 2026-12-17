from pathlib import Path
import sys,json
ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT))
from build import gb,install
from contextlib import contextmanager

@contextmanager
def project():
    with gb.sandbox() as p:
        install(p)
        yield p

def request(tick,method,**args):return dict(tick=tick,method=method,args=args)
def run(p,ticks,calls,entities=None,gravity=None,**extra):
    case=dict(ticks=ticks,calls=calls,entities=entities or [],**extra)
    if gravity is not None:case['gravity']=gravity
    x=p.call("plugin.run",id="crowds",case=case)["report"]
    assert x['tick']==ticks
    return x
def results(report):return [m["result"] for m in report["methods"]]
def pad(xs,n=32,empty=None):
    if empty is None:empty=[0]*len(xs[0])
    return list(xs)+[empty]*(n-len(xs))
def actor(i,pos,group=1,radius=.27,kind="dynamic",half=0.,**values):
    shape=dict(type="sphere",radius=radius)
    if half:shape.update(type="capsule",halfHeight=half)
    return dict(id="m%03d"%i,at=pos,body=dict(kind=kind,gravityScale=0,friction=0,
        mass=70,terrain=False,shape=shape),
        components=dict(Member=dict(id=i,group=group,**values)))
