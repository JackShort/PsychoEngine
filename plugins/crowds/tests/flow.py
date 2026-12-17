"""Independent reference by exhaustive repeated relaxation on a directed multilevel network."""
from common import *
import math

POINTS=[[0,0,0],[1,0,0],[2,0,0],[3,0,0],[1,0,1],[3,0,1],[3,6,1],[3,6,0],[3,6,-1],[3,0,-1]]
EDGES=[[1,2,1,2],[2,3,1,1],[3,4,1,2],[2,5,2,2],[5,6,1,2],[6,4,1,2],
       [6,7,4,1],[7,8,2,2],[8,4,3,2],[9,8,3,3],[4,10,2,3],[1,4,.1,.1],[1,4,.1,4]]

def oracle(closed):
    d={4:0}
    for _ in POINTS:
        for i,(a,b,c,w) in enumerate(EDGES,1):
            if w<.6 or i in closed or b not in d or i==13:continue
            d[a]=min(d.get(a,math.inf),d[b]+c)
    return d

def network():
    return [request(1,"nodes",first=1,count=len(POINTS),points=pad(POINTS),
          floors=pad([0,0,0,0,0,0,1,1,1,0],empty=0)),
         request(1,"links",first=1,count=len(EDGES),rows=pad(EDGES),flags=pad([0]*12+[2],empty=0)),
         request(1,"flowField",field=1,goal=4,budget=2,allow=1),
         request(1,"flowField",field=2,goal=4,budget=2,allow=1),
         request(1,"move",group=1,field=1,destination=POINTS[3]),
         request(1,"move",group=2,field=2,destination=POINTS[3])]

def test(p):
    calls=network()+[request(9,"link",id=2,open=False),request(18,"link",id=2,open=True)]
    for t in [2,8,9,10,17,18,26]:
        calls.extend([request(t,"planner",field=2),*[request(t,"flowCell",field=1,id=j) for j in range(1,11)]])
    calls.sort(key=lambda x:x["tick"])
    r=run(p,26,calls);rows=results(r);stats={};done=0
    for c,row in zip(calls,rows):
        t=c["tick"]
        if c["method"]=="planner":
            stats[t]=row
            assert row["hits"]==1 and row["field"]==1 and row["shared"]==2,row
            assert row["work"]<=2 and row["status"]==({2:3,9:5,10:5,18:5}.get(t,1)),(t,row)
        elif c["method"]=="flowCell":
            if t not in [8,17,26]:
                if t==9:assert not row["settled"] and row["next"]==0,row
                continue
            d=oracle({2} if t==17 else set())
            j=c['args']['id'];assert row["distance"]==d.get(j,-1),(t,j,row)
            if j in d and j!=4:
                a,b,cost,width=EDGES[row["link"]-1]
                assert a==j and b==row["next"] and d[a]==d[b]+cost and d[a]>d[b] and width>=.6
            else:assert row["next"]==0 and row["status"]==(2 if j==4 else 4)
            done+=1
        else:assert row["accepted"],row
    assert stats[26]["invalidations"]==2
    return dict(verified=done,planner=stats)

if __name__=="__main__":
    with project() as p: print(json.dumps(test(p),indent=2))
