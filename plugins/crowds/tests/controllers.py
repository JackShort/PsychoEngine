"""Native controller ownership, paging, contact and legacy PS motion."""
from common import *
import math

def token(s):
    key=2166136261
    for b in s.encode():key=((key^b)*16777619)&0xffffffff
    return key


def movement(p,n,owner=0):
    columns=min(n,16)
    entities=[]
    for k in range(n):
        b=actor(k+1,[k%columns*1.5,.9,-(k//columns)*1.5],kind="kinematic",half=.63,owner=owner)
        b["body"].update(terrain=True)
        entities.append(b)
    calls=[request(1,"formation",group=1,columns=columns,spacing=[1.5,1.5]),
        request(1,"move",group=1,destination=[(columns-1)*.75,.9,8])]
    handles=sorted(set([1,n//2+1,n]))
    for k in handles:calls.extend([request(4,"controller",id=k),request(4,"trace",id=k)])
    report=run(p,4,calls,entities,terrain=dict(form="flat",water="dry"))
    phases=report["hooks"]
    for h in phases:
        assert h["prePhysics"]["controllerMoves"]==(0 if owner==1 else n)
        assert h["postPhysics"]["movementRows"]==n
    answers=results(report);assert all(r["accepted"] for r in answers[:2])
    for i,k in enumerate(handles):
        step,trace=answers[2+2*i:4+2*i]
        assert step["tick"]==3 and step["owner"]==owner
        assert step["id"]==trace["id"]==k and trace["tick"]==step["tick"]
        assert step["hits"]==step["total"]<=16,step
        if owner==0:
            assert step["flags"]&3==3 and step["normal"]==[0,1,0],step
            assert step["support"]==token("@terrain") and step["hits"]>=1
            assert step["accepted"][2]>0 and step["requested"][1]<0
            assert math.dist(step["accepted"],trace["accepted"])<3e-6
        else:
            assert step["flags"]==0 and step["accepted"]==[0,0,0]
    return dict(population=n,owner=owner,prePeak=max(x["prePhysics"]["fuel"] for x in phases),
        postPeak=max(x["postPhysics"]["fuel"] for x in phases),digest=report["stateDigest"],middle=answers[4])


def legacy_and_dual_ownership():
    from showcase import author,scene,record
    recipe=scene("walkers")
    recipe["groups"][0]["controller"]="project"
    with gb.sandbox() as p:
        rev=author(p,recipe,export=False)
        s=record(p,rev,recipe["ticks"])
        assert s["g"]["arrived"]==s["supported"]==8 and s["stepped"]>=8
        assert s["controller"]["owner"]==1
    with gb.sandbox() as p:
        rev=install(p)
        c=dict(Body=dict(kind="kinematic",shape=dict(type="capsule",radius=.27,halfHeight=.63)),
               Driver={},Extensions=dict(crowds=dict(Member=dict(id=1,group=1))))
        game="""return {step(f){return {actors:{walker:{actions:[
          {type:"moveAndSlide",value:{displacement:[.01,0,0]}}]}}}}}"""
        ops=[dict(op="game.set",field="play.sdk",value={"version":1}),
             dict(op="terrain.configure",value=dict(form="flat",water="dry")),
             dict(op="script.set",id="game",source=game),dict(op="create",id="walker",at=[0,.9,0],components=c)]
        rev=p.call("scene.patch",base=rev,ops=ops,requestKey="two")["revision"]
        run_id=p.call("run.start",revision=rev,requestKey="live")["run"]
        before=p.call("play.inspect",run=run_id)
        result=p.call("run.step",run=run_id,expectedTick=0,ticks=1,requestKey="move")
        after=p.call("play.inspect",run=run_id)
        assert result["tick"]==0 and before["digest"]==after["digest"],str(result)[:500]
        assert "walker" in result["failure"]["message"],result["failure"]
        return dict(arrived=s["g"]["arrived"],rejection=result["failure"]["message"])


if __name__=="__main__":
    with project() as p:
        for n in [8,31,32,33,64,128,240,256]:print(json.dumps(movement(p,n)))
        print(json.dumps(movement(p,8,owner=1)))
    print(json.dumps(legacy_and_dual_ownership()))
