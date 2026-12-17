"""Flock ablations, moving obstacles and current-driven curved approaches."""
from common import *
import math

def positions(report,count):
    return [r['positions'][:count] for r in results(report) if "positions" in r]

def separation(points):
    return min(math.dist(p,q) for i,p in enumerate(points) for q in points[i+1:])

def flights(p,off=None,reverse=False):
    pack=[actor(i+1,[(i%4-1.5)*1.12,8+(.42 if i%2 else -.28),-6-i//4*1.3],radius=.22)
        for i in range(8)]
    hazard=dict(id="glider",at=[-2,8.1,0],body=dict(kind="dynamic",terrain=False,gravityScale=0,
       velocity=[1.24,0,0],mass=120,friction=0,shape=dict(type="sphere",radius=.54)),
       components=dict(Obstacle=dict(margin=.32)))
    weights=[.95,.54,.36,1.3]
    if off is not None:weights[off]=0
    calls=[request(1,"configure",group=1,volume=True,limits=[3.8,8,6,.15],bounds=[7,9.4],
       weights=weights,radii=[.28,2.9,1.2,1],style=3),
       request(1,"formation",group=1,shape=1,columns=4,spacing=[1.02,1.08]),
       request(1,"move",group=1,destination=[-.88,8.7,9])]
    for t in range(6,241,6):
        calls.append(request(t,"page"))
    entities=pack+[hazard]
    if reverse:entities.reverse()
    r=run(p,240,calls,entities)
    frames=positions(r,8)
    minsep=min(map(separation,frames))
    clear=min(math.dist(q,[-2+1.24*(6*i-1)/60,8.1,0])-.76 for i,frame in enumerate(frames,1) for q in frame)
    speed=[];alignment=[];scatter=[]
    for page in results(r)[3:]:
        v=[e[:3] for e in page['motions'][:8]]
        avg=[sum(q)/len(v) for q in zip(*v)]
        speed.append(math.hypot(*avg))
        alignment.append(speed[-1]/max(1e-5,sum(math.hypot(*q) for q in v)/len(v)))
        center=[sum(q)/len(v) for q in zip(*page['positions'][:8])]
        scatter.append(max(math.dist(q,center) for q in page['positions'][:8]))
    lo,hi=[op(q[1] for frame in frames for q in frame) for op in (min,max)]
    return dict(minimumM=minsep,clearanceM=clear,heights=[lo,hi],meanAlignment=sum(alignment)/len(alignment),
            maxSpreadM=max(scatter),final=frames[-1],digest=r["stateDigest"],track=frames)

def school(p,current):
    entities=[]
    calls=[]
    for group,direction in enumerate([-1,1],1):
        for k in range(3):
            entities.append(actor((group-1)*3+k+1,[direction*(.52+.48*k),-4+.15*k,-5.8-.12*k],
                                  group=group,radius=.16))
        calls.extend([request(1,"configure",group=group,volume=True,limits=[4.1,15,8,.08],
            bounds=[-5,-2.5],current=current,weights=[.83,.23,.42,1.13],
            radii=[.13,1.5,.7,1],style=4),
            request(1,"formation",group=group,shape=1,columns=3,spacing=[.56,.68])])
        for t,x,y,z in [(1,2.1,-3.7,-2.2),(65,2.5,-3.5,1.5),(131,1.7,-4.2,4.5),(187,.87,-4.45,7.2)]:
            calls.append(request(t,"move",group=group,destination=[x*direction,y,z]))
    barrier=dict(id="reef",at=[0,-4,0],body=dict(kind="static",shape=dict(type="box",halfExtents=[1.1,3,.7])),
                  components=dict(Obstacle=dict(margin=.17)))
    for tick in range(5,271,5):calls.append(request(tick,'page'))
    r=run(p,270,sorted(calls,key=lambda c:c['tick']),entities+[barrier])
    pages=[x for x in results(r) if 'positions' in x]
    track=[x['positions'][:6] for x in pages]
    depth=[op(x[1] for row in track for x in row) for op in (min,max)]
    gaps=[math.dist([sum(x[i] for x in row[:3])/3 for i in range(3)],
                    [sum(x[i] for x in row[3:])/3 for i in range(3)]) for row in track]
    crossed=min(abs(q[0]) for row in track for q in row if abs(q[2])<=.7)
    joined=next((r["tick"] for r in pages if all(x[3]==2 for x in r['motions'][:6])),None)
    return dict(depth=depth,clearanceM=crossed-1.26,minimumM=min(map(separation,track)),maxGapM=max(gaps),
        finalGapM=gaps[-1],regrouped=joined,final=track[-1],digest=r['stateDigest'],track=track)

def diff(a,b):
    return max(math.dist(x,y) for r,s in zip(a["track"],b["track"]) for x,y in zip(r,s))

def qualification(p):
    base=flights(p);reverse=flights(p,reverse=True)
    assert reverse==base
    ablations=[flights(p,off=i) for i in range(4)]
    changes=[diff(base,x) for x in ablations]
    current=school(p,[.25,0,.18]);calm=school(p,[0,0,0]);change=diff(current,calm)
    del base['track'],current['track'],calm['track']
    report=dict(flock=base,ablationDisplacementM=changes,school=current,calm=calm,currentDisplacementM=change)
    print(json.dumps(report,indent=2))
    assert min(changes)>.005 and base['minimumM']>.42 and base['meanAlignment']>.6
    assert base['heights'][0]>=7 and base['heights'][1]<=9.4 and base['clearanceM']>-.04
    assert change>.005
    for r in (current,calm):
        assert r["clearanceM"]>=-.005 and r["minimumM"]>.29 and r["regrouped"] is not None
        assert -5<=r['depth'][0]<r['depth'][1]<=-2.5 and r['maxGapM']>2*r['finalGapM']
    return report

if __name__=="__main__":
    with project() as p:qualification(p)
