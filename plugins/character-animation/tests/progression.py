"""Temporal motion selection and presentation tests for an independent project."""
from collections import Counter
from math import cos,sin
from api import *
from author.database import intent
from coverage import prepare,mover
from voyage import create,extension

CADENCE=[1,2,3,4,5,7,12,16]
ROUTES=[
    ('stride',1.25,2,1),('dash',2.9,2,1),('creep',.66,2,1),
    ('reverse',-1.15,2,1),('spring',1.25,2,2),('marchMirror',1.25,2,3),
    ('pause',0.,1,1),('start',1.25,3,1),('stop',1.25,4,1)]

def track(p,bank,actors,ticks,commands=()):
    names=[a['id'] for a in actors]
    calls=list(commands)
    calls.extend(method(t,'clocks',actors=names+[None]*(32-len(names))) for t in range(1,ticks+1))
    calls.sort(key=lambda x:x['tick'])
    report=run(p,bank['entities']+actors,ticks=ticks,calls=calls)
    # Queries observe the last committed clock. Discard the initial empty row.
    views=[]
    for response in report['methods']:
        value=response['result']
        if 'accepted' in value:assert value['accepted']
        if 'clock' in value and value['tick']>0:views.append(value)
    assert [v['tick'] for v in views]==list(range(1,ticks))
    peak=max(hook['prePhysics']['fuel'] for hook in report['hooks'])
    return views,peak

def check(bank,views,i,clip,loop):
    clocks=[v['clock'][i] for v in views]
    meta=[v['meta'][i] for v in views]
    assert all(bank['clips'][int(c[0])]==clip for c in clocks)
    errors=[]
    for n,(x,y,row) in enumerate(zip(clocks,clocks[1:],meta),1):
        span=x[3]
        end=x[2]+row[2]/60
        expected=end%span if loop else min(end,span)
        gap=abs(y[2]-expected)
        assert 0<=y[2]<=span
        if loop:gap=min(gap,span-gap)
        assert 0<=gap<=.00001,(clip,n,x,y,row)
        errors.append(gap)
    supports=Counter(int(row[0]) for row in meta)
    if loop and len(views)>=100:
        for bit in (1,2):assert any(mask&bit for mask in supports),(clip,bit,supports)
    return dict(samples=len(errors),worstSeconds=max(errors),first=clocks[0],
                last=clocks[-1],contacts=dict(supports))

def steady(p,bank):
    checks=[]
    for name,speed,action,style in ROUTES:
        for full in [True,False]:
            actors=[mover('guide'+str(i),intent([0,speed],style=style,action=action,cadence=i),full) for i in CADENCE]
            rows,peak=track(p,bank,actors,128)
            for i,delay in enumerate(CADENCE):
                proof=check(bank,rows,i,name,action<3)
                if action>=3:assert proof['last'][2]==proof['last'][3]
                checks.append(dict(clip=name,cadence=delay,full=full,hookFuel=peak,**proof))
    save(p,'steady',checks)
    print(len(checks),'steady requests,',sum(r['samples'] for r in checks),'verified intervals',flush=True)

def steering(p,bank):
    def packet(t):
        turn=(.13*sin(.11*t)+.062*cos(.08*t)) if moving else 0
        velocity=speed+(.032*sin(.33*t)+.042*cos(.18*t) if moving else 0)
        v=[velocity*sin(turn*.33),velocity*cos(turn*.33)]
        prediction=[[x*v[0]+.12*x*x,x*v[1]] for x in [.21,.45,.69]] if path else None
        return intent(v,[sin(turn),cos(turn)],style=style,action=action,cadence=1,
                      path=prediction,playback=policy)
    checks=[]
    for name,speed,action,style in (ROUTES[0],ROUTES[1],ROUTES[3],ROUTES[7],ROUTES[8]):
        for moving,path,policy in [(True,False,'advance'),(False,True,'advance'),
                                    (True,True,'advance'),(True,False,'fromStart')]:
            updates=[method(n,'intent',actor='guide',input=packet(n)) for n in range(1,65)]
            for full in [True,False]:
                views,peak=track(p,bank,[mover('guide',packet(1),full)],64,updates)
                period=check(bank,views,0,name,action==2)
                if action>=3 and policy=='fromStart':assert period['first'][2]==0
                checks.append(dict(clip=name,full=full,forecast=path,analog=moving,
                    hookFuel=peak,policy=policy,**period))
    save(p,'steering',checks)
    print(len(checks),'changing requests,',sum(r['samples'] for r in checks),'verified intervals',flush=True)

def constraints(p,bank):
    actors=[
        mover('right',intent([0,1.25],style=1,action=2,mandatory=2,cadence=20)),
        mover('badStyle',intent([0,1.25],style=22,action=2,cadence=1)),
        mover('badHold',intent([0,1.25],style=1,action=2,cadence=25,mandatory=8)),
        mover('travel',intent(action=6,segment=1,distance=.19,pages=4,cadence=18)),
        mover('free',intent([0,1.25],style=1,action=4,playback='resample',cadence=1))]
    commands=[method(t,'intent',actor='travel',input=intent(action=6,segment=s,distance=.19,pages=4,cadence=18))
              for t,s in [(15,3),(45,1)]]
    views,_=track(p,bank,actors,94,commands)
    for v in views:
        assert int(v['meta'][0][0])&2
        t=v['clock'][3][2]
        assert (t>.74 if 15<=v['tick']<45 else t<.52),(v['tick'],t)
    for i in (1,2):check(bank,views,i,'pause',True)
    resets=sum(v['meta'][4][3]==0 for v in views)
    assert resets>=2
    save(p,'explicit',dict(ticks=len(views),support=[int(row['meta'][0][0]) for row in views],
        distances=[v['clock'][3][2] for v in views],resampleCuts=resets))
    print(len(views),'ticks with explicit constraints and fallbacks',flush=True)

def verify(p):
    cases=[{},dict(velocity=[0,1.35],style=2,action=1),dict(velocity=[.3,-.75],facing=[.7,.5],slope=[.11,.13],pages=4,cadence=3,blend=0.,cut=True,playback='fromStart'),
           dict(velocity=[.27,1],path=[[.09,.21],[.18,.44],[.27,.77]],segment=3,distance=0,mandatory=3),
           dict(style=7,action=4,playback='resample',distance=-.43,mandatory=4095)]
    bad=[dict(velocity=[1]),dict(facing=[0,0,1]),dict(path=[[0,1]]),dict(distance='0'),dict(velocity=[0,10001]),
         dict(slope=[True,1]),dict(pages=0),dict(mandatory=4096),dict(playback='rewind'),dict(cadence=1.5),dict(blend=2.1)]
    source=(ROOT/'gameplay/animation.psy').read_text()+'''
        const rows=ctx.input.cases.map(x=>animationIntent(x))
        const rejected=[]
        for(const x of ctx.input.bad){
          try{animationIntent(x)}catch(e){rejected.push(e.message)}
        }
        return {rows,rejected}
    '''
    ans=p.call('script.run',source=source,requestKey='intent-roundtrip-'+str(time.time_ns()),input=dict(cases=cases,bad=bad))['result']
    assert len(ans['rejected'])==len(bad),ans
    for params,packet in zip(cases,ans['rows']):
        assert packet==intent(**params),(params,packet,intent(**params))
    save(p,'packets',ans)
    print(len(ans['rows']),'matching intent packets,',len(ans['rejected']),'rejected malformed requests')

def controls():
    return {
        1:intent((0,1.49),style=1,action=2,cadence=3),
        32:intent((0,1.02),style=1,action=2,cadence=2),
        52:intent((0,1.25),style=1,action=3,cadence=1,playback='fromStart'),
        151:intent((0,2.85),style=1,action=2,cadence=1),
        188:intent((0,-1.15),style=1,action=2,cadence=4)
    }
def stage(p,b,script):
    actors=['lead','phaseA','phaseB','phaseC']
    params=dict(names=actors,buffer=actors+[None]*(32-len(actors)),actions=controls(),clips=b['clips'])
    source=script.read_text()+'\n'+''.join('const '+k+'='+json.dumps(v)+'\n' for k,v in params.items())+(ROOT/'tests'/'follow.psy').read_text()
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1,actorView=dict(fields=['translation','seconds','clip'],components=[]))),
         dict(op='script.set',id='game',source=source)]
    for e in b['entities'][1:]+[b['entities'][0]]:
        ops.append(create(e['id'],[0,0,0],**extension(**e['components'])))
    for i,id in enumerate(actors):
        ext=extension(Follower=dict(leader='lead',phase=i*.25)) if i else extension(Mover=dict(library=b['id'],input=controls()[1]),MotionDetails={})
        ops.append(create(id,[i*1.3,0,0],Visual=dict(kind='model',clip='stride',asset='body'),Driver={},**ext))
    for i in range(0,len(ops),48):
        p.rev=p.call('scene.patch',base=p.rev,ops=ops[i:i+48],requestKey='set-'+str(i))['revision']
def collect(p):
    name='check-'+str(time.time_ns())
    game=p.call('run.start',revision=p.rev,requestKey=name)['run']
    t=0;checks=[]
    try:
        for end in [24,53,85,143,164,214]:
            r=p.call('run.step',run=game,expectedTick=t,ticks=end-t,requestKey=name+'-'+str(end))
            t=r['tick'];assert t==end,r.get('error')
            row=p.call('play.inspect',run=game)['state']
            assert row['tick']==t and all(d['count']==t-2 for d in row['stats'])
            print(t,[(v['id'],v['errors'],round(v['peak'],6),v['terminal']) for v in row['stats']],flush=True)
            checks.append(dict(state=row,digest=r['digest']))
    finally:p.call('run.stop',run=game,expectedTick=t,requestKey=name+'-end')
    save(p,'followers',checks)
    return checks[-1]['state']['stats']

def qualify(p):
    verify(p)
    bank,_=prepare(p)
    steady(p,bank)
    steering(p,bank)
    constraints(p,bank)
    stage(p,bank,ROOT/'gameplay/animation.psy')
    stats=collect(p)
    assert sum(r['errors'] for r in stats)==0 and min(r['terminal'] for r in stats)>10

if __name__=='__main__':qualify(session())
