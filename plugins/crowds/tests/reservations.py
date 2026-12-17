"""Simultaneous requests, stale handles, unavailable seats, occupancy and ageing."""
from common import *

def point(t=1,n=1,closed=0,**kw):
    slots=[[(i-(n-1)*.5)*1.6,0,0] for i in range(n)]
    return request(t,"interactionPoint",point=1,capacity=n,origin=[0,0,0],
        offsets=pad(slots,8),closed=closed,**kw)

def book(t,i,**args):return request(t,"reserve",point=1,id=i,**args)
def queue(t):return request(t,"queue",point=1)

def verify(p):
    calls=[point(),book(1,2),book(1,1,ttl=4),queue(3),book(4,1),queue(6),
        request(8,"release",id=1,token=1),request(9,"goal",id=1,destination=[3,0,0]),queue(100)]
    rows=[actor(1,[0,0,0]),actor(2,[0,0,-2])]
    a=run(p,100,calls,rows)
    b=run(p,100,[calls[0],calls[2],calls[1],*calls[3:]],rows[::-1])
    x=results(a);assert a["entities"]==b["entities"]
    assert a["stateDigest"]==b["stateDigest"],"Actor insertion order changed outcomes"
    assert x[3]["tokens"][0]==1 and x[3]["occupied"]==1 and x[3]["owners"][0]==1,x[3]
    assert x[4]["accepted"] and x[4]["detail"]==1
    assert not x[5]["occupied"] and x[5]["blocked"]&1 and x[5]["waiting"]==1 and x[5]["owners"][0]==0
    assert not x[6]["accepted"] and x[6]["code"]==11
    assert x[8]["owners"][0]==2 and x[8]["tokens"][0]==2
    # Closing an occupied position invalidates only its token. Re-open while it is vacating.
    rows=[actor(i+1,[(i-1)*1.6,0,0]) for i in range(3)]+[actor(4,[0,0,-3])]
    calls=[point(n=3),book(1,3,slot=3),book(1,1,slot=1),book(1,2,slot=2),book(1,4),
        queue(3),point(4,3,2),queue(5),request(6,"release",id=2,token=2),
        request(7,"release",id=1,token=1),queue(9),point(10,3),queue(32),
        request(33,"replace",id=2,generation=2,group=1,slot=2),
        book(34,2,generation=1),queue(35)]
    y=results(run(p,35,calls,rows))
    assert y[5]["occupied"]==7 and y[5]["waiting"]==1
    assert y[7]["occupied"]==5 and y[7]["waiting"]==2 and y[7]["closed"]==2
    assert not y[8]["accepted"] and y[9]["accepted"] and y[10]["blocked"]&1
    assert y[12]["owners"][1]==2 and y[12]["tokens"][1]!=2
    assert y[13]["accepted"] and y[14]["code"]==2 and not y[14]["accepted"]
    assert 2 not in y[15]["owners"] and y[15]["occupied"]==4
    # Class one joins later. A six-tick service delay gives the ordinary request priority.
    aged=[point(closed=1,aging=2),book(1,1),book(6,2,priority=1),point(7,aging=2),queue(8)]
    z=results(run(p,8,aged,[actor(1,[-1,0,-1]),actor(2,[1,0,-1])]))[-1]
    assert z["owners"][0]==1
    return dict(owner=x[3]["owners"][0],physicalHold=x[5],next=x[8],seats=y[5],
                closed=y[7],generationCode=y[14]["code"],aged=z["owners"][0],digest=a["stateDigest"])

if __name__=="__main__":
    with project() as p:print(json.dumps(verify(p),indent=2))
