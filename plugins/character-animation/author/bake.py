"""Author ordinary core clips from committed pose and face curves."""
from copy import deepcopy
from hashlib import sha256
from json import dumps
from math import dist
from .profiles import frame_to_local


def keys(name, times, values, path):
    if len(values)!=len(times):raise ValueError('bake key count mismatch')
    if path=='rotation':
        for i in range(1,len(values)):
            if sum(a*b for a,b in zip(values[i-1],values[i]))<0:
                values[i]=[-x for x in values[i]]
    return dict(node=name,path=path,curve='linear',times=times,values=values)

def bake(profile,frames,*,name,face=None,markers=(),fps=60,root=None,axes=(True,False,True),sources=()):
    """The first frame is local time 0. Actor travel may be folded into root keys."""
    if len(frames)<2 or not 1<=fps<=120:raise ValueError('provide 2+ frames, 1..120 Hz')
    times=[(f['tick']-frames[0]['tick'])/fps for f in frames]
    if any(x>=y for x,y in zip(times,times[1:])):raise ValueError('expected chronological samples')
    channels=[]
    if profile:
        local=[frame_to_local(profile,row['positions'],row['rotations']) for row in frames]
        for i,joint in enumerate(profile['joints']):
            for attr in ['translation','rotation']:
                values=[r[i][attr] for r in local]
                if attr=='translation' and joint==root:
                    for v,f in zip(values,frames):
                        for axis in range(3):v[axis]+=f.get('travel',[0,0,0])[axis]/profile['scale']
                channels.append(keys(joint,times,values,attr))
    if face:channels.append(keys(face,times,[f['morphs'] for f in frames],'weights'))
    clip=dict(name=name,channels=channels)
    settings=dict(animations=[clip],markers={name:list(markers)})
    if root:settings['rootMotion']=dict(node=root,axes=list(axes),strip=False,fps=fps,clips=[name])
    audit=dict(algorithm='local-trs-linear-v1',sampleRate=fps,seconds=times[-1],keys=len(channels)*len(frames),
               sourceTicks=[frames[0]['tick'],frames[-1]['tick']],sources=list(sources),
               rig=profile['digest'] if profile else None,root=root,markers=list(markers),
               sha256=sha256(dumps(settings,sort_keys=True,separators=(',',':')).encode()).hexdigest())
    return settings,audit

def recheck(p,asset,clip,profile,frames,selection,*,fps=60,face=None):
    errors=[]
    for i in selection:
        frame=frames[i];at=(frame['tick']-frames[0]['tick'])/fps
        args=dict(revision=p.rev,id=asset,clip=clip,seconds=at,limit=128)
        metrics=dict(index=i,seconds=at)
        if profile:
            nodes=p.call('models.pose',**args,table='nodes')['rows']
            positions={row['name']:row['position'] for row in nodes}
            errors_m={name:dist(positions[name],[frame['positions'][j][a]+frame.get('travel',[0,0,0])[a]
                               for a in range(3)]) for j,name in enumerate(profile['joints'])}
            metrics.update(maxJointM=max(errors_m.values()),rootM=errors_m[profile['joints'][0]],joints=errors_m)
        if face:
            weights=[r['weight'] for r in p.call('models.pose',**args,table='morphs')['rows'] if r['name']==face]
            if len(weights)!=len(frame['morphs']):raise ValueError('baked control count changed')
            metrics.update(maxMorph=max(abs(a-b) for a,b in zip(weights,frame['morphs'])))
        errors.append(metrics)
    return errors

