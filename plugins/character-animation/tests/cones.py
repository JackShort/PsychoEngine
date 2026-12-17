"""Check nonidentity alignment and near-boundary angular constraints."""
from itertools import product
from math import cos, dist, hypot, sin, sqrt
from api import *
from author.physics import cone_stops,rotate

def check():
    a=[0.05,-.25,.3]
    b=[-.08,.03,.1]
    q=[0,sqrt(.5),0,sqrt(.5)]
    options=dict(anchorA=a,anchorB=b,rest=q,lever=.27,reserve=.08)
    axes=[tuple(x/hypot(*d) for x in d) for d in product((-1,0,1),repeat=3) if any(d)]
    samples=0
    for hinge in (None,axes[7]):
        rows=cone_stops('one','two',.68,hingeB=hinge,**options)
        assert len(rows)==(6 if hinge is None else 2)
        for axis in (axes if hinge is None else [hinge]):
            for angle in (0.,.19,.68):
                correction=(*[x*sin(angle/2) for x in axis],cos(angle/2))
                ratios=[]
                for row in rows:
                    x=[u-v for u,v in zip(row['anchorA'],a)]
                    y=[u-v for u,v in zip(row['anchorB'],b)]
                    separation=dist(x,rotate(q,rotate(correction,y)))
                    ratios.append(separation/row['kind']['length'])
                if angle==0:assert max(ratios)<1e-12
                if angle==.19:assert max(ratios)<1.
                if angle==.68:assert max(ratios)>1.
                samples+=1
    for kw in [dict(rest=[.4,0,0,0]),dict(lever=-1),dict(reserve=1.),dict(hingeB=(0,0,0))]:
        try:cone_stops('one','two',.8,**kw)
        except ValueError:continue
        raise AssertionError(kw)
    print('cone alignment cases',samples)

if __name__=='__main__':check()
