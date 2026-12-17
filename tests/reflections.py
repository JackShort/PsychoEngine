"""Verify box projection over all three host interfaces and inspect actual pass buffers."""
import argparse,json,math,sys,uuid
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root,record
from toolsets import Bridge

def geometry(c,receipt,profile):
    sample=dict(point=[0,1.65,0],direction=[0,0,1],roughness=.06)
    data=dict(revision=receipt["revision"],profile=profile,samples=[
        sample,{**sample,"point":[4.5,1.65,0]},{**sample,"roughness":.72}])
    result=c("reflection.inspect",**data)
    link=Bridge(c,c.session)
    try:
        assert link.use("reflection.inspect",c.session,**data)==result
    finally:
        link.close()
    out=c("script.run",input=data,source='return await call("reflection.inspect",ctx.input)',
         requestKey=str(uuid.uuid4()))["result"]
    assert out==result
    w=8 if profile=="compact" else 18
    assert result["resolution"]==w and result["captureRays"]==2*6*(w+2)**2
    assert result["textureBytes"]==result["captureRays"]*8
    center,outside,matt=result["rows"]
    assert outside["background"]==matt["background"]==1
    a,b=center["local"]
    assert abs(a["weight"]-2/3)<1e-6 and abs(b["weight"]-1/3)<1e-6
    assert a["direction"]==[0,0,1]
    assert abs(b["direction"][0]+1.1/math.hypot(3.2,1.1))<1e-6
    for changes in [dict(profile="missing"),dict(samples=[]),dict(samples=[{**sample,"direction":[0,0,0]}]),
                    dict(samples=[{**sample,"roughness":2}]),dict(samples=[sample]*129)]:
        try:
            c("reflection.inspect",**{**data,**changes})
            raise AssertionError("Invalid sample accepted")
        except RuntimeError:
            pass
    return result
def screen(c,folder,receipt):
    run=c("run.start",build=receipt["build"],requestKey=str(uuid.uuid4()))["run"]
    c("run.step",run=run,expectedTick=0,ticks=38,requestKey=str(uuid.uuid4()))
    view=c("view.diagnose",build=receipt["build"],run=run,entity="panel",
           width=512,height=288,passes=["specular","localRadiance","ids"],isolate=False,
           camera=dict(eye=[0,1.65,4],target=[0,1.65,0],fov=48),requestKey=str(uuid.uuid4()))
    record(folder/"view.json",view)
    assert view["verdict"]=="pass" and view["summary"]["unchanged"]
    values={}
    for name in ("localRadiance","specular"):
        ref=view["buffers"]["context"][name]
        row=c("view.buffer",artifact=ref,points=[[256,144]])["rows"][0]["values"]
        assert row["coverage"]==1 and row["blue"]>.3 and row["blue"]>row["red"]*5,row
        values[name]=row
    return dict(values=values,frame=view["frameStamp"])

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--browser",action="store_true")
    args=parser.parse_args()
    folder=args.folder.resolve()
    receipt=json.loads((folder/"author.json").read_text())
    c=Client(root/"target/release/engine",folder/"state")
    c.session=receipt["session"]
    info=dict(build=receipt["build"],profiles={p:geometry(c,receipt,p) for p in ("compact","standard")})
    if args.browser:info["diagnostic"]=screen(c,folder,receipt)
    record(folder/"predictions.json",info)
    print("Passed reflection queries",info["build"],info.get("diagnostic",{}).get("values"))
