"""Score one revision across CPU, sealed-player and browser runs."""
from lab import *
from inspect_fields import viewer
from showcase import DETAILED
from math import sqrt,hypot,isfinite
import argparse

def close(a,b,e):
    assert abs(a-b)<=e,(a,b,e)
def mechanics(key,states,layers):
    rows={r['tick']:r['state']for r in states}
    packet={(r['tick'],r['solver']):r for r in layers}
    if key in ('flood','fountain'):
        assert rows[601]['requested']==601 and not rows[601]['closed'] and not rows[601]['confirmed']
        assert rows[602]['confirmed'] and rows[602]['closed']==602
        assert rows[602]['status']['flowM3s']==0 and not rows[602]['status']['sourceActive']
        v=rows[601]['volume']
        assert v['tick']==600
        if key=='flood':
            close(v['contained'],10.,.1)
            close(v['meanDepth'],.5,.005)
            last=rows[1240]
            assert last['volume']['wetCells']==0 and last['volume']['contained']<1e-6
            assert last['sensor']['enters']==last['sensor']['exits']==1
            return dict(filled=v,dry=last['volume'],events=last['sensor'])
        close(v['contained'],.8,.0008)
        close(v['transit'],.02,.00002)
        close(rows[666]['volume']['reservoir'],.8,.0008)
        jet=packet[108,5]
        height=jet['header'][8][0]
        speed=jet['header'][14][3]
        parcels=sorted(jet['particles'],key=lambda x:x[7])
        largest=max(sqrt(sum((a-b)**2 for a,b in zip(p[:3],q[:3])))for p,q in zip(parcels,parcels[1:]))
        assert len(parcels)==60 and speed>2 and largest<.1
        assert max(p[1]for p in parcels)>1. and min(p[1]for p in parcels)>=height-.00001
        return dict(warm=v,recovered=rows[666]['volume'],largestSpacing=largest,impact=speed,peak=max(p[1]for p in parcels))
    if key=='vortex':
        assert rows[115]['tangent']>0>rows[123]['tangent']
        spin=[]
        for tick in (115,194):
            a=packet[tick,4]
            points=a['particles']
            moment=sum((p[0]-1.8)*p[5]-(p[1]-1.8)*p[4]for p in points)/len(points)
            spin.append(moment)
        assert spin[0]>1 and spin[1]<-.25,spin
        return dict(tangents=[rows[t]['tangent']for t in (115,123)],specificAngularMomentum=spin)
    if key=='volcano':
        front=[rows[t]['profile']['activeCells']for t in (10,54,171,302)]
        assert front==sorted(front)and front[0]<front[-1]
        assert rows[171]['secondary']['activeCells']>0
        return dict(wet=front,profile=rows[171]['secondary'])
    samples=[]
    for t in (68,102,146,201,378):
        a=packet[t,2]
        occupied=[j for j,x in enumerate(a['data'])if x[7]]
        mass=sum(x[3]for x in a['data'])
        drift=sum(x[3]*x[0]for x in a['data'])/max(1e-6,mass)
        assert all(a['data'][j][3]==0 for j in occupied)
        samples.append(dict(tick=t,integratedDensity=mass,weightedFlow=drift,solidCells=occupied,
              visibility=rows[t]['visibility']))
    assert samples[0]['solidCells']!=samples[1]['solidCells'] and samples[1]['solidCells']!=samples[2]['solidCells']
    assert samples[0]['weightedFlow']>0>samples[2]['weightedFlow']
    assert samples[-1]['visibility']['opticalDepth']<samples[-2]['visibility']['opticalDepth']*.6
    return dict(slices=samples)

def graphics(folder,key,checks):
    output={}
    for quality in ('standard','compact'):
        record=read(folder/quality/'frames.json')
        assert record['guest']==read(folder/'author.json')['guest']
        coverage=[];custom=[];errors=[];disagreement=[]
        for frame in record['frames']:
            assert frame['matchedBytes']==27136
            covered=[]
            for r in frame['regions']:
                m=r['metrics']
                assert m['segments']%(64 if quality=='standard' else 32)==0
                covered.append(m['covered'])
                if key=='vortex':
                    for probe,expected in zip(r['probes'],checks['angular']['probes']):
                        for j in range(3):
                            custom.append(abs(probe[4+j]-expected[j]*(1 if frame['tick']<121 else -1)))
                if frame['label']in ['stream','full','steady','basin']:
                    errors.extend(abs(p['residual'])for p in r['delta']if p['solverTick']>0)
                if r['header'][1]<3:
                    disagreement.extend(abs(p['residual'])for p in r['delta'])
            coverage.append(dict(frame=frame['label'],tick=frame['tick'],covered=covered))
        assert max(sum(f['covered'])for f in coverage)>80
        if key=='volcano':assert all(x>0 for x in coverage[2]['covered'])
        if custom:assert max(custom)<.00008,max(custom)
        if errors:assert max(errors)<.025,max(errors)
        output[quality]=dict(captures=coverage,profile=record['profile'],device=record['host'],adapter=record['adapter'],
            timing=record['cost']['summaryMs'],passes=record['cost']['passMs'],peakBytes=record['cost']['maxBytes'],
            maximumCustomFieldError=max(custom,default=None),maximumSurfaceError=max(errors,default=None),
            maximumDensityDifference=max(disagreement,default=None),seek=record['restore'])
    return output

def one(folder,checks):
    a=read(folder/'author.json');key=a['name']
    assert a['manifest']==checks['package']['manifest']
    layers=viewer(folder)
    states=read(folder/'samples.json')
    simulation=mechanics(key,states,layers)
    evidence=graphics(folder,key,checks)
    ledger=read(folder/'parity.json')
    assert ledger['seek']==ledger['restore']==ledger['native']==states[-1]['digest']
    return dict(key=key,build=a['build'],lock=a['lock'],simulation=simulation,graphics=evidence,authority=ledger)

def detailed(folder,key):
    a=read(folder/'author.json')
    states=read(folder/'samples.json')
    ledger=read(folder/'parity.json')
    assert ledger['seek']==ledger['restore']==ledger['native']==states[-1]['digest']
    profiles={}
    for quality in ('standard','compact'):
        d=read(folder/f'detail-{quality}.json')
        assert d['build']==a['build']and d['first']==d['paused']==d['again']and d['sought']==d['restored']
        cost=read(folder/quality/'frames.json')['cost']
        profiles[quality]=dict(tick=d['tick'],steady=d['agree'],timing=cost['summaryMs'],passes=cost['passMs'],peakBytes=cost['maxBytes'])
    film,loss=read(folder/'film.json'),read(folder/'recovery.json')
    assert film['both']['sha256']==film['again']['sha256']
    return dict(key=key,build=a['build'],lock=a['lock'],profiles=profiles,film=film,recovery=loss,authority=ledger)

def full(folder):
    checks=read(folder/'checks.json')
    records={}
    for name in ['fountain','flood','fire','volcano','vortex']:
        records[name]=one(folder/name,checks)
        print('PASS',name,records[name]['authority']['trace'])
    for name in DETAILED:
        records[name]=detailed(folder/name,name)
        print('PASS',name,records[name]['authority']['trace'])
    comparisons={'package':checks['package'],'templates':records,'planner':read(folder/'planner.json')}
    for method,path in [('edge','handoff.json'),('cinema','vortex/cinema.json'),('sprites','vortex/volume.json'),
            ('recovery','fountain/recovery.json'),('fallback','removed/after.json'),('cache','vortex/playback.json')]:
        comparisons[method]=read(folder/path)
    save(folder/'results.json',comparisons)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('folder',type=Path)
    full(p.parse_args().folder)
