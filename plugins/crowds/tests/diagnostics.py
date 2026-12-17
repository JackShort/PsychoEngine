"""Distinguish reachable deadlock, queue waits, no path, oscillation and clean travel."""
from common import *
from reservations import point,book,queue


def verify(p):
    def trace(t):return request(t,"trace",id=1)
    def move(t,z,field=0):return request(t,"move",group=1,destination=[0,0,z],field=field)
    def sample(calls,bodies=None,last=252):
        r=run(p,last,calls,bodies or [actor(1,[0,0,0])])
        return [m["result"] for m in r["methods"] if "since" in m["result"]]
    nodes=request(1,"nodes",first=1,count=3,points=pad([[0,0,0],[0,0,2],[0,0,4]]))
    oneWay=request(1,"links",first=1,count=2,rows=pad([[2,1,2,1],[2,3,2,1]]))
    field=request(1,"flowField",goal=3,field=1)
    absent=sample([nodes,oneWay,field,move(1,4,1),trace(8),trace(240)])
    waiting=sample([point(closed=1),book(1,1),trace(10),trace(240)])
    # Fully constrained by a core body. No navigation exception, no approved wait.
    wall=dict(id="wall",at=[0,0,.5],body=dict(kind="static",shape=dict(type="box",halfExtents=[10,8,.22])))
    held=sample([move(1,6),trace(5),trace(82),trace(142),trace(236),trace(252)],
                [actor(1,[0,0,0]),wall])
    switch=sample([move(1,6),move(15,-6),move(30,6),move(45,-6),trace(53),trace(64)])
    free=sample([move(1,4),trace(5),trace(80),trace(240)])
    def row(v):
        keys=("tick","id","since","status","stalled","point","rank","reversals","remaining","progress","field",
              "requested","accepted","position","next","order","target","blockedBy")
        return {key:v[key] for key in keys}
    result={k:list(map(row,rows)) for k,rows in {
        "directedUnreachable":absent,"closedQueue":waiting,"physicalDeadlock":held,
        "opposingOrders":switch,"free":free}.items()}
    assert all(x["status"]==4 and x["field"]==1 and x["next"]==0 for x in absent),absent
    assert all(x["status"]==8 and x["point"]==x["rank"]==1 and not x["stalled"] for x in waiting),waiting
    assert held[-1]["status"]==11 and held[-1]["stalled"]>=180 and held[-1]["remaining"]>4,held
    assert held[-1]["position"][2]<.03 and held[-1]["requested"][2]>.01,held
    assert any(x["status"]==10 for x in held),held
    assert all(x["status"]==12 and x["reversals"]>=3 for x in switch),switch
    assert [x["status"] for x in free]==[1,1,2] and free[-1]["remaining"]<=.08,free
    return result

if __name__=="__main__":
    with project() as p: print(json.dumps(verify(p),indent=2))
