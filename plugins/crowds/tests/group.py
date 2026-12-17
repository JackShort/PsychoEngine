"""Formation assignment, membership, prior goals, stale generations and admission diagnostics."""
from common import *

def verify(p):
    points=[[-1,0,0],[1,0,0],[0,0,-1.5]]
    def offsets(t,slot=1,points=points):
        return request(t,"offsets",group=1,first=slot,count=len(points),points=pad(points,16),
                       roles=pad([2,1,3],16,0))
    def trace(t,i):return request(t,"trace",id=i)
    bodies=[actor(1,[-1,0,0],group=1,role=1),actor(2,[1,0,0],group=1,role=2),
            actor(3,[0,0,-3],group=2,role=3)]
    setup=[request(1,"configure",group=1),offsets(1),
           request(1,"formation",group=1,shape=9),request(1,"move",group=1,destination=[0,0,7]),
           request(1,"goal",id=3,destination=[0,0,11])]
    a=run(p,5,setup,bodies)
    for case,code in [(offsets(3,points=[points[0],points[0]]),8),
                       (offsets(3,slot=256),6),
                       (request(3,"join",id=3,group=1,slot=2),8)]:
        b=run(p,5,setup+[case],bodies)
        ack=results(b)[-1]
        assert not ack["accepted"] and ack["code"]==code,(case,ack)
        assert a["stateDigest"]==b["stateDigest"] and a["entities"]==b["entities"]
    calls=setup+[request(3,"join",id=3,group=1),trace(4,3),request(5,"inspect",group=1),
       request(6,"join",id=3,group=0),trace(8,3),request(9,"join",id=3,group=2),trace(11,3),
       request(12,"replace",id=3,group=2,generation=3),trace(13,3),
       request(15,"goal",id=3,generation=1,destination=[0,0,12])]
    r=run(p,16,calls,bodies);v=results(r)[5:]
    assert v[0]["accepted"] and v[1]["group"]==1 and v[1]["slot"]==3 and v[1]["target"][2]==11,v
    assert v[2]["members"]==3 and v[2]["reassigned"]==2,v
    assert v[4]["group"]==0 and v[4]["status"]==0
    assert v[6]["target"][2]==11 and v[8]["generation"]==3 and v[8]["status"]==0
    assert not v[9]["accepted"] and v[9]["code"]==2
    labels=[r["entities"][b["id"]]["components"]["Member"] for b in bodies]
    assert [m["slot"] for m in labels]==[2,1,1] and labels[2]["generation"]==3,labels
    return dict(unchanged=a["stateDigest"],labels=labels,reported=v)

if __name__=="__main__":
    with project() as p: print(json.dumps(verify(p),indent=2))
