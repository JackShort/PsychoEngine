"""Prove that renderer instance counts have independent, named simulation budgets."""
from common import *
from math import dist

def stream(index,n,stride,origin):
    return request(1,"stream",stream=index,count=n,columns=50,origin=origin,direction=[0,0,1],
       spacing=[1.03,1.03],distance=26,speed=[1.2,2.7],stride=stride,
       tint=([.73,.19,.072] if index==1 else [.09,.44,.65]))

def collect(p,layers,ticks):
    init=[]
    for ix,(n,stride) in enumerate(layers,1):
        init.append(stream(ix,n,stride,[0,0,0] if ix==1 else [0,0,-24]))
    init.extend([request(12,"barrier",stream=1,distance=1.1,closed=True),
                 request(65,"barrier",stream=1,distance=1.1,closed=False)])
    for t in [11,33,64,ticks]:
        init.extend([request(t,"population",stream=i+1) for i in range(len(layers))])
    init.sort(key=lambda m:m['tick'])
    queries=[request(ticks,'pedestrians',stream=i+1,offset=j)
             for i,(n,_) in enumerate(layers) for j in range(0,n,32)]
    ids=set();origins=set();goals=set()
    hashes=[];cost=0;stages={}
    for seq in range(0,len(queries),60):
        calls=init+queries[seq:seq+60]
        r=run(p,ticks,calls)
        cost=max(cost,max(h['prePhysics']['fuel'] for h in r['hooks']))
        hashes.append(r['stateDigest'])
        for call,out in zip(calls,results(r)):
            a=call['args'];index=a["stream"];name=call["method"]
            if name=="population":
                stages.setdefault(call['tick'],{})[index]=out
            elif name=="pedestrians":
                for local,i in enumerate(out["ids"]):
                    if i==0:continue
                    assert i not in ids
                    pos=out["positions"][local];goal=out["goals"][local];state=out["state"][local]
                    ids.add(i);origins.add(tuple(pos));goals.add(tuple(goal))
                    assert 0<=state[2]<layers[index-1][1]
                    assert abs(dist(pos,goal)-state[1])<.00008
                    assert state[1]<26.248
            else:assert out["accepted"]
    n=sum(v for v,_ in layers)
    assert len(set(hashes))==1 and set(range(257,257+n))==ids
    assert len(goals)==n and len(origins)==n
    assert stages[64][1]['waiting'] and stages[64][1]['longest']>0
    for i,(size,stride) in enumerate(layers,1):
        row=stages[ticks][i]
        assert row["count"]==size and row["logical"]==n and row['minimum']>=.59996
        assert row['replans']==(2*size if i==1 else 0)
        assert row["age"]<stride and row["checks"]>0
    return dict(ticks=ticks,actors=n,uniqueIDs=len(ids),destinations=len(goals),batches=len(hashes),
         digest=hashes[0],peakFuel=cost,layers=layers,measurements=stages)

def verify(p):
    return dict(market=collect(p,[(1000,1)],160),district=collect(p,[(1000,1),(4000,8)],88))
if __name__=="__main__":
    with project() as p:print(json.dumps(verify(p),indent=2))
