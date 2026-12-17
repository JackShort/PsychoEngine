"""Pin a public cooked identity and select joint keys for a guest."""
import struct
from cooked import Cooked

def key(name):
    value=2166136261
    for b in name.encode('utf-8'):
        value=((value^b)*16777619)&0xffffffff
    return value

def bind(p,asset,profile,source,*,part='Visual',feed=False,stage=None,weights=None):
    model=Cooked(p.call,asset,revision=p.rev)
    table=sum((page for page in model.pages('nodes')),[])
    by_name={}
    for row in table:by_name.setdefault(row['name'],[]).append(row['poseKey'])
    def resolve(n):
        matches=by_name.get(n,[])
        if len(matches)!=1:raise ValueError(f'{asset}.joints.{n} has {len(matches)} matches')
        return matches[0]
    nodes=[resolve(n) for n in profile['joints']]
    mesh=model.identity
    pinned=p.call('plugin.animation.bind',base=p.rev,asset=asset,meshId=mesh['meshId'],requestKey='pin-'+asset)
    p.rev=pinned['revision']
    words=pinned['details']['meshWords']
    assert struct.pack('<8I',*words).hex()==mesh['meshId']
    info=dict(source=source,part=key(part),asset=mesh['assetKey'],mesh=words)
    if stage:
        if not feed:raise ValueError('Controlled poses need feed=True on their own actor')
        info.update(stage={'beforeIK':1,'afterIK':2}[stage])
        weights=weights or {}
        if set(weights)-set(profile['joints']):raise ValueError('Weights outside the rig profile')
        info['weights']=[weights.get(n,1) for n in profile['joints']]+[0]*(48-len(nodes))
    return dict(**info,nodes=nodes+[0]*(48-len(nodes)),strict=True,feed=feed),dict(id=mesh,nodes=table)

