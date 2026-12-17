"""Exercise every installed method budget, including fully occupied tables."""
import argparse
from collections import defaultdict
from pathlib import Path
from weather import Suite, m, batch, cfg, field, region, sample, guestbuild, build

def crowded(s):
    actor=dict(id='mast',at=[0,0,0],body=dict(kind='static',shape=dict(type='box',halfExtents=[1]*3)))
    calls=[cfg(span=[200,100,200],resolution=[8,4,8],lanes=255,windAxis=[1,0,0],layers=2)]
    # Insert in descending order for the sorted tables. Every sample lies
    # inside all features and away from the axis of each local flow.
    for i in range(8,0,-1):
        t=10-i
        calls.extend([
            region(i,t,mask=524287,radii=[400,300,500],wind=[8,0,1],turbulence=6,
                   gust=[15,2,1],rain=.8,shape=3,priority=i,fade=35),
            m('setFlow',t,id=i,axis=[.1,.3,.5],radius=800,radial=20,swirl=10),
            m('setCloud',t,id=i,mask=16383,center=[0,-50,0],extent=[500,200,500],
              anvil=.9,erosion=.9,shape=4,layer=1+i%2,procedural=True),
            m('setSurface',t,id=i,mask=127,wetness=.25,snowCover=.6,standing=.5,shelter=i==1),
            m('strike',t,id=i,startTick=25+i),
            m('transition',t,id=i,field=16,value=[.6,0,0],duration=50,easing=1),
            m('setPrecip',t,id=i),m('attach',t,id=i,target='mast')])
    calls.extend([
        m('attachment',10,id=8),m('effects',10,layers=2),m('profile',10,id=8),
        m('inspect',10,id=8),m('cloud',10,id=8),m('surface',10,id=8),
        m('events',10,cursor=7),m('branch',10,id=1),m('status',10),m('budget',10),
        sample(10,1,1,1),field(10,1,1,1),
        batch([[j,j+1,j+2] for j in range(1,5)],10),
        *[m('contribution',10,kind=j,cursor=7,point=[1,1,1]) for j in (1,2,3)],
        m('removeRegion',11,id=1),m('removeCloud',11,id=1),m('removeSurface',11,id=1),
        m('enabled',11,active=False),m('enabled',12,active=True)])
    s.call(*calls,entities=[actor],replay=True)
    results={c['method']:c['result'] for c in s.reports[-1]['methods']}
    assert all(results['status'][field]==8 for field in ('regions','clouds','surfaces','events'))
    assert results['budget']['activeTransitions']==8
    assert results['sampleBatch']['sheltered']==[True]*4

def main():
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--report',type=Path)
    args=cli.parse_args()
    with guestbuild.sandbox() as p:
        s=Suite(p)
        s.install()
        crowded(s)
        # One fully reserved public tick with 256 sampled positions.
        points=[[float(k),1,1] for k in range(4)]
        records=s.call(cfg(),region(mask=4,wind=[8,0,1]),
                       *[batch(points) for _ in range(64)],replay=True)
        assert len(records)==66 and all(r['wind']==[[8,0,1]]*4 for r in records[2:])
        full_tick=s.reports[-1]['methods'][2:]
        for fixture in (s.regions,s.ramps,s.wind,s.clouds,s.surfaces,s.strikes,s.field,s.limits,s.attachments):
            fixture()
        costs=defaultdict(list)
        for r in s.reports:
            for obs in r['methods']:
                costs[obs['method']].append(obs['cost'])
        methods=build.simulation()['methods']
        assert set(costs)==set(methods)
        rows={}
        for name,samples in sorted(costs.items()):
            limit=samples[0]['fuelLimit']
            peak=max(item['fuel'] for item in samples)
            assert all(item['fuelLimit']==limit for item in samples)
            assert limit==methods[name]['fuel'] and 0 < peak < limit <= 240000,(name,peak,limit)
            rows[name]=dict(peak=peak,limit=limit,count=len(samples))
        report=dict(installed=s.checks['installed'],methods=rows,postPhysicsPeak=max(s.fuels),
                    fullTick=dict(methods=len(full_tick),positions=4*len(full_tick),
                        fuel=sum(m['cost']['fuel'] for m in full_tick),
                        reserved=sum(m['cost']['fuelLimit'] for m in full_tick)))
        if args.report:guestbuild.write(args.report,report)
        print('Verified',len(rows),'method budgets, peak hook',max(s.fuels))

if __name__=='__main__':
    main()
