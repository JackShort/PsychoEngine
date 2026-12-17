"""Budget transfers, gain continuity and replay on a moving focus point."""
from math import dist
from api import *
from author.bind import bind
from fixture import character
from voyage import create,extension

TICKS=(1,5,9,16,17,18,19,20,21,25,29,33,41,45,49,53,57)

def stage(p,planned):
    p.rev=p.call('models.prepare',base=p.rev,requestKey='rig',**character())['revision']
    reader,_=bind(p,'body',{'joints':['neck','head']},'g0')
    common=dict(placement=[reader['part'],reader['asset'],*reader['nodes'][:2]],mesh=reader['mesh'],
               limits=[.56,.34],point=[1.2,3.,2.],capture=True,response=[15,2.3],noise=0.)
    game="""return {step(f){
      const t=f.tick
      const x=t<=8?-3.58:t<=16?-2.99:t<=40?3.58:-3.58
      return {actors:{lead:{translation:[x,0,0]}}}
    }}"""
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='terrain.configure',value=dict(form='flat',water='dry')),
         dict(op='script.set',id='game',source=game),create('lead',[-3.58,0,0],Driver={})]
    for i in range(12):
        control=dict(Attention=dict(common))
        if planned and i==0:
            control['AttentionPlan']=dict(anchor='lead',slots=3,changes=1,interval=8,fade=5,
                   margin=.32,keep=['g0']+[None]*7)
        ops.append(create('g'+str(i),[i-6,0,0],Driver={},Visual=dict(kind='model',asset='body',clip='pause'),
                          **extension(**control)))
    p.rev=p.call('scene.patch',base=p.rev,ops=ops,requestKey='scene')['revision']

def record(p,planned):
    run=p.call('run.start',revision=p.rev,requestKey='open')['run']
    t=0;frames={}
    try:
        for n in TICKS:
            step=p.call('run.step',run=run,expectedTick=t,ticks=n-t,requestKey='step/'+str(n))
            t=step['tick'];assert t==n,step.get('error')
            if t==18:snapshot=p.call('run.snapshot',run=run,expectedTick=t,requestKey='save')['snapshot']
            commands=p.call('play.inspect',run=run)['jointControls']
            gains={r['entity']:r['weights'][1] for r in commands['rows']}
            rows=p.call('play.actors',run=run,fields=['extensions'],limit=30)['rows']
            table={r['id']:r['extensions'][build.NAME] for r in rows if r['id'].startswith('g')}
            assert len(table)==12
            live={name:c['Attention']['solved'] for name,c in table.items() if c['Attention']['observedTick']==t}
            assert set(live)==set(gains)
            if planned:
                plan=table['g0']['AttentionPlan']
                assert plan['population']==12
                active={k for k in plan['active'] if k}
                assert len(active)==3 and 'g0' in active
                assert len(gains) in (3,4)
                assert all(0<=v<=1 for v in gains.values())
                if t>=5:assert abs(sum(gains.values())-3)<.00001
            else:
                active=set(gains)
                assert len(active)==12
            frames[t]=dict(digest=step['digest'],gains=gains,active=sorted(active),pose=live)
            if planned:print('assigned',t,sorted(active),gains,flush=True)
        snapshot_result=p.call('run.restore',run=run,expectedTick=t,snapshot=snapshot,requestKey='restore')
        t=snapshot_result['tick'];assert t==18
        repeat=p.call('run.step',run=run,expectedTick=t,ticks=39,requestKey='replay')
        t=repeat['tick'];assert t==57 and repeat['digest']==frames[57]['digest']
        save(p,'schedule',frames)
        return frames
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey='stop')

def invalid(p):
    before=p.call('session.attach')['revision']
    bad={}
    for duplicate,code in ((False,77),(True,74)):
        plan=dict(slots=1,keep=['a','b']+[None]*6)
        subjects=[actor('a',[0,0,0],AttentionPlan=plan,Attention={}),
                  actor('b',[1,0,0],Attention={})]
        if duplicate:subjects[1]['components']['AttentionPlan']=dict(slots=2)
        result=p.call('plugin.run',id=build.NAME,case=dict(entities=subjects,ticks=1),
                      reject='status '+str(code))
        bad[code]=result['message']
    assert p.call('session.attach')['revision']==before
    save(p,'invalid-plan',bad)

def check(directory):
    directory=Path(directory)
    for name,planned in [('limited',True),('full',False)]:
        p=session(directory/name);stage(p,planned)
        frames=record(p,planned)
        if planned:
            invalid(p);limited=frames
        else:unlimited=frames
    assert limited[5]['active']==limited[9]['active']==['g0','g2','g3']
    assert limited[17]['active']==['g0','g10','g3']
    assert limited[29]['active']==['g0','g10','g9']
    assert limited[57]['active']==limited[5]['active']
    incoming=[limited[t]['gains']['g10'] for t in range(17,22)]
    outgoing=[limited[t]['gains'].get('g2',0) for t in range(17,22)]
    assert all(a<b for a,b in zip(incoming,incoming[1:]))
    assert all(abs(a+b-1)<.00001 for a,b in zip(incoming,outgoing))
    peak=max(dist(limited[n]['pose']['g0'],unlimited[n]['pose']['g0']) for n in TICKS if n>=5)
    assert peak<.00001
    confirmed=[dist(limited[n]['pose'][key],unlimited[n]['pose'][key]) for n in TICKS
               for key in limited[n]['active'] if limited[n]['gains'][key]>=.999]
    print('priority actor peak',peak,'full weight peak',max(confirmed))
    assert max(confirmed)<.004,max(confirmed)
    build.guestbuild.write(directory/'budget.json',dict(priorityPeakM=peak,fullGainPeakM=max(confirmed),fullGainSamples=len(confirmed),entering=incoming,
         leaving=outgoing,population=12,stable=3,peak=max(len(r['gains']) for r in limited.values()),
         snapshot=18,replay=57))

if __name__=='__main__':check(sys.argv[1])
