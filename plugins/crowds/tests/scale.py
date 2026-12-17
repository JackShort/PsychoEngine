"""Frame costs of real dynamics. The four-group layout is an ABI probe, not Four Banners."""
from common import *


def verify(p):
    out=[]
    for n in (8,50,120,200,240,256):
        many=n==240
        bodies=[]
        for i in range(n):
            if many:
                if i<200:
                    group,slot=i//50+1,i%50
                    x=(group-2.5)*13+slot%10-4.5
                    z=-(slot//10)
                else:group,x,z=5,i-219.5,-8
            else:group,x,z=1,i%16-7.5,-(i//16)
            bodies.append(actor(i+1,[x,0,z],group=group))
        calls=[]
        for g in range(1,6 if many else 2):
            center=(g-2.5)*13 if many and g<5 else 0
            width=(40 if g==5 else 10) if many else 16
            calls.extend([request(1,"configure",group=g),
                request(1,"formation",group=g,columns=width,spacing=[1,1]),
                request(1,"move",group=g,destination=[center,0,2 if g==5 else 10])])
        calls.extend(request(8,"page",first=k) for k in range(1,n+1,32))
        r=run(p,8,calls,bodies)
        assert all(c["accepted"] for c in results(r) if "accepted" in c)
        ids=[j for row in results(r) if "ids" in row for j in row["ids"] if j]
        assert ids==list(range(1,n+1)),ids
        assert all(r["entities"][b["id"]]["body"]["translation"][2]>b["at"][2] for b in bodies)
        if n in (240,256):
            replica=run(p,8,calls,bodies[::-1])
            assert r["stateDigest"]==replica["stateDigest"]
            assert r["entities"]==replica["entities"]
        out.append(dict(active=n,groups=5 if many else 1,bindings=r["records"],orderVerified=n in (240,256),
             digest=r["stateDigest"],pre=max(k["prePhysics"]["fuel"] for k in r["hooks"]),
             post=max(k["postPhysics"]["fuel"] for k in r["hooks"]),ids=ids,
             first=r["entities"]["m001"]["body"]["translation"]))
    return out


if __name__=="__main__":
    with project() as p: print(json.dumps(verify(p),indent=2))
