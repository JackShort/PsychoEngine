"""Exercise the actual portable authoring module through a private PS session."""
from authoring import refusal
from project import *

def exercise(p):
    c=p.client
    source=(PLUGIN/"examples/repair.psy").read_text()
    cases=[
      ("opacity.zero","init/tint",[0.7,0.87,1,0.8],[0.7,0.87,1,0],"meanLiveAlpha"),
      ("capacity.exhausted","capacity",384,64,"dropped"),
      ("projection.subpixel","init/width",0.3,0.0001,"widthProjection/0/maxProjectedPx"),
    ]
    for rule,path,good,bad,metric in cases:
        test=dict(path="emitters/spray/"+path,good=good,bad=bad,rule=rule,metric="/emitters/spray/"+metric)
        reply=c("script.run",source=source,input=test,requestKey=key())
        res=write(p.out/(rule+".json"),reply["result"])
        assert len(res["changes"]["entries"])==1
        print("Repaired",rule,res["before"]["tests"][0],flush=True)
    assert c("session.attach")["revision"]==p.rev
    ref=p.cook("baseline",dict(preset="waterfall",seconds=1.5))
    before=dict(id="baseline",artifact=ref["files"]["baseline"]["id"])
    refusal(lambda:p.cook("check",dict(preset="waterfall",seconds=1),[before]),"incompatible")
    refusal(lambda:p.cook("patch",dict(preset="waterfall",expected="stale")),"stale")

if __name__=="__main__":
    exercise(Project(sys.argv[1],sys.argv[2]))
