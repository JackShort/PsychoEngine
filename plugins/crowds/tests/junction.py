"""Measure signed body clearance, admission order and closure safety."""
from common import *
import math,argparse

def pair(angle=90,turn=0,center=(0.,0.,0.),gap=1.3,radius=.28,count=1,columns=1,
         spacing=.8,travel=3,speed=1.2,reverse=False,quantum=180):
    commands=[]
    for i,theta in enumerate((turn,turn+angle),1):
        a=math.radians(theta)
        d=[math.cos(a),0.,math.sin(a)]
        origin=[x-gap*y for x,y in zip(center,d)]
        args=dict(stream=i,count=count,columns=columns,origin=origin,direction=d,speed=[speed,speed],
            acceleration=20,radius=radius,distance=travel,stride=1)
        if count>1:args.update(spacing=[spacing,spacing])
        commands.append(request(1,'stream',**args))
    return commands+[request(1,'junction',stream=2 if reverse else 1,other=1 if reverse else 2,quantum=quantum)]

def every_step(p):
    trajectory=[]
    common=None
    for first in range(2,302,60):
        calls=pair()+[request(t,'pedestrians',stream=i)for t in range(first,first+60) for i in (1,2)]
        r=run(p,301,calls)
        out=results(r)
        assert all(x['accepted']for x in out[:3])
        if common is None:common=r['stateDigest']
        assert common==r['stateDigest']
        for a,b in zip(out[3::2],out[4::2]):
            assert a['tick']==b['tick']==len(trajectory)+1
            p1,p2=a['positions'][0],b['positions'][0]
            trajectory.append(dict(tick=a['tick'],gap=math.dist(p1,p2)-.56,positions=[p1,p2],
                held=[a['heldTicks'][0],b['heldTicks'][0]],arrivals=[a['state'][0][3],b['state'][0][3]]))
    back=run(p,301,pair(reverse=True))
    assert back['stateDigest']==common
    assert len(trajectory)==300 and all(trajectory[-1]['arrivals'])
    assert min(t['gap']for t in trajectory)>.12
    assert max(t['held'][1]for t in trajectory)>0
    return dict(digest=common,positions=trajectory,minimum=min(t['gap']for t in trajectory),arrivals=trajectory[-1]['arrivals'])

def tilted(p):
    # A change of origin and heading, an acute intersection, three columns.
    setup=pair(angle=67,turn=-19,center=(12.,1.5,-6.),gap=3.58,count=12,columns=3,travel=10.5,speed=2.9,quantum=25)
    orders=setup+[request(t,'admission',stream=1,open=op)for t,op in ((66,False),(147,True))]
    rows=[];common=None
    for first in range(2,602,60):
        calls=orders+[request(t,'pedestrians',stream=i)for t in range(first,first+60)for i in (1,2)]
        # Commands run in declaration order. A closure can advance the
        # transaction's tick while the observed positions still refer to
        # the previous integration.
        calls.sort(key=lambda e:e['tick'])
        r=run(p,600,[c for c in calls if c['tick']<=600])
        if common is None:common=r['stateDigest']
        assert common==r['stateDigest']
        assert all(x.get('accepted',True)for x in results(r))
        pages=[x for x in results(r)if 'positions'in x]
        for a,b in zip(pages[::2],pages[1::2]):
            assert a['integrated']==b['integrated']==len(rows)+1
            assert a['tick']-a['integrated']==int(a['tick'] in (66,147) and a['integrated']in(65,146))
            gap=min(math.dist(x,y)-.56 for x in a['positions'][:12] for y in b['positions'][:12])
            rows.append(dict(tick=a['integrated'],minimum=gap,arrived=[sum(x[3]>0 for x in arm['state'])for arm in (a,b)]))
    calls=orders+[request(t,'crossing',stream=i)for t in (63,67,78,122,147,148,215,300,420,600) for i in (1,2)]
    calls.sort(key=lambda c:(c['tick'],c['method']!='crossing'))
    r=run(p,600,calls)
    reports=[c for c in results(r)if 'section'in c]
    for a,b in zip(reports[::2],reports[1::2]):
        assert a['token']==b['token']and a['owner']==b['owner']
        assert not a['inside']*b['inside']
        assert not a['grant']or not b['grant']
        assert math.dist(a['center'],[12.,1.5,-6.])<1e-4
    closure=[j for j in reports[::2] if not j['open']]
    assert closure and len({j['admitted']for j in closure})==1
    assert closure[0]['inside']>0 and all(not j['grant']for j in closure),closure
    assert r['stateDigest']==common and rows[-1]['arrived']==[12,12],rows[-1]
    assert min(row['minimum']for row in rows)>.12
    return dict(digest=common,minimum=min(row['minimum']for row in rows),samples=rows,arms=reports)

def refusals(p):
    trials=[]
    for change,expected in [('angle',21),('altitude',21),('stride',21),('goals',22),('duplicate',15),
                             ('redirect',22),('barrier',22),('missing',1),('same',4)]:
        calls=pair()
        if change=='angle':calls=pair(angle=4)
        if change=='altitude':calls[0]['args']['origin'][1]=4.
        if change=='stride':calls[1]['args']['stride']=2
        if change=='goals':calls[0]['args']['distance']=1.
        if change=='duplicate':calls.append(calls[-1])
        if change=='redirect':calls.append(request(1,'redirect',stream=1,id=257,distance=1.2))
        if change=='barrier':calls.append(request(1,'barrier',stream=2,distance=1.7,closed=True))
        if change=='missing':calls[-1]['args']['other']=3
        if change=='same':calls[-1]['args']['other']=1
        blocked=run(p,4,calls)
        outcome=results(blocked)[-1]
        assert not outcome['accepted']and outcome['code']==expected,(change,outcome)
        assert run(p,4,calls[:-1])['stateDigest']==blocked['stateDigest'],change
        trials.append(dict(reason=change,result=outcome))
    return trials

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    args=parser.parse_args()
    with project() as p:
        data=dict(lock=p.call('plugin.package.list')['lock']['crowds'])
        for check in (every_step,tilted,refusals):
            r=check(p);data[check.__name__]=r
            gb.write(args.output,data)
            print(check.__name__,r.get('minimum')if isinstance(r,dict)else len(r),flush=True)
