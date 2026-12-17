"""Sample a paged host surface. Match revisions and committed controller feedback."""
from common import *
from controllers import token
import struct,math

def setup(p,side=4):
    rev=install(p)
    gate=dict(op="create",id="gate",at=[0,.55,2.75],
              components=dict(Body=dict(kind="kinematic",shape=dict(type="box",halfExtents=[.1,.55,.48]))))
    nav=dict(bounds=[-side,-side,side,side],cell=.5,profiles=dict(walk=dict(radius=.2,height=1)),
             links=[dict(id="crossing",kind="door",body="gate",width=.9,
                         **{"from":[-.75,0,.25]},to=[.75,0,.25],extraCost=.25)])
    courier=dict(op="create",id="courier",at=[-2.25,.5,.25],components=dict(
        Driver={},Extensions=dict(crowds=dict(Member=dict(id=1,group=1))),
        Body=dict(kind="kinematic",shape=dict(type="capsule",radius=.2,halfHeight=.3))))
    src=(ROOT/"examples/surface.game.psy").read_text()
    ops=[dict(op="game.set",field="play.sdk",value={"version":1}),
         dict(op="terrain.configure",value=dict(form="flat",water="dry")),
         dict(op="script.set",id="game",source=src),gate,courier,dict(op="navigation.configure",value=nav)]
    return p.call("scene.patch",base=rev,ops=ops,requestKey="map")["revision"]


def trial(p,side=4):
    rev=setup(p,side)
    game=p.call("run.start",revision=rev,requestKey="route")["run"]
    def read():
        return p.call("navigation.query",run=game,query=dict(type="inspect",actor="courier",profile="walk"))
    def advance(start,t):
        row=p.call("run.step",run=game,expectedTick=start,ticks=t-start,requestKey="step"+str(t)+"-"+str(start))
        assert row["tick"]==t,(t,str(row)[:900])
        state=p.call("play.inspect",run=game)["state"]
        return row["digest"],state
    graphs={0:read()};start=0;observations=[]
    for t in ([1,2] if side!=4 else [1,2,16,41,42,43,44,56,81,82,83,84,99,134,225,360]):
        digest,s=advance(start,t)
        if t in (1,42,43,82,83):graphs[t]=read()
        start=t
        if t==1:continue
        if side!=4:
            assert s["failure"]["code"]==6 and s["failure"]["detail"]>256
            assert s["map"]["profile"]==0 and s["map"]["revision"]==0
            return s["failure"]
        assert not s.get("failure"),s.get("failure")
        if t>3:assert not s["refusal"]["accepted"] and s["refusal"]["code"]==18
        if t in (44,84):assert s["member"]["next"]==0 and s["member"]["status"]==5
        if t in (16,56,99):assert s["field"]["status"]==1
        if t==43:snap=p.call("run.snapshot",run=game,expectedTick=t,requestKey="save")["snapshot"]
        view=s["map"];proof=s["last"];actual=s["physical"]
        assert view["profile"]==token("walk") and view["cells"]==256 and view["edges"]==1840 and view["links"]==1,view
        assert view["accepted"]+view["blocked"]==view["edges"] and view["blocked"]>0,view
        assert proof["tick"]==t-1 and proof["flags"]&3==3 and proof["support"]==token("@terrain")
        assert proof["hits"]==len(actual["hits"])
        assert math.dist(proof["accepted"],actual["displacement"])<2e-5
        assert math.dist(proof["accepted"],s["member"]["accepted"])<2e-5
        assert s["field"]["work"]<=24
        if t in (2,44,84):
            ref=graphs[t-2 if t!=2 else 0]
            for key,label in (("staticRevision","meshRevision"),("liveRevision","navigationRevision")):
                assert struct.pack("<8I",*view[key]).hex()==ref[label],(t,key,view,ref[label])
            assert ref["links"][0]["open"]==(t!=44)
        observations.append(dict(tick=t,map=view,field=s["field"],cell=s["member"]["cell"],
            status=s["member"]["status"],position=s["member"]["position"],link=s["member"]["next"]))
        print(t,view["tick"],view["revision"],view["blocked"],s["field"]["status"],s["member"]["status"],s["member"]["position"])
    assert observations[-1]["field"]["invalidations"]==2
    assert observations[-1]["status"]==2
    p.call("run.restore",run=game,snapshot=snap,expectedTick=360,requestKey="restore")
    assert advance(43,360)[0]==digest
    return dict(profile=token("walk"),final=digest,samples=observations)


if __name__=="__main__":
    with gb.sandbox() as p:print(json.dumps(trial(p)))
    with gb.sandbox() as p:print(json.dumps(trial(p,side=5)))
