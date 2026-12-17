"""Paged trajectory and pose index over public fitted clip samples."""
from copy import deepcopy
from math import floor,sin,cos,dist,atan2,hypot,isfinite
from statistics import mean
from hashlib import sha256
from json import dumps
from .profiles import padded

def reflect(profile,clip,track,markers,*,name,events=None):
    """Mirror project-authored transforms, path and semantic contact/event names across X."""
    names=profile['joints']
    pairs={n:names[profile['rig']['mirror'][i]] for i,n in enumerate(names)}
    def mirror(node):
        if node not in pairs:raise ValueError('unmapped mirror node '+node)
        return pairs[node]
    clone=deepcopy(clip);clone['name']=name
    for c in clone['channels']:
        c['node']=mirror(c['node'])
        axes={'rotation':[1,2],'translation':[0]}.get(c['path'],[])
        for v in c['values']:
            for j in axes:v[j]=-v[j]
    t=deepcopy(track)
    if 'velocity' in t:t['velocity'][0]*=-1
    if 'yaw' in t:t['yaw']*=-1
    if 'path' in t:t['path']=[[time,-x,z,-yaw] for time,x,z,yaw in t['path']]
    if 'contacts' in t:t['contacts']={mirror(k):v for k,v in t['contacts'].items()}
    marks=[]
    for m in markers:
        d=deepcopy(m)
        d['name']=(events or {}).get(m['name'],m['name'])
        if 'node' in m:d['node']=mirror(m['node'])
        marks.append(d)
    return clone,t,marks

def turn(x,z,yaw):
    return cos(yaw)*x+sin(yaw)*z,cos(yaw)*z-sin(yaw)*x

def interval(track,t):
    for a,b in zip(track,track[1:]):
        if t<=b[0]:
            w=(t-a[0])/(b[0]-a[0])
            return [x+(y-x)*w for x,y in zip(a[1:],b[1:])]
    return track[-1][1:]

def prepare_clip(rows,desc,features,contacts):
    n=len(rows)-1
    if n<1 or not 0.04<=rows[n]['seconds']<=512:raise ValueError('invalid duration '+desc['name'])
    looping=rows[0]['looping'];duration=rows[n]['seconds'];step=duration/n
    direction=rows[n]['path']
    def predict(i,t):
        now=rows[i];end=now['seconds']+t
        loops=floor(end/duration) if looping else 0
        index=max(0,min(n,(end-loops*duration)/step))
        j=min(n-1,floor(index))
        x,z,yaw=0,0,0
        for _ in range(loops):
            dx,dz=turn(*direction[:2],yaw)
            x+=dx;z+=dz;yaw+=direction[2]
        a,b=rows[j]['path'],rows[j+1]['path']
        sample=[v+(w-v)*(index-j) for v,w in zip(a,b)]
        dx,dz=turn(*sample[:2],yaw)
        p,q,heading=now['path']
        return *turn(x+dx-p,z+dz-q,-heading),yaw+sample[2]-heading
    curve=desc.get('distance')
    if curve and (len(curve)<2 or curve[0][0]!=0 or abs(curve[-1][0]-duration)>.001 or
                  any(b[0]<=a[0] for a,b in zip(curve,curve[1:]))):raise ValueError('invalid distance curve')
    samples=[]
    previous_distance=None
    section=1;sign=0
    for i,row in enumerate(rows[:n if looping else n+1]):
        mask=0
        for j,contact in enumerate(contacts):
            override=desc.get('contacts',{}).get(contact)
            hit=contact in row['contacts'] if override is None else any(a<=row['seconds']<=b for a,b in override)
            if hit:mask|=1<<j
        early,mid,late=[predict(i,t) for t in (.2,.4,.7)]
        vx,vz,_=predict(i,step);vx/=step;vz/=step
        if curve:
            metric=interval(curve,row['seconds'])[0]
        else:
            metric=dist(direction[:2],row['path'][:2])
        if previous_distance is not None:
            delta=metric-previous_distance
            if abs(delta)>.00001:
                if sign*delta<0:section+=1
                sign=delta
        previous_distance=metric
        sample=[[row['seconds'],duration,mask,metric],[vx,vz,sin(late[2]),cos(late[2])],
                [*early[:2],*mid[:2]],[*late[:2],section,late[2]]]
        first,last=((i-1)%n,(i+1)%n) if looping else (max(i-1,0),min(i+1,n))
        dt=(2 if looping else last-first)*step
        vel=[]
        for name in features:
            if name not in row['points']:raise ValueError(desc['name']+'.features missing '+name)
            pos=row['points'][name]
            v=[(a-b)/dt for a,b in zip(rows[last]['points'][name],rows[first]['points'][name])]
            sample.append([*pos,v[1]]);vel.extend([v[0],v[2]])
        sample=padded(sample,12);vel.extend([0.]*(16-len(vel)))
        sample.extend([vel[k:k+4] for k in range(0,16,4)])
        if any(not isfinite(v) or abs(v)>10000 for r in sample for v in r):
            raise ValueError(desc['name']+' exceeds motion feature range')
        samples.append(sample)
    return samples,looping,1/step,section

def database(client,asset,revision,clips,features,contacts,*,fallback,prefix='phases',required=(),contact_bounds=False):
    """Build a shared extension library. Each page references exactly one source clip."""
    if not isinstance(contact_bounds,bool):raise ValueError('contact_bounds must be boolean')
    if len(set(features))!=len(features) or not 1<=len(features)<=8:raise ValueError('specify 1..8 unique landmarks')
    if len(set(contacts))!=len(contacts) or len(contacts)>12:raise ValueError('up to 12 unique contacts')
    clips=sorted(clips,key=lambda c:c['name'])
    names=['']+[c['name'] for c in clips]
    if len(names)!=len(set(names)) or fallback not in names[1:]:raise ValueError('duplicate name or missing fallback')
    common=[];pages=[];tags=[];formats=[];vectors=[];spans=[];all_rows={};digest=None;analysis={}
    for clip in clips:
        name=clip['name'];rows=[];cursor=None
        while True:
            info=client.call('models.inspect',revision=revision,id=asset,table='motion',clip=name,limit=250,
                             **({'cursor':cursor} if cursor else {}))
            if digest and info['digest']!=digest:raise ValueError('source changed during analysis')
            digest=info['digest'];rows.extend(info['rows'])
            cursor=info.get('cursor')
            if not cursor:break
        all_rows[name]=rows
        samples,loop,fps,sections=prepare_clip(rows,clip,features,contacts)
        analysis[name]=dict(loop=loop,samples=len(samples),duration=samples[0][0][1],
                            segments=sections,sections=[r[0][0] for i,r in enumerate(samples)
                               if i==0 or samples[i-1][3][2]!=r[3][2]])
        for start in range(0,len(samples),16):
            block=samples[start:start+16]
            if len(pages)>=128:raise ValueError('library exceeds 128 pages, split by style')
            mask=0;held=4095
            for s in block:
                mask|=s[0][2]
                held&=s[0][2]
            common.append(held)
            tags.append([names.index(name),clip.get('style',1),clip.get('action',1),
                         mask+(4096 if loop else 0)+(8192 if clip.get('mirror') else 0)])
            formats.append([len(block),start,fps,len(samples)])
            d=[s[0][3] for s in block]
            spans.append([min(d),max(d),block[0][3][2],block[-1][3][2]])
            vectors.append(list(map(mean,zip(*(s[1] for s in block)))))
            pages.append(dict(id=f'{prefix}{len(pages):03}',components=dict(MotionPage=dict(
                samples=padded([r for s in block for r in s],256)))))
    count=len(pages)
    library=dict(count=count,points=len(features),tags=padded(tags,128),format=padded(formats,128),
                 centroid=padded(vectors,128),span=padded(spans,128),pages=[p['id'] for p in pages]+[None]*(128-count),
                 fallback=names.index(fallback))
    entities=[dict(id=prefix,components=dict(Library=library))]+pages
    if contact_bounds:entities[0]['components']['ContactIndex']=dict(common=common+[0]*(128-count))
    coverage=sorted(set(required)-{c.get('action',1) for c in clips})
    key=sha256(dumps(entities,sort_keys=True,separators=(',',':')).encode()).hexdigest()
    return dict(id=prefix,asset=asset,digest=digest,hash=key,clips=names,analysis=analysis,
        landmarks=features,contacts=contacts,missingActions=coverage,entities=entities,
        samples=sum(int(f[0]) for f in formats),bytes=4096*count+4*(17*128+7)+(512 if contact_bounds else 0)),all_rows

def intent(velocity=(0,0),facing=(0,1),*,style=0,action=0,mandatory=0,distance=None,segment=0,
           slope=(0,0),pages=2,cadence=5,blend=.18,cut=False,path=None,playback="advance"):
    policies={"advance":0,"fromStart":1,"resample":2}
    if playback not in policies:raise ValueError("playback requires advance, fromStart or resample")
    desired=path or [[t*x for x in velocity] for t in (.2,.4,.7)]
    return [[*velocity,*facing],[*desired[0],*desired[1]],[*desired[2],1 if path else 0,
            1 if distance is not None else 0],[style,action,mandatory,distance or 0],
            [pages,cadence,blend,int(cut)],[*slope,segment,policies[playback]]]
