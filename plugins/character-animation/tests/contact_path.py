"""Use only public committed pose, socket, face and support transforms for these measurements."""
from math import atan2,degrees,dist,ceil,sqrt
from pathlib import Path
from collections import Counter
import json,time
from api import reopen
from posture import human
from author.bake import bake,recheck
from hashlib import sha256
NAMES=['pelvis','spine','neck','head','upperArm.L','lowerArm.L','hand.L','thigh.L',
    'calf.L','foot.L','upperArm.R','lowerArm.R','hand.R','thigh.R','calf.R','foot.R']
MORPHS=['open', 'round', 'spread', 'seal', 'smile', 'frown', 'brows',
           'squint', 'lidL', 'lidR', 'pupilX', 'pupilY']
SITES=((9,[0,-.13,.072]),(15,[0,-.13,.072]),(6,[0,-.04,.03]))
HAND=[.394,1.233,.411]
def read(path):return json.loads(Path(path).read_bytes())
def write(path,data):Path(path).write_text(json.dumps(data,allow_nan=False,separators=(',',':')))
def qinv(q):return [-q[0],-q[1],-q[2],q[3]]
def rot(q,p):
    x,y,z,w=q;a,b,c=p[:3]
    u,v,r=(y*c-z*b)*2,(z*a-x*c)*2,(x*b-y*a)*2
    return [a+u*w+y*r-z*v,b+v*w+z*u-x*r,c+r*w+x*v-y*u]
def sub(a,b):return [x-y for x,y in zip(a,b)]
def plus(a,b):return [x+y for x,y in zip(a,b)]
def world(row,site):return plus(row['translation'],rot(row['rotation'],site))
def local(row,p):return rot(qinv(row['rotation']),sub(p,row['translation']))
def deck(r,p):return local(r['deck'],world(r,p))
def contact(row,i,raw=False,tip=None):
    j,p=SITES[i]
    xyz,q=(row['base'],row['basis']) if raw else (row['joints'],row['q'])
    return deck(row,plus(xyz[j],rot(q[j],p if tip is None else tip)))
def stats(samples):
    if not samples:return None
    x=sorted(samples)
    return dict(n=len(x),low=x[0],median=x[ceil(.5*len(x))-1],p95=x[ceil(.95*len(x))-1],
      high=x[-1],rms=sqrt(sum(v*v for v in x)/len(x)))
def assess(rows):
    spans=[];latches={};result=[];prev=None;transitions=[];holdErrors=[[],[],[]];voice=[]
    for n,r in enumerate(rows,1):
        assert n==r['tick']
        sites=[contact(r,i) for i in range(3)]
        raw=[contact(r,i,True) for i in range(3)]
        errors=[None]*3;control=[None]*3
        for i,p in enumerate(sites):
            if r['weights'][i]<.999 or r['owners'][i]!='deck':
                latches.pop(i,None);continue
            if i not in latches:
                anchor=HAND if i==2 else p.copy()
                span=dict(site=i,start=n,end=n,anchor=anchor,base=HAND if i==2 else raw[i],
                     peakMm=0,basePeakMm=0,verticalMm=0,worstTick=n)
                latches[i]=span;spans.append(span)
            span=latches[i];span['end']=n
            err=errors[i]=dist(p,span['anchor'])*1000
            control[i]=dist(raw[i],span['base'])*1000
            if err>span['peakMm']:span.update(peakMm=err,worstTick=n)
            span['basePeakMm']=max(span['basePeakMm'],control[i])
            if i<2:span['verticalMm']=max(span['verticalMm'],abs(p[1]-.12)*1000)
            holdErrors[i].append(err)
        gaze=rot(r['q'][3],[0,0,1]);forward=degrees(atan2(gaze[0],gaze[2]))
        v=r['voice'];mouth=r['morphs']
        error=None
        if prev is not None:
            a=prev['voice']
            expected=a['mouth']+a['expression']+a['eyes']
            assert len(mouth)==12
            error=max(abs(v-w) for v,w in zip(mouth,expected))
            if a['active']:
                voice.append((n,error,abs(a['source']-a['sample']/a['rate'])))
        if prev and r['clip']!=prev['clip']:
            transitions.append(dict(tick=n,was=prev['clip'],clip=r['clip']))
        deltas=[dist(r['joints'][j][:3],prev['joints'][j][:3])*1000 for j in range(16)] if prev else [0]*16
        row=dict(tick=n,clip=r['clip'],phase=r['clock'][2],mask=r['mask'],status=r['status'],
             root=local(r['deck'],r['translation']),pelvis=r['pelvis'],weight=r['weights'][:3],
             contact=sites,baseline=raw,error=errors,unconstrained=control,
             headYaw=forward,morph=mouth,audio=v['source'],sourceSample=v['sample'],
             cue=prev['voice']['cue'] if prev else 0,deltaMm=deltas)
        result.append(row);prev=r
    for boundary in transitions:
        sequence=result[max(0,boundary['tick']-1):boundary['tick']+6]
        worst=max((size,NAMES[j],item['tick']) for item in sequence for j,size in enumerate(item['deltaMm']))
        boundary.update(peakMm=worst[0],joint=worst[1],peakAt=worst[2])
    def interval(start,end):
        sample=result[start-1:end]
        return dict(ticks=[start,end],mask=dict(Counter(r['mask'] for r in sample)),errors=
             stats([d for r in sample for d in r['error'][:2] if d is not None]),
             controls=stats([d for r in sample for d in r['unconstrained'][:2] if d is not None]),
             status=dict(Counter(r['status'] for r in sample)),peakSupportCount=
             max((sum(w>=.999 for w in r['weight'][:2]) for r in sample),default=0),
             highestLiftMm=[max((r['contact'][i][1]-.12)*1000 for r in sample) for i in range(2)],
             lowestPointMm=[min((r['contact'][i][1]-.12)*1000 for r in sample) for i in range(2)])
    report=dict(ticks=len(result),holds=spans,driftMm=stats(holdErrors[0]+holdErrors[1]),
           palmMm=stats(holdErrors[2]),transitions=transitions,
           mask=dict(Counter(r['mask'] for r in rows)),status=dict(Counter(r['status'] for r in rows)),
           byFoot=[stats(s) for s in holdErrors[:2]],clockSeconds=stats([item[2] for item in voice]),
           faceError=stats([item[1] for item in voice]),
           gazeDeg=stats([r['headYaw'] for r in result]),
           peakMorph={k:max((r['morph'][i] for r in result if r['morph']),default=0) for i,k in enumerate(MORPHS)})
    if len(result)>=234:
        report.update(outbound=interval(4,86),reach=interval(107,177),inbound=interval(192,221))
    return report,result
def compare(path,mode='gpu'):
    build=read(path/'build.json')
    states=read(path/'wasm.json');observed=read(path/mode/'observed.json')
    assert build['build']==observed['build'] and build['release']==observed['release']
    assert len(states)==len(observed['states'])==234
    assert observed['states'][107:]==observed['replay']
    diffs=[]
    for sample,state in zip(states,observed['states']):
        if sample['digest']!=state:diffs.append(sample['tick'])
    if diffs:print('State divergence',diffs[:10],len(diffs))
    sockets=[];controls=[]
    for actual in observed['frames']:
        n=actual['tick'];r=states[n-1]
        assert actual['digest']==observed['states'][n-1]
        assert sha256((path/mode/actual['image']).read_bytes()).hexdigest()==actual['sha256']
        for j,name in enumerate(NAMES):
            mat=actual['joints'][name]
            position=world(r,r['joints'][j][:3])
            axes=[]
            for axis in range(3):
                direction=rot(r['rotation'],rot(r['q'][j],[float(k==axis) for k in range(3)]))
                axes.append(dist(direction,mat[axis*4:axis*4+3]))
            sockets.append(dict(tick=n,view=actual['view'],name=name,posMm=dist(position,mat[12:15])*1000,axisError=max(axes)))
        assert len(actual['morphs'])==len(r['morphs'])==12
        assert actual['clip']['name']==r['clip']
        assert abs(actual['clip']['time']-r['seconds'])<.00001
        for i,morph in enumerate(actual['morphs']):
            assert morph['target']==MORPHS[i]
            controls.append(dict(tick=n,view=actual['view'],target=morph['target'],
                error=abs(morph['weight']-r['morphs'][i]),observed=morph['weight'],expected=r['morphs'][i]))
    write(path/mode/'sockets.json',sockets)
    write(path/mode/'controls.json',controls)
    return dict(views=len(observed['frames']),ticks=len(states),mismatch=diffs,replay=len(observed['replay']),
        face=stats([v['error'] for v in controls]),jointMm=stats([v['posMm'] for v in sockets]),axis=stats([v['axisError'] for v in sockets]))
def reconcile(path):
    file='native-markers.json'
    samples=read(path/file);wasm=read(path/'wasm.json');deltas=[]
    for row in samples:
        n=row['tick'];world=wasm[n-1]
        assert row['digest']==world['digest']
        def compare(a,b,field=''):
            if isinstance(a,list):
                assert len(a)==len(b)
                for v,w in zip(a,b):compare(v,w,field)
            elif isinstance(a,dict):
                assert set(a)<=set(b),set(a)-set(b)
                for k in a:compare(a[k],b[k],field+'.'+k)
            elif isinstance(a,(float,int)):
                deltas.append(abs(a-b))
                if abs(a-b)>.000001:raise ValueError((n,field,a,b))
            else:assert a==b,(n,field,a,b)
        compare(row,world)
    return dict(source=file,ticks=[v['tick'] for v in samples],error=stats(deltas))


def probes(rows):
    selected={4,10,24,34,42,60,82,87,89,96,107,118,144,177,188,194,199,205,206,211,222,227,234}
    for i in range(2):
        for joint in ('toe','heel'):
            tip=[0,-.13,.261 if joint=='toe' else -.115]
            for window in [rows[:87],rows[87:188],rows[188:]]:
                if window:selected.add(min(window,key=lambda r:contact(r,i,tip=tip)[1])['tick'])
    return sorted(n for n in selected if n<=len(rows))
def skin(folder):
    rows=read(folder/'wasm.json')
    p=reopen(folder);ticks=probes(rows)
    profile=read(folder/'profile.json') if (folder/'profile.json').exists() else human()
    cfg=read(folder/'build.json')
    frames=[dict(tick=r['tick'],positions=r['joints'],rotations=r['q'],morphs=r['morphs']) for r in rows]
    # The first committed tick has no face packet yet.
    for r in frames:
        if len(r['morphs'])!=12:
            assert r['tick']==1 and not r['morphs']
            r['morphs']=[0.]*12
    frames.append(dict(frames[-1],tick=frames[-1]['tick']+1))
    settings,audit=bake(profile,frames,name='cross',face='part.face.0',sources=['courier',cfg['build']])
    if p.rev==cfg['revision']:
        p.rev=p.call('models.prepare',base=p.rev,id='measured',source='courier',settings=settings,
            requestKey='bake-cross-'+str(time.time_ns()))['revision']
        write(folder/'bake.json',dict(revision=p.rev,source=cfg['revision'],audit=audit))
    else:
        earlier=read(folder/'bake.json')
        assert earlier['revision']==p.rev and earlier['audit']['sha256']==audit['sha256']
    print(folder,'rebuilt',p.rev,flush=True)
    selected=[n-1 for n in ticks]
    errors=recheck(p,'measured','cross',profile,frames,selected,face='part.face.0')
    results=[]
    for tick in ticks:
        sample=rows[tick-1]
        for i,piece in enumerate((31,47)):
            pose=p.call('models.pose',id='measured',revision=p.rev,table='vertices',clip='cross',
                        seconds=(tick-1)/60,piece=piece,limit=250)
            assert len(pose['rows'])==pose['total']>0
            surface=[deck(sample,r['position'])[1]-.12 for r in pose['rows']]
            footprint=[h for h,r in zip(surface,pose['rows']) if abs(r['bind'][1])<.000001]
            assert len(footprint)>=4
            results.append(dict(tick=tick,piece=piece,foot=i,total=len(surface),floor=len(footprint),
                lowMm=1000*min(surface),highMm=1000*max(footprint),spreadMm=1000*(max(footprint)-min(footprint)),
                weight=sample['weights'][i],owner=sample['owners'][i],clip=sample['clip']))
        print(folder,tick,*[(r['foot'],round(r['weight'],2),round(r['lowMm'],4)) for r in results[-2:]],flush=True)
    report=dict(ticks=ticks,audit=audit,results=results,errors=errors,
       jointMm=stats([r['maxJointM']*1000 for r in errors]),face=stats([r['maxMorph'] for r in errors]),
       held=stats([r['lowMm'] for r in results if r['owner']=='deck' and r['weight']>=.999]),
       swing=stats([r['lowMm'] for r in results if r['weight']<.999]))
    write(folder/'skin.json',report)
    assert report['jointMm']['high']<.002 and report['face']['high']<.00001
    print(folder,'held',report['held'],'swing',report['swing'])
