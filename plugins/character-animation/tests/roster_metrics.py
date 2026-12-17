"""Produce a numerical report without copying licensed captures or character data."""
import argparse,statistics
from api import *
from roster import data

def stats(series):
    values=sorted(series)
    if not values:return None
    return dict(count=len(values),median=statistics.median(values),
                p95=values[max(0,(95*len(values)+99)//100-1)],peak=values[-1])

def summarize(folder):
    class Source:temp=folder
    def read(name):return data(Source,name)
    native=read('native')
    correction=read('correction-roster')
    detached=read('detach')
    rejected=read('rejection')
    assert detached['detached']==detached['original']
    assert correction['converged'] and correction['first']['injected']
    assert 'fuel' in rejected['overrun'] and 'status 65' in rejected['mesh']
    result=dict(guest=read('package')['sha256'],nativeFrames=len(native['frames']),
        controllerCount=len(native['frames']['1']['actors']),
        peakOffsetM=max(r['maxOffsetM'] for r in native['frames'].values()),
        changedAt8=native['frames']['8']['changed'],snapshot=native['snapshot'],seek=native['seek'],
        rejectedStale=True,rejectedLate=True,originalRestored=True,
        replica=dict(detected=correction['first']['tick'],confirmed=correction['tick'],
            rawDifference=correction['first']['actual']-correction['first']['expected']),
        profiles={})
    if (folder/'receipt.json').is_file():
        receipt=read('receipt')
        assert result['guest']==receipt['wasm']
        result['sdk']=receipt['pin']['sha256']
    for view in ('standard','compact'):
        if not (folder/view/'roster.json').is_file():continue
        d=read(view+'/roster')
        assert d['build']==native['build']
        draws=d['draws']
        assert all(row['digest']==native['frames'][str(row['tick'])]['digest'] for row in draws)
        assert {r['near'] for r in draws if r['tick']==35}=={True,False}
        assert all(any(row['tiers'][i] for row in draws) for i in range(3))
        cpu=stats(v for row in draws if not row['replay'] for v in row['advanceMs'])
        gpu=stats(s['ms'] for row in draws for s in row['gpu'])
        record=dict(frames=len(draws),markers=sum(r['markers'] for r in draws),
              maxJointM=d['maxJointM'],maxSeatM=d['maxSeatM'],advanceMs=cpu,gpuMs=gpu,
              minimumPeople=min(r['people'] for r in draws),minimumMounts=min(r['mounts'] for r in draws))
        file='release-'+view
        if (folder/(file+'.json')).is_file():
            value=read(file)
            assert value['build']==native['build']
            record['release']=dict(verdict=value['verdict'],metrics=value['metrics'],
              failed=[c for c in value['checks'] if not c['pass']])
        result['profiles'][view]=record
    return result

def measure(path,view):
    p=reopen(path,'game')
    source=data(p,'roster')
    r=p.call('profile.measure',build=source['build'],profile=view,seconds=8,warm=True,
             requestKey=view+'/release/'+str(time.time_ns()))
    save(p,'release-'+view,r)
    print(view,r['verdict'],r['metrics'],flush=True)

if __name__=='__main__':
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument('project',type=Path)
    cli.add_argument('--measure',nargs='+',choices=['standard','compact'],default=[])
    args=cli.parse_args()
    for tier in args.measure:measure(args.project,tier)
    result=summarize(args.project)
    build.guestbuild.write(args.project/'numerical.json',result)
    print(json.dumps(result,indent=2))
