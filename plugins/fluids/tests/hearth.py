"""A real exported game and a native control for the thermal light."""
import argparse,subprocess
from lab import *
from showcase import launch,rehearse

def firelight():
    demo=recipe('fire')
    demo['regions'][0]['radiator']=dict(enabled=True,fullHeatK=2110,ambientK=300,
            areaPerM3=.0032,emissivity=.75,maxRadius=5.5,cutoffLux=1.2,
            scattering=.3,priority=11)
    return demo

def author_fire(dest):
    client=fresh(dest)
    report=launch(client,'fire',definition=firelight())
    picks=[(2,'coal'),(4,'kindle'),(8,'flare'),(68,'plume'),(102,'veil'),(146,'settle'),
           (200,'draft'),(202,'shut'),(214,'embers'),(230,'dim'),(260,'cooled'),(378,'cold')]
    report['route']=sorted([(n+k,key+('-probe' if k else '')) for n,key in picks for k in (0,1)])
    save(dest/'author.json',report)
    rehearse(client,report)
    samples={r['tick']:r for r in read(dest/'samples.json')}
    first=samples[9]['state']['radiation']
    assert first['published'] and first['lightId']==report['plan']['ids']['chimney']
    table=[]
    for tick,key in picks:
        q=samples[tick+1]['state']['radiation']
        assert q['found'] and q['enabled'] and q['tick']==tick and not q['outOfBounds']
        row=dict(tick=tick,name=key,digest=samples[tick]['digest'],light=q)
        table.append(row)
        print(tick,key,round(q['lumens'],2),'lm',round(q['powerW'],1),'W',q['position'],flush=True)
    assert table[-1]['light']['published'] is False
    assert all(row['light']['limited'] is False for row in table)
    save(dest/'lights.json',table)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('folder',type=Path)
    p.add_argument('--browser',action='store_true')
    p.add_argument('--existing',action='store_true')
    args=p.parse_args();dest=args.folder.resolve()
    if not args.existing:author_fire(dest)
    if args.browser:
        subprocess.run([SDK/'scripts/with-env','node',HERE/'hearth.mjs',dest],check=True)
