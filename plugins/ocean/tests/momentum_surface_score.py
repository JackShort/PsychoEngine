"""Measure matched pressure-only height, temporal and horizontal velocities and slopes."""
import sys,json,math,statistics
from pathlib import Path
directory=Path(sys.argv[1]).resolve()
def read(f):return json.loads((directory/(f+'.json')).read_text())
def rm(v):return math.sqrt(statistics.mean(x*x for x in v))
def norm(v):return math.sqrt(sum(x*x for x in v))
def slope(n):
    return [-n[0]/max(n[1],.00001),-n[2]/max(n[1],.00001)]
def sub(x,y):
    assert len(x)==len(y)
    return [a-b for a,b in zip(x,y)]
def score(rows):
    ans=dict(count=len(rows))
    for tag,I in [('elevation',[0]),('velocityY',[2]),('velocityXZ',[1,3]),('slope',[4,5])]:
        a=[[r['cpu'][j]for j in I]for r in rows]
        b=[[r['gpu'][j]for j in I]for r in rows]
        error=[norm(sub(x,y))for x,y in zip(a,b)]
        sensed=rm(map(norm,a))
        rendered=rm(map(norm,b))
        similarity=statistics.mean(sum(z*w for z,w in zip(x,y))for x,y in zip(a,b))/max(1e-12,sensed*rendered)
        q=max(range(len(rows)),key=lambda j:error[j])
        worst=rows[q]
        ans[tag]=dict(rms=rm(error),p95=sorted(error)[int(.95*len(error))],peak=error[q],cpuRMS=sensed,gpuRMS=rendered,cosine=similarity,worst=worst)
    return ans
native=read('native')
off=read('disabled')
assert native['release']==off['release'] and native['sdk']==off['sdk']
assert len(native['runs'])==len(off['runs'])==4
stations=native['stations']
for step in map(int,sys.argv[2:] or [3]):
    samples=read('gpu-'+str(step))
    assert samples['release']==native['release'] and samples['build']==native['build']
    assert samples['sdk']==native['sdk'] and samples['advance']==step
    assert len(samples['runs'])==len({row['seed'] for row in samples['runs']})==4
    allrows=[]
    for run in samples['runs']:
        j=next(k for k,x in enumerate(native['runs']) if x['weather']['seed']==run['seed'])
        frames=native['runs'][j]['frames']; free=off['runs'][j]
        assert len(frames)==len(free)==len(run['frames'])
        for x,y,z in zip(frames,free,run['frames']):
            assert x['tick']==y['tick']==z['tick'] and x['digest']==z['digest']
            assert x['translation']==y['translation'] and x['rotation']==y['rotation']
            assert len(x['points'])==len(x['water'])==len(y['water'])==len(z['field'])==len(stations)
            for i,(pos,a,b,c) in enumerate(zip(x['points'],x['water'],y['water'],z['field'])):
                v=sub(a[:4],b[:4])
                deriv=sub(slope(a[4:]),slope(b[4:]))
                station=stations[i][0]
                allrows.append(dict(seed=run['seed'],tick=x['tick'],frame=z['frame'],station=station,index=i,point=pos,cpu=v+deriv,gpu=c[:6],exposed=c[8],raw=c[6:8]))
    assert len(allrows)==4*50*len(stations)
    records={'all':score(allrows)}
    for attr in ['seed','station']:
        for key in sorted(set(r[attr] for r in allrows)):
            records[str(key)]=score([r for r in allrows if r[attr]==key])
    records['wake']=score([r for r in allrows if r['station']in ('trail','shoulder','distant')])
    records['developed']=score([r for r in allrows if r['tick']>=120 and r['station']in ('trail','shoulder')])
    records['contact']=score([r for r in allrows if r['station'] in ('waterline','stem','transom')])
    for k,v in records.items():
        print('%2d %-12s %4d Δh=%5.3f  Δy=%5.3f   horiz %5.3f cpu %5.3f gpu %5.3f  cos %.4f'%(step,k,v['count'],v['elevation']['rms'],v['velocityY']['rms'],v['velocityXZ']['rms'],v['velocityXZ']['cpuRMS'],v['velocityXZ']['gpuRMS'],v['velocityXZ']['cosine']))
    (directory/('score-'+str(step)+'.json')).write_text(json.dumps(dict(stamps=dict(build=samples['build'],lock=native['release'],controlBuild=off['build'],ticksPerUpdate=step,sdk=native['sdk']),scores=records),allow_nan=False,indent=2))
    # Regression limits for these four seeded fixtures only. Report full
    # tails, including glancing, far-field and under-hull stations.
    assert records['all']['velocityXZ']['rms'] < .065
    assert records['contact']['velocityXZ']['rms'] < .025
    assert records['developed']['velocityXZ']['cosine'] > .975
    assert records['all']['elevation']['rms'] < .025
    assert records['all']['velocityY']['rms'] < .045
