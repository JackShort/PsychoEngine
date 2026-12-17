"""Compare the pure assembly tool with the independent full geometry cooker."""
from pathlib import Path
import copy
import json
import math
import subprocess
import sys

ROOT=Path(__file__).resolve().parents[1]
TOOLS=ROOT.parents[1]/"tools"
sys.path[:0]=[str(ROOT/"author"),str(TOOLS)]
from bind import binding
from recipe import prepare
from solid import tag


def run(method,**args):
    return json.loads(subprocess.check_output(["node",TOOLS/"cookcheck.mjs",ROOT,method,
              json.dumps(args,separators=(",",":"))]))


def compare(x,y):
    # Different canonical inputs have distinct asset digests and revisions.
    # Compare each full external runtime value, omitting only those labels
    # and the convenience drawing and target attributes on the new wrapper.
    for it in (x,y):
        rev=it["controller"]["revision"]
        assert int(it["source"][:8],16)==rev
        c=it["records"][it["controller"]["target"]]
        assert c["Collection"]["revision"]==c["Debris"]["revision"]==rev
    checks=[0,0,0.]
    def walk(a,b,path):
        if isinstance(a,dict):
            attrs=lambda row:set(row)-{"revision","visual"}
            assert attrs(a)==attrs(b),(path,attrs(a)^attrs(b))
            for k in attrs(a):
                walk(a[k],b[k],path+"/"+k)
        elif isinstance(a,(tuple,list)):
            assert isinstance(b,(tuple,list)) and len(a)==len(b),(path,len(a),len(b))
            for i,pair in enumerate(zip(a,b)):walk(*pair,path+"/"+str(i))
        elif isinstance(a,(int,float)) and type(a)!=bool:
            assert type(b) in (int,float)
            err=abs(a-b)/max(1.,abs(a),abs(b))
            assert err<=5e-7,(path,a,b,err)
            if type(a)==type(b)==int:assert a==b,(path,a,b)
            checks[1]+=1
            checks[2]=max(checks[2],err)
        else:assert a==b,(path,a,b)
        checks[0]+=1
    clean=lambda o:{k:v for k,v in o.items() if k not in ("source","target")}
    walk(clean(x),clean(y),"")
    return checks
def check(files):
    d=files["source"]
    obj,_=prepare(files["recipe"])
    options=dict(impulse_scale=d.get("impulseScale",0),impact_floor=d.get("impactFloor",0),
                 impact_radius=d.get("impactRadius",0),pool_limit=d.get("poolLimit",64))
    options.update({k:v for k,v in d.items() if k in {"rest","velocity","spin","free","active","rate","motion","body"}})
    control=binding(obj,**options)
    return compare(files["binding"],control)


def suite():
    cases={}
    for name in ["lintel","wall","free","rail"]:
        cases[name]=run("create",preset=name)["files"]["source"]
    detailed=copy.deepcopy(cases["lintel"])
    detailed["properties"]=dict(retention=.18,density=1900,interior="earth-red",
                                cosmetic=dict(style="prism",count=5))
    detailed["pieces"][1]["properties"]=dict(density=1960,cosmetic=dict(style="grit",count=3))
    detailed["joins"]=[dict(id="lip",first="foot",second="middle",area=.28,
        centre=[-.5,1.9,0],normal=[1,0,0],threshold=.77,
        properties=dict(cosmetic=dict(style="shard",count=7),retention=.23))]
    cases["edge"]=detailed
    cases["recut"]=run("fracture",preset="lintel",axis=1,region="tip",weights=[1,2,1])["files"]["source"]
    mixed=copy.deepcopy(cases["rail"])
    mixed.update(rest=[4,0,1],rate=2,support="stage",impulseScale=.5,
                 impactRadius=.7,impactFloor=.8,cosmeticPieces=73)
    mixed["pieces"][1].update(material="metal",properties={"density":1960})
    cases["mixed"]=mixed
    cases["finishes"]=dict(mixed,effects=dict(
        palette=dict(wood=dict(color="#a16128",count=28,style="splinter"),
                     metal=dict(color=[.28,.32,.41],finish=[.35,.86,.03,.21])),
        launch=[2,.8,-1,1.2],physics=[.02,-14,9.81,.33],
        cleanup=[3,.1,6,0],floor=-2.5,wind=.3,cues=6,splash=True))
    cases["edits"]=dict(cases["lintel"],motion="query",body=dict(ccd=True,angularDamping=.24),anchors=[],free=True,velocity=[1.5,-.25,3],spin=[.5,1,.1],
        joins=[dict(id="brace",first="foot",second="tip",centre=[0,1.9,0],
            normal=[1,0,0],area=.14,material="crystal",threshold=.45)])
    return cases

if __name__=="__main__":
    result={}
    for name,source in suite().items():
        result[name]=check(run("compile",source=source)["files"])
        print(name,result[name],flush=True)
