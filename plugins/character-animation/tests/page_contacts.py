"""Check compact contact bounds against an independent exhaustive switch score.

Run tests/page_contacts.py FRESH_JOB after building the plugin. This uses only
public models and plugin operations on the generated synthetic performer.
"""
import json,sys
from pathlib import Path
from copy import deepcopy
from math import cos,sin
from random import Random
from statistics import mean
import api,coverage,proof
from author.database import database,intent

def velocity(data,i):
    dxz=data[8+i//2]
    return [dxz[2*(i%2)],data[i][3],dxz[2*(i%2)+1]]

def squared(a,b):return sum((x-y)**2 for x,y in zip(a,b))
def all_switches(b,node):
    # Evaluate only changes to another clip. The current clip is on a separate
    # authored time path. It is never given an unrestricted opportunity to seek.
    lib=b['entities'][0]['components']['Library']
    cur=node['components']['Mover']
    q=cur['input'];prior=cur['state'];hist=node['components']['MotionDetails']['history']
    count=lib['points'];out=[]
    assert q[3][2:]==[0,0] and q[5][2:]==[0,0]
    sx,sv,sp,sd=lib.get('normalization',[.26,2.8,.7,.65])
    for j,(clip,style,action,flags) in enumerate(lib['tags'][:lib['count']]):
        if style!=q[3][0] or action!=q[3][1] or clip==prior[0][0]:continue
        rows=b['entities'][j+1]['components']['MotionPage']['samples']
        size,first,_,_=lib['format'][j]
        for i in range(int(size)):
            sample=rows[16*i:16*i+16];nextPose=sample[4:]
            cost=dict(pose=mean(squared(hist[k][:3],nextPose[k][:3]) for k in range(count))/(sx*sx),
                speed=.9*squared(q[0][:2],sample[1][:2])/(sv*sv),
                path=squared(q[1]+q[2][:2],sample[2]+sample[3][:2])/(3*sp*sp),
                heading=.7*squared(q[0][2:],sample[1][2:])/(sd*sd),
                contacts=1.2*bin(int(prior[1][0])^int(sample[0][2])).count('1'),switch=.27,
                derivative=.45*mean(squared(velocity(hist,k),velocity(nextPose,k)) for k in range(count))/(sv*sv),
                distance=0.)
            out.append(dict(clip=b['clips'][int(clip)],frame=int(first)+i,page=j,score=sum(cost.values()),cost=cost))
    return sorted(out,key=lambda v:(v['score'],v['clip'],v['frame']))

def unseen(bank,rows):
    # Sample across the gait instead of reusing the same one-step history.
    actions=[('stride','reverse',-1.15,1,2),('dash','reverse',-1.15,1,2),('creep','reverse',-1.15,1,2),
             ('reverse','stride',1.25,1,2),('reverse','dash',2.9,1,2),('reverse','spring',1.25,2,2),
             ('stride','spring',1.25,2,2),('stride','marchMirror',1.25,3,2)]
    out=[]
    for a,(old,target,speed,style,action) in enumerate(actions):
        count=bank['analysis'][old]['samples']
        for i in range(8):
            frame=int((i+.35)*count/8)
            # A small deterministic variation means no request exactly matches the training route.
            v=(.03*((i%3)-1),speed*(.94+.017*i))
            node=coverage.mover('a'+str(a)+'t'+str(i),intent(v,style=style,action=action,pages=3))
            prior,history=coverage.preceding(bank,old,frame)
            node['components']['Mover']['state']=prior
            node['components']['MotionDetails']['history']=history
            out.append(node)
    return out

def route(bank,rows):
    out=[]
    for name,clip,time,v,d,style,action in coverage.ROUTE:
        frame=min(rows[clip],key=lambda r:abs(r['seconds']-time))['frame']
        node=coverage.mover(name,intent(v,d,style=style,action=action,pages=3))
        node['components']['Mover']['state'],node['components']['MotionDetails']['history']=coverage.preceding(bank,clip,frame)
        out.append(node)
    return out

def independent(bank):
    # Different changes and phase offsets with a fixed seed. The original
    # experiment mainly used straight-ahead reversals and style changes.
    rng=Random(204917)
    requests=[(-1.15,1,2,0.),(1.25,1,2,0.),(2.9,1,2,0.),(.65,1,2,0.),
              (1.25,2,2,0.),(1.25,3,2,0.),(.1,1,5,1.57),(.1,1,5,-1.57),
              (1.25,1,3,0.),(0.,1,4,0.),(.06,1,6,0.),(0.,1,1,0.)]
    out=[]
    for i in range(120):
        speed,style,action,heading=requests[i%len(requests)]
        # Ensure each selected tag has an eligible switch to score.
        choices=[clip for clip in bank['clips'][1:] if clip!={1:'pause',3:'start',4:'stop',6:'recover'}.get(action)
                 and not(style==3 and clip=='marchMirror') and not(style==2 and clip=='spring')]
        clip=rng.choice(choices)
        frame=rng.randrange(bank['analysis'][clip]['samples'])
        v=(rng.uniform(-.26,.26),speed+rng.uniform(-.21,.21))
        a=heading+rng.uniform(-.27,.27)
        node=coverage.mover('t'+str(i),intent(v,(sin(a),cos(a)),style=style,action=action,pages=3))
        node['components']['Mover']['state'],node['components']['MotionDetails']['history']=coverage.preceding(bank,clip,frame)
        out.append(node)
    return out

def system(p,bank,rows,queries,truth,cap):
    fuel=[];transport=[];observed=[]
    for start in range(0,len(queries),8):
        batch=deepcopy(queries[start:start+8])
        for item in batch:item['components']['Mover']['input'][4][0]=cap
        trial=api.run(p,bank['entities']+batch)
        pre=trial['hooks'][0]['prePhysics']
        fuel.append(pre['fuel']);transport.append(pre['transferBytes'])
        for item in batch:
            who=item['id']
            prev=item['components']['Mover']['state'][0]
            old=bank['clips'][int(prev[0])];frame=int(prev[1])
            goal=api.result(trial,who,'Mover')['state']
            clip=bank['clips'][int(goal[0][0])];sample=int(goal[0][1])
            actual=api.result(trial,who,'MotionDetails')['costs']
            total=sum(map(sum,actual))
            candidates=truth[who]
            delta=total-candidates[0]['score']
            # The committed continuation can beat every alternative.
            # Measure its exact runtime score separately from switched clips.
            if old!=clip:
                switch=next(v for v in candidates if v['clip']==clip and v['frame']==sample)
                err=max(abs(a-b) for a,b in zip(sum(actual,[]),switch['cost'].values()))
                assert err<.00005,(who,old,clip,sample,err,actual,switch)
            else:
                err=None
            observed.append(dict(id=who,prior=old,frame=frame,clip=clip,sample=sample,
                cost=total,bestSwitch=candidates[0]['score'],excess=max(0.,delta),
                candidates=int(goal[3][1]),termError=err,
                **coverage.metrics(rows,rows[old][frame],clip,sample)))
    drift=[v['plantedDriftM'] for v in observed if v['plantedDriftM'] is not None]
    return dict(queries=len(observed),atLeastAsGoodAsBestSwitch=sum(v['excess']<.00005 for v in observed),
           incumbents=sum(v['prior']==v['clip'] for v in observed),
           worstTermError=max(v['termError'] or 0. for v in observed),lost=sum(v['missing'] for v in observed),
           meanBoundaryMm=1e3*mean(v['boundaryRmsM'] for v in observed),
           meanDriftMm=1e3*mean(drift) if drift else None,driftCount=len(drift),
           meanExcess=mean(v['excess'] for v in observed),fuel=sum(fuel),peakFuel=max(fuel),
           transferBytes=sum(transport),tested=sum(v['candidates'] for v in observed),rows=observed)

def invariant(base,index):
    a=deepcopy(index['entities']);shared=a[0]['components']
    masks=shared.pop('ContactIndex')['common']
    assert a==base['entities'] and index['bytes']==base['bytes']+512 and base['hash']!=index['hash']
    lib=shared['Library']
    assert len(masks)==128 and not any(masks[lib['count']:])
    for i,(page,mask) in enumerate(zip(a[1:],masks)):
        count=int(lib['format'][i][0])
        rows=page['components']['MotionPage']['samples']
        union=0;common=4095
        for k in range(count):
            support=int(rows[k*16][2]);common&=support;union|=support
        assert mask==common and union==int(lib['tags'][i][3])&4095
        for prior in [0,1,2,3,1024,2048,4095]:
            bound=bin((prior&~union)|(common&~prior)).count('1')
            assert all(bound<=bin(prior^int(rows[k*16][2])).count('1') for k in range(count))

def high_masks(p,bank,nodes):
    # Exercise both upper contact bits, including the sign-adjacent bit of the 12-bit mask.
    entities=deepcopy(bank['entities']+nodes)
    components=entities[0]['components']
    lib=components['Library'];common=components['ContactIndex']['common']
    for i,page in enumerate(entities[1:1+lib['count']]):
        u=int(lib['tags'][i][3]);lib['tags'][i][3]=(u&~4095)|((u&4095)<<10)
        common[i]<<=10
        rows=page['components']['MotionPage']['samples']
        for k in range(int(lib['format'][i][0])):rows[k*16][2]=int(rows[k*16][2])<<10
    for node in entities[-len(nodes):]:
        state=node['components']['Mover']['state'];state[1][0]=int(state[1][0])<<10
    x=api.run(p,bank['entities']+nodes);y=api.run(p,entities)
    for node in nodes:
        who=node['id']
        assert api.result(x,who,'Mover')['state'][0]==api.result(y,who,'Mover')['state'][0]
        assert api.result(x,who,'MotionDetails')['costs']==api.result(y,who,'MotionDetails')['costs']
    # A declared common contact missing from the union is structurally impossible.
    common[0]=1
    rejected=p.call('plugin.run',id=api.build.NAME,case=dict(entities=entities,ticks=1),reject='status 15')
    return dict(remapped=len(nodes),inconsistent=rejected['message'])

def compare(p):
    base,rows=coverage.prepare(p)
    asset,clips=coverage.collection()
    index,other=database(p,asset['id'],p.rev,clips,coverage.POINTS,coverage.POINTS[:2],
                         fallback='pause',required=list(range(1,8)),contact_bounds=True)
    assert rows==other
    invariant(base,index)
    goals=route(base,rows)
    report=dict(indexBytes=index['bytes'],originalBytes=base['bytes'],samples=base['samples'],
                controls=high_masks(p,index,goals),groups={})
    for name,queries in [('route',goals),('development',unseen(base,rows)),('validation',independent(base))]:
        truth={q['id']:all_switches(base,q) for q in queries}
        assert all(truth.values()),[(k,len(v)) for k,v in truth.items() if not v]
        metrics={}
        for cap in [3,4]:
            for style,data in [('velocity',base),('contact',index)]:
                result=system(p,data,rows,queries,truth,cap)
                metrics[style+str(cap)]=result
                print(name,style,cap,[(k,round(result[k],5)) for k in
                    ['atLeastAsGoodAsBestSwitch','meanBoundaryMm','meanDriftMm','lost','meanExcess','fuel']],flush=True)
        report['groups'][name]=metrics
        api.save(p,'page-contacts',report)
    return report
if __name__=='__main__':
    folder=Path(sys.argv[1]).resolve();folder.mkdir(parents=True)
    p=api.build.guestbuild.Project(folder)
    p.rev=proof.install(p,p.base)
    compare(p)
