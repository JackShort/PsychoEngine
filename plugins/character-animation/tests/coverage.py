"""Indexed clips from one public fixture and a recorded route for all selectors."""
from math import sin,cos,pi,dist,sqrt
from statistics import mean
from copy import deepcopy
from api import *
from fixture import character
from posture import human
from author.database import database,reflect,intent,turn
POINTS=['ankle.L','ankle.R','wrist.L','wrist.R','head']
ACTIONS={'idle':1,'cycle':2,'start':3,'stop':4,'turn':5,'action':6}

def collection():
    asset=character();profile=human()
    s=asset['settings'];clips=s['animations'];index=s['locomotion']['clips']
    s['locomotion'].update(fps=60,features=POINTS[2:])
    def derive(source,name,kind,period,**opts):
        t=deepcopy(index[source]);clip=deepcopy(next(c for c in clips if c['name']==source))
        before=clip['channels'][0]['times'][-1]
        for channel in clip['channels']:channel['times']=[t*period/before for t in channel['times']]
        clip['name']=name
        contacts={k:[[x*period/before for x in a] for a in v] for k,v in t['contacts'].items()}
        index[name]=dict(kind=kind,contacts=contacts,**opts)
        clips.append(clip)
        return clip
    def mirror(source,name):
        base=next(c for c in clips if c['name']==source)
        track=index[source];marks=s['markers'].get(source,[])
        reflected,profile_track,events=reflect(profile,base,track,marks,name=name,
                                                events=dict(stepL='stepR',stepR='stepL'))
        index[name]=profile_track;clips.append(reflected)
        if events:s['markers'][name]=events
    derive('stride','start','start',1.24,velocity=[0,1.25])
    derive('stride','stop','stop',1.26,velocity=[0,1.25])
    derive('stride','clockwise','turn',1.2,path=[[0,0,0,0],[.58,0,.03,.80],[1.2,0,0,1.57]])
    mirror('clockwise','counter')
    mirror('veer','veerLeft');mirror('stride','marchMirror')
    reverse=derive('stride','reverse','cycle',1.35,velocity=[0,-1.15])
    for c in reverse['channels']:c['values']=c['values'][::-1]
    index['reverse']['contacts']={k:[[1.35-b,1.35-a] for a,b in v[::-1]]
                                 for k,v in index['reverse']['contacts'].items()}
    derive('stride','creep','cycle',1.8,velocity=[0,.66])
    derive('dash','hustle','cycle',1.1,velocity=[0,2.1])
    derive('spring','recover','action',1.55,velocity=[0,.16])
    desc=[]
    for name,t in index.items():
        mirrored=name in ['marchMirror','counter','veerLeft']
        style=2 if name in ('spring','hustle') else 3 if name=='marchMirror' else 1
        opts=dict(name=name,style=style,action=ACTIONS[t['kind']],mirror=mirrored)
        if name=='recover':opts.update(distance=[[0,.95],[.52,0],[.74,.35],[1.55,0]])
        desc.append(opts)
    return asset,desc

def prepare(p):
    asset,clips=collection()
    info=p.call('models.prepare',base=p.rev,requestKey='bank-model',**asset)
    p.rev=info['revision'];save(p,'model-info',info)
    bank,rows=database(p,asset['id'],p.rev,clips,POINTS,POINTS[:2],fallback='pause',required=[*range(1,8)])
    save(p,'library',bank);save(p,'motion-rows',rows)
    return bank,rows

def mover(name,requested,full=True):
    return actor(name,Mover=dict(library='phases',input=requested),**({'MotionDetails':{}} if full else {}))

def sample(p,b,req):
    entities=b['entities']+[mover('a',req)]
    run_args=dict(entities=entities,ticks=1,calls=[method(1,'match',actor='a')])
    trial=run(p,**run_args)
    row=query(trial)
    assert row['found'] and row['state']==result(trial,'a','Mover')['state']
    row.update(clip=b['clips'][int(row['state'][0][0])],fuel=trial['hooks'][0]['prePhysics']['fuel'])
    return row


ROUTE=[
 ('start','pause',.3,[0,1.25],[0,1],1,3),
 ('accelerate','stride',.29,[0,2.9],[0,1],1,2),
 ('stop','dash',.22,[0,0],[0,1],1,4),
 ('right','stride',.18,[0,.1],[1,0],1,5),
 ('left','stride',.4,[0,.1],[-1,0],1,5),
 ('reverse','stride',.78,[0,-1.15],[0,1],1,2),
 ('alert','stride',.85,[0,1.25],[0,1],2,2),
 ('mirror','stride',.02,[0,1.25],[0,1],3,2),
]

def preceding(b,clip,frame):
    lib=b['entities'][0]['components']['Library']
    tag=b['clips'].index(clip)
    for j,(info,fmt) in enumerate(zip(lib['tags'],lib['format'])):
        if info[0]==tag and fmt[1]<=frame<fmt[1]+fmt[0]:
            rows=b['entities'][1+j]['components']['MotionPage']['samples']
            i=16*(frame-int(fmt[1]));s=rows[i:i+16]
            return [[tag,frame,*s[0][:2]],[s[0][2],0,0,1],[*s[1][:2],s[3][3],0],
                    [0,0,j+1,0],[0,0,0,0],[0,0,0,0]],s[4:]
    raise ValueError('no sample')

def metrics(rows,before,clip,frame):
    samples=rows[clip];after=samples[frame]
    a=before['contacts'];b=after['contacts']
    rms=sqrt(mean(dist(before['points'][name],after['points'][name])**2 for name in POINTS))
    drift=[]
    for foot in b:
        def position(row):
            x,z,heading=row['path'];p,y,q=row['points'][foot]
            dx,dz=turn(p,q,heading)
            return [x+dx,z+dz]
        x=position(after)
        for other in samples[frame+1:frame+13]:
            if foot not in other['contacts']:break
            drift.append(dist(position(other),x))
    return dict(boundaryRmsM=rms,missing=len(set(a)-set(b)),changed=len(set(a)^set(b)),
                plantedDriftM=max(drift,default=None),plantObservations=len(drift))

def compare(p,b,rows):
    stages=[];trials=[]
    for label,clip,time,v,facing,style,action in ROUTE:
        before=min(rows[clip],key=lambda r:abs(r['seconds']-time))
        core=p.call('models.match',id=b['asset'],clip=clip,seconds=before['seconds'],iterations=256,
                    query=dict(velocity=[v[0],0,v[1]],facing=facing))
        item=dict(label=label,fromClip=clip,seconds=before['seconds'],velocity=v,facing=facing,
                  style=style,action=action)
        for mode in ['graph','match']:
            row=core[mode]
            item[mode]=dict(**row,**metrics(rows,before,row['clip'],row['frame']))
        node=mover(label,intent(v,facing,style=style,action=action,pages=3))
        prior,history=preceding(b,clip,before['frame'])
        node['components']['Mover']['state']=prior
        node['components']['MotionDetails']['history']=history
        stages.append(node);trials.append(item)
    save(p,"inputs",stages)
    report=run(p,b['entities']+stages)
    neutral=deepcopy(stages)
    for row in neutral:
        row['components']['Mover']['input'][3][:2]=[0,0]
    unfiltered=run(p,b['entities']+neutral)
    for item in trials:
        label=item['label']
        row=result(report,label,'Mover');detail=result(report,label,'MotionDetails')
        state=row['state'];clip=b['clips'][int(state[0][0])];frame=int(state[0][1])
        before=min(rows[item['fromClip']],key=lambda r:abs(r['seconds']-item['seconds']))
        after=metrics(rows,before,clip,frame)
        raw=result(unfiltered,label,'Mover')['state']
        raw_clip=b['clips'][int(raw[0][0])];raw_frame=int(raw[0][1])
        item['unfiltered']=dict(**metrics(rows,before,raw_clip,raw_frame),clip=raw_clip,
            frame=raw_frame,candidates=raw[3][1])
        perceptual=sqrt(mean(dist(before['points'][n],detail['pose'][i][:3])**2 for i,n in enumerate(POINTS)))
        item['advanced']=dict(**after,clip=clip,frame=frame,candidates=state[3][1],
                              smoothedRmsM=perceptual,cost=detail['costs'],
                              correction=detail['correction'],alternatives=detail['alternatives'],
                              rejected=detail['rejected'])
        assert perceptual<.0001 or state[1][3]==1,(label,state,perceptual)
    def summarize(mode):
        selected=[r[mode] for r in trials]
        stats={k:mean(t[k] for t in selected if t[k]!=None)
                for k in ('boundaryRmsM','missing','changed','plantedDriftM','candidates')}
        if mode in ['graph','match']:stats['searchMicros']=mean(r['micros'] for r in selected)
        else:stats['pluginRunMicrosPerActorIncludingLaunch']=(report if mode=='advanced' else unfiltered)['elapsedUs']/len(stages)
        return stats
    answer=dict(trials=trials,baseline=core['database'],bytes=b['bytes'],profiles={
                k:summarize(k) for k in ('graph','match','unfiltered','advanced')},timingScope=core['timingScope'],
        pluginScope='Public isolated plugin.run includes serialization and process launch, excluded from relative timing')
    save(p,'coverage',answer)
    print([(item['label'],item['advanced']['clip']) for item in trials])
    assert [t['advanced']['clip'] for t in trials]==['start','dash','stop','clockwise','counter','reverse','spring','marchMirror']
    return answer

def scale(p,b):
    leaders=[mover('guide'+str(i),intent((0,1.25),style=1,action=2,pages=1,cadence=4)) for i in range(16)]
    group=deepcopy(b['entities'])
    group+=[actor('member'+str(i)) for i in range(240-16-len(group))]
    for i,item in enumerate(group):
        item['components']['Follower']=dict(leader='guide'+str(i%16),phase=(i%12)/12,detail=2+i%3)
    probe=run(p,leaders+group,14)
    stamps=[result(probe,item['id'],'Follower') for item in group]
    assert len(stamps)==224 and {r['sourceTick'] for r in stamps}=={14}
    assert len({r['clock'][1] for r in stamps})>=10
    assert {r['support'] for r in stamps}>={1,2,0}
    hot=max([h['prePhysics'] for h in probe['hooks']],key=lambda h:h['fuel'])
    answer=dict(actors=len(probe['entities']),leaders=len(leaders),followers=len(group),
                phases=len({r['clock'][1] for r in stamps}),peak=hot,digest=probe['stateDigest'])
    save(p,'scale',answer);print('scale',answer)
    return answer

def qualify(p):
    b,rows=prepare(p)
    assert b['samples']>=1024 and b['missingActions']==[7]
    assert b['analysis']['recover']['segments']==3
    assert not b['analysis']['start']['loop'] and b['analysis']['creep']['loop']
    compare(p,b,rows)
    tests={}
    for name,req in [('badStyle',intent(style=24)),('badHold',intent(mandatory=8)),
            ('rightFoot',intent((0,1.25),style=1,action=2,mandatory=2)),
            ('segmentA',intent(action=6,segment=1,distance=.19,pages=4)),
            ('segmentB',intent(action=6,segment=3,distance=.19,pages=4)),
            ('limit',intent((0,6.1),[1,0],action=2,slope=[.95,0]))]:
        tests[name]=sample(p,b,req)
    save(p,'decisions',tests)
    for key in ('badStyle','badHold'):
        assert tests[key]['clip']=='pause' and tests[key]['state'][1][2]>0
    assert int(tests['rightFoot']['state'][1][0])&2
    assert tests['segmentA']['state'][0][2]<.52 and tests['segmentB']['state'][0][2]>.74
    assert abs(tests['limit']['correction'][1][2]-.48)<1e-5
    scale(p,b)
    return b




def adaptation(p,bank):
    from posture import deck
    h=human()
    def run_case(enabled=True,cut=False):
        limits=[.09,.32,.38,.06]
        shifts=[[0,.13,0,0]]*2+[[0]*4]*10
        request=intent((0,1.25),(.34,.94),style=2,action=2,slope=[.41,.53],cut=cut,pages=2)
        subject=mover('tester',request)
        subject['components'].update(Rig=h['rig'],Posture=dict(rig='tester'),
            Adaptation=dict(owned=3,landmarks=[1,2]+[0]*10,limits=limits,
                            shift=shifts,mix=1 if enabled else 0,applyContacts=True))
        return run(p,bank['entities']+[subject,deck()],11,[method(8,'intent',actor='tester',
            input=intent((0,3.1),(.82,.57),style=1,action=2,slope=[.65,.34],cut=cut))])
    a=run_case();b=run_case(False);c=run_case(cut=True)
    d=result(a,'tester','Adaptation')
    assert d['clipped'] and abs(d['applied'][1])<=.321 and d['applied'][2]<=.381,d
    assert result(a,'tester')['solvedTick']==11
    assert d['plantMask']==int(result(a,'tester','Mover')['state'][1][0])
    changes=[dist(u[:3],v[:3]) for u,v in zip(d['corrected'][:2],result(b,'tester','Adaptation')['corrected'][:2])]
    assert max(changes)>.02
    assert max(r[3] for r in result(c,'tester','MotionDetails')['pose'])==0
    assert max(r[3] for r in result(a,'tester','MotionDetails')['pose'])>.01
    report=dict(input=d['requested'],applied=d['applied'],clippedMask=d['clipped'],
                ankleCorrectionM=changes,pelvis=result(a,'tester')['pelvis'])
    save(p,'adaptation',report)
    print('adaptation',report)
    return report


if __name__=='__main__':
    p=session();adaptation(p,qualify(p))
