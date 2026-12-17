"""Stress the installed neighbour query at its 256-actor capacity."""
import math
from common import actor, request, project, run


def members(layout):
    people=[]
    for i in range(256):
        if layout=='hash':
            # Distant positions share the low ten hash bits.
            z=i-128
            x=(z*83492791*pow(73856093,-1,1024)+512)%1024-512
            assert ((x*73856093)^(z*83492791))&1023==0
            pos=[x+.25,0.,z+.25]
        elif layout=='dense':
            pos=[(i//44)*11.-22,0.,0.]
        else:
            raise ValueError(layout)
        node=actor(i+1,pos,group=1,owner=2,monitor=1,footprint=[.27,.92])
        node['body'].update(kind='kinematic',sensor=True)
        people.append(node)
    return people


def check(p,layout):
    actors=members(layout)
    radius=1 if layout=='hash' else 2.6
    config=request(1,'configure',group=1,radii=[.1,radius,.87,1.25])
    calls=[config,request(2,'trace',id=1),request(3,'trace',id=128)]
    forward=run(p,3,calls,actors)
    backward=run(p,3,calls,actors[::-1])
    for key in ('stateDigest','entities','methods'):
        assert forward[key]==backward[key],(layout,key)
    peak=max(h['postPhysics']['fuel'] for h in forward['hooks'])
    assert peak<=3_800_000
    samples=[]
    for start in range(0,len(actors),64):
        calls=[config]+[request(2+i//8,'trace',id=start+i+1) for i in range(64)]
        report=run(p,9,calls,actors)
        samples.extend(m['result'] for m in report['methods'] if 'neighbours' in m['result'])
    points={row['id']:row['position'] for row in samples}
    assert sorted(points)==list(range(1,257))
    for row in samples:
        me=row['id']
        pos=points[me]
        peers=sorted((other for other,v in points.items()
                      if other!=me and math.dist(pos,v)<=radius),reverse=True)
        if layout=='hash':
            assert not peers
            x,_,z=map(math.floor,pos)
            assert ((x*73856093)^(z*83492791))&1023==0
        if layout=='dense':
            assert 31<=len(peers)<44 and all(points[other]==pos for other in peers)
        # Entries visit one cell in descending order. Keep the best eight
        # from the first 30 eligible peers, breaking ties by ascending ID.
        found=sorted(peers[:30],key=lambda i:(math.dist(pos,points[i]),i))[:8]
        assert row['neighbours']==found+[0]*(8-len(found)),(me,row['neighbours'],found)
        assert row['conflicts']==0 and bool(row['truncated'])==(len(peers)>8)
    print(layout,len(samples),'members checked, peak post-physics fuel',peak)


if __name__=='__main__':
    with project() as p:
        for layout in ('hash','dense'):
            check(p,layout)
