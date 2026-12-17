"""Read actual skinned shoes on an ordinary clip, before and after contact-aware baking."""
from pathlib import Path
from math import floor
import argparse,time
from api import reopen
from contact_path import human, read, write
from author.contact_bake import bake_contacts, footprint
from author.bake import recheck


PAIRS = (('soleL',31),('soleR',47))
FIXED_HZ = 60
FACE = 'part.face.0'
SOURCE = ('measured','cross')
FITTED = ('contactproof','refined')
SELECTED = [3,11.5,33.25,35.5,43.5,76.5,107,144,154,177,188,188.25,188.5,188.75,189,
            189.0625,189.1875,189.25,189.5,198,198.0625,198.25,198.5,198.75,199,206,214.5,226.5,234]


def private(folder, revision):
    p = reopen(folder)
    p.session = None
    session = p.call('session.open',project=str(p.root), revision=revision,
        capabilities=['read','execute','stage','commit'],requestKey='shoe-study-'+str(time.time_ns()))
    p.session = session['session']
    p.base = p.rev = session['revision']
    assert p.rev == revision
    assert p.call('session.attach')['branch'].startswith('private-')
    return p


def capture(p, asset, samples):
    script = Path(__file__).with_suffix('.psy').read_text()
    result = p.call('script.run',source=script,requestKey='shoe-window-'+str(time.time_ns()),
        input=dict(revision=p.rev,asset=asset[0],clip=asset[1],pieces=[piece for _,piece in PAIRS],
                   samples=samples,fps=FIXED_HZ))['result']
    assert len(result)==len(samples)*2
    return result


def geometry(folder, p, profile, frames, planes):
    at = 107
    shapes = {}
    for name,piece in PAIRS:
        mesh = p.call('models.pose',revision=p.rev,id=SOURCE[0],clip=SOURCE[1],
            seconds=(at-1)/FIXED_HZ,table='vertices',piece=piece,limit=250)
        assert len(mesh['rows'])==mesh['total']==96
        pts = footprint(profile,frames[at-1],name,[v['position'] for v in mesh['rows']])
        shapes[name] = dict(planes=planes,points=pts)
    write(folder/'sole-points.json',dict(tick=at,revision=p.rev,parts=shapes))
    return shapes


def solve(folder):
    source = read(folder/'bake.json')
    profile = read(folder/'profile.json') if (folder/'profile.json').exists() else human()
    data = read(folder/'wasm.json')
    assert len(data)==234
    assert all(a[k]==0 for r in data for a in (r['rotation'],r['deck']['rotation']) for k in (0,2))
    frames = [dict(tick=r['tick'],positions=r['joints'],rotations=r['q'],morphs=r['morphs'] or [0.]*12) for r in data]
    frames.append(dict(frames[-1],tick=235))
    planes = [[0.,1.,0.,r['translation'][1]-r['deck']['translation'][1]-.12] for r in data]
    planes.append(planes[-1])
    path = folder/'sole-bake.json'
    info = read(path) if path.exists() else None
    if info:
        assert source['revision']==info['baseline']
        p = private(folder,info['revision'])
    else:
        p = private(folder,source['revision'])
        shapes = geometry(folder,p,profile,frames,planes)
        take,audit = bake_contacts(profile,frames,supports=shapes,name=FITTED[1],face=FACE,
            fps=FIXED_HZ,sources=['courier',source['revision']])
        changed = p.call('models.prepare',base=p.rev,id=FITTED[0],source='courier',settings=take,
            requestKey='sole-correction-'+str(time.time_ns()))
        p.rev = changed['revision']
        info = dict(baseline=source['revision'],revision=p.rev,audit=audit)
        write(path,info)
    return p,profile,frames,planes,info


def compare(folder, full=False):
    p,profile,frames,planes,info = solve(folder)
    selected = set(SELECTED)
    for receipt in info['audit']['supports'].values():
        selected.update(event['tick'] for event in receipt['events'])
        selected.update(receipt[key]['tick'] for key in ('predictedBefore','predictedAfter'))
    if full:
        selected.update(n/2 for n in range(2,469))
    probes = sorted(t for t in selected if t<=234)
    # Verify both assets at exactly the same model times. Fractional actor
    # and support heights interpolate linearly on this yaw-only fixture.
    results = {}
    for asset in (SOURCE,FITTED):
        path = folder/('sole-samples-'+asset[0]+'.json')
        if path.exists():
            previous = read(path)
            assert previous['revision']==p.rev
            values = previous['values']
        else:
            values = []
        by_time = {(r['n'],r['piece']):r for r in values}
        missing = [t for t in probes if (t,31) not in by_time]
        for start in range(0,len(missing),12):
            batch = capture(p,asset,missing[start:start+12])
            values.extend(batch)
            write(path,dict(revision=p.rev,values=values))
            if start%96==0:
                print(asset[0],len(values)//2,'sampled times',flush=True)
        by_time = {(r['n'],r['piece']):r for r in values}
        cases = []
        for t in probes:
            i = floor(t)-1
            f = t-floor(t)
            offset = planes[i][3]*(1-f)+planes[i+1][3]*f
            for name,piece in PAIRS:
                sample = by_time[(t,piece)]
                assert sample['count']==96
                cases.append(dict(tick=t,support=name,lowMm=(sample['low']+offset)*1000,
                    spanMm=(sample['planeHigh']-sample['planeLow'])*1000))
        results[asset[0]] = cases
    verify_times = [3,43,107,144,154,188,189,198,199,206,234]
    errors = recheck(p,FITTED[0],FITTED[1],profile,frames,[n-1 for n in verify_times],fps=FIXED_HZ,face=FACE)
    before,after = results[SOURCE[0]],results[FITTED[0]]
    matched = [abs(x['lowMm']-y['lowMm']) for x,y in zip(before,after) if not x['tick']%1]
    def minimum(values):
        return min(values,key=lambda r:r['lowMm'])
    def breakdown(values):
        return dict(worst=minimum(values),committed=minimum([v for v in values if v['tick']%1==0]),
            midway=minimum([v for v in values if v['tick']%1==.5]),belowThreshold=sum(v['lowMm']<-.13 for v in values))
    report = dict(source=info['baseline'],revision=p.rev,release=read(folder/'build.json')['release'],
        allTicksAndMidpoints=full,times=probes,vertexSamples=len(before)*96*2,prior=breakdown(before),
        fitted=breakdown(after),integerDeltaMm=max(matched),newKeys=info['audit']['supplementalKeys'],
        maxJointMm=max(v['maxJointM']*1000 for v in errors),maxFace=max(v['maxMorph'] for v in errors),
        errors=errors,samples=results)
    write(folder/('sole-full.json' if full else 'sole-selected.json'),report)
    print('vertices',report['vertexSamples'],'new keys',report['newKeys'],
          'worst mm',report['prior']['worst']['lowMm'],report['fitted']['worst']['lowMm'],
          'integer delta mm',report['integerDeltaMm'],'joint mm',report['maxJointMm'],'face',report['maxFace'])
    assert report['integerDeltaMm']<.001
    assert report['maxJointMm']<.002 and report['maxFace']<.00001
    assert report['fitted']['belowThreshold']==0 and report['prior']['worst']['lowMm']<-.13
    assert not any(v['unresolved'] for v in info['audit']['supports'].values())
    return report


if __name__=='__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    parser.add_argument('--full',action='store_true',help='include every committed and midpoint sample')
    args = parser.parse_args()
    compare(args.folder.resolve(),args.full)
