"""Compare displacement, normal and vertical speed against the committed query."""
from pathlib import Path
from statistics import mean
import math,json,sys

def read(root,name):
    return json.loads((root/(name+'.json')).read_text())

def rms(it):
    return math.sqrt(mean(t*t for t in it))

def entries(root):
    native=read(root,'native')
    gpu=read(root,'gpu')
    assert native['build']==gpu['build'] and native['release']==gpu['release']
    assert len(native['runs'])==len(gpu['runs'])==4
    rows=[]
    for trial,run in zip(native['runs'],gpu['runs']):
        seed=str(run['seed'])
        assert trial['weather']['seed']==run['seed']
        assert len(trial['frames'])==len(run['frames'])==50
        for w,s in zip(trial['frames'],run['frames']):
            assert w['digest']==s['digest'] and w['tick']==s['tick']
            assert len(native['stations'])==len(w['water'])==len(s['field'])
            packet=s['packet']
            cx,cz=trial['weather']['current']
            speed=math.hypot(packet[4]-cx,packet[6]-cz)
            for (name,u,v),position,sensor,measured in zip(native['stations'],w['points'],w['water'],s['field']):
                h,d,dx,dz,p,q,px,pz,foam,prop=measured
                y,dy,*normal=sensor
                def error(a,b):
                    cosine=(-normal[0]*a+normal[1]-normal[2]*b)/math.hypot(a,1,b)
                    return math.degrees(math.acos(max(-1,min(cosine,1))))
                rows.append(dict(seed=seed,tick=w['tick'],name=name,u=u,v=v,
                            loaded=packet[15]>.02 and speed>1.,speed=speed,residual=abs(y-position[1]),
                            heightM=h+p-y,verticalMps=d+q-dy,normalDeg=error(dx+px,dz+pz),
                            spectralM=h-y,spectralMps=d-dy,spectralDeg=error(dx,dz),
                            wakeM=p,wakeMps=q,wakeSlope=math.hypot(px,pz),foam=foam,wash=prop))
    return native,gpu,rows

def summary(rows):
    out={}
    for name in ('bow','aft','port','starboard','shoulder','trail','distant', 'stem','transom','waterline'):
        subset=[r for r in rows if r['name']==name]
        if not subset:continue
        metrics=('heightM','normalDeg','verticalMps','wakeM','wakeMps','wakeSlope','spectralM','spectralMps','spectralDeg')
        scores={k:rms(p[k]for p in subset)for k in metrics}
        for k in ('heightM','normalDeg','verticalMps'):
            ordered=sorted(abs(t[k]) for t in subset)
            scores[k+'P95']=ordered[math.ceil(len(ordered)*.95)-1]
            scores[k+'Max']=ordered[-1]
        out[name]=dict(points=len(subset),**scores,meanFoam=mean(p['foam']for p in subset),
                       meanPropwash=mean(p['wash']for p in subset))
    return out

def score(root,reference=None):
    native,gpu,rows=entries(root)
    trialstats={}
    for trial,run in zip(native['runs'],gpu['runs']):
        key=str(run['seed'])
        full=[f['packet'] for f in run['frames']]
        headings=[math.degrees(math.atan2(x[10],x[8]))for x in full]
        x,z=trial['weather']['current']
        through=[(p[4]-x)*p[8]+(p[6]-z)*p[10]for p in full]
        subset=[r for r in rows if r['seed']==key]
        trialstats[key]=dict(**trial['weather'],headingRange=[min(headings),max(headings)],
                             throughRange=[min(through),max(through)],
                             spray=run['frames'][-1]['sources'],rms=summary(subset),
                             underLoad=summary([r for r in subset if r['loaded']]))
    record=dict(build=native['build'],release=native['release'],frames=sum(len(r['frames'])for r in gpu['runs']),
                sampleCount=len(rows),rms=summary(rows),trials=trialstats,
                underLoad=summary([r for r in rows if r['loaded']]),
                loadedPoints=sum(int(r['loaded'])for r in rows),
                shellWithin3cm=summary([r for r in rows if r['name'] in ('waterline','transom','stem')
                                        and r['residual']<=.03]))
    # Reuse the installed-provider integration tolerances for the moving
    # hull. Neighbouring crests and trailing wakes are separately assessed.
    assert len(trialstats)==4 and record['loadedPoints']>=.9*record['sampleCount']
    assert any(t['throughRange'][0]<-1<t['throughRange'][1]for t in trialstats.values())
    for seed,run in trialstats.items():
        assert run['headingRange'][1]-run['headingRange'][0]>10
        for name in ('bow','aft','port','starboard','stem','transom','waterline','distant','shoulder','trail'):
            error=run['underLoad'][name]
            assert error['heightM']<.065 and error['normalDeg']<10 and error['verticalMps']<.25,(seed,name,error)
        for source in run['spray'][2:]:
            assert source['returned']>0 and source['born']>100
    assert record['underLoad']['shoulder']['wakeM']>.03
    assert record['underLoad']['trail']['wakeM']>.05
    if reference:
        old,earlier,base=entries(reference)
        assert old['stations']==native['stations']
        for a,b in zip(old['runs'],native['runs']):
            assert a['commands']==b['commands'] and a['weather']==b['weather']
            for p,q in zip(a['frames'],b['frames']):
                for field in ('tick','digest','velocity','angularVelocity','translation','rotation','points','water'):
                    assert p[field]==q[field],field
        for a,b in zip(earlier['runs'],gpu['runs']):
            for p,q in zip(a['frames'],b['frames']):
                assert p['camera']==q['camera'] and p['packet']==q['packet']
                for before,after in zip(p['field'],q['field']):
                    assert before[:4]==after[:4],'Changed incident field'
                    assert before[8:]==after[8:],'Changed foam or propwash'
        record.update(reference=old['release'],identicalMotionAndSensors=True,identicalSpectralField=True,
                      identicalCamera=True)
        record['referenceRms']=summary(base)
        record['identicalFoamAndPropwash']=True
        record['referenceUnderLoad']=summary([r for r in base if r['loaded']])
        record['referenceTrials']={str(r['seed']):summary([t for t in base if t['seed']==str(r['seed']) and t['loaded']])for r in earlier['runs']}
        # A silent wake would also fit the sensors. Preserve its measured
        # footprint beyond the waterplane when comparing shader revisions.
        for name in ('shoulder','trail'):
            retained=record['underLoad'][name]['wakeM']/record['referenceUnderLoad'][name]['wakeM']
            assert .90<retained<1.10,(name,retained)
    (root/'score.json').write_text(json.dumps(record,indent=2,allow_nan=False)+'\n')
    fields=['heightM','normalDeg','verticalMps','wakeM','wakeSlope','meanFoam','meanPropwash']
    print('Under load ',record['loadedPoints'],'points')
    print('location   '+' '.join('%12s'%k for k in fields))
    for k,v in record['underLoad'].items():
        print('%-10s'%k,' '.join('%12.5f'%v[n] for n in fields))
    print(record['sampleCount'],'observations',record['frames'],'matched game and GPU states')

if __name__=='__main__':
    score(*[Path(name)for name in sys.argv[1:]])
