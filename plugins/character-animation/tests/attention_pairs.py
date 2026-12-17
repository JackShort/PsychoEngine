"""Whole-pair transitions, sharp distance cuts, reactivation, and replay.

Run 'python3 -B tests/attention_pairs.py NEW_FOLDER' against a built package.
The generated mannequin and all project inputs are local to this test.
"""
import json
from math import dist
from api import *
from author.bind import bind
from fixture import character
from voyage import create, extension

PAIR = (('one','two'),('three','four'))
ACTORS = ['one','two','three','four','fixed']
WEIGHTS = (.15625,.5,.84375,1.)

def encode(pairs):
    names=[v for pair in pairs for v in pair]
    assert len(names)<=256
    return names + [None]*(256-len(names))

def dormant(p):
    # A probe has transforms and no authenticated rig. Any attempted joint
    # read fails the tick. All 256 placements stay attached as the plan ranks.
    ids=['member'+str(i) for i in range(256)]
    plan=dict(radius=1.,interval=3,fade=2,pairs=encode(zip(ids[::2],ids[1::2])))
    crowd=[actor(name,[5.+i*.2,0,0],Attention={}) for i,name in enumerate(ids)]
    crowd[0]['components']['AttentionPlan']=plan
    x=run(p,crowd,ticks=4)
    schedule=result(x,ids[0],'AttentionPlan')
    assert schedule['population']==256 and schedule['eligible']==0 and schedule['epoch']==2
    assert not any(schedule['active'])
    costs=[]
    assert [r['tick'] for r in x['hooks']]==[1,2,3,4]
    for hook in x['hooks']:
        for phase in ('animation','postPhysics'):
            row=hook[phase]
            assert row['poseNodes']==0 and row['poseWork']==0
            if phase=='animation':
                costs.append({k:row[k] for k in ('fuel','hostCalls','poseNodes','poseWork','transferBytes')})
    assert max(row['transferBytes'] for row in costs[1:3])<512
    bad={}
    cases=[(76,dict(changes=1)),(77,dict(slots=3,keep=[ids[0],ids[2]]+[None]*6)),
           (78,dict(pairs=encode([(ids[0],ids[0])]))),
           (78,dict(pairs=encode([(ids[0],ids[1]),(ids[1],ids[2])]))),
           (78,dict(pairs=encode([(ids[0],None)])))]
    prior=p.call('session.attach')['revision']
    for idx,(status,values) in enumerate(cases):
        crowd[0]['components']['AttentionPlan']=dict(plan,**values)
        invalid=p.call('plugin.run',id=build.NAME,case=dict(entities=crowd,ticks=1),
                       reject='status '+str(status))
        bad[str(idx)]=invalid['message']
    assert p.call('session.attach')['revision']==prior
    save(p,'inactive',dict(population=schedule['population'],epochs=schedule['epoch'],costs=costs,invalid=bad))

def setup(p,planned):
    p.rev=p.call('models.prepare',base=p.rev,requestKey='rig',**character())['revision']
    reader,_=bind(p,'body',{'joints':['neck','head']},'one')
    layer=dict(placement=[reader['part'],reader['asset'],*reader['nodes'][:2]],mesh=reader['mesh'],
               limits=[.56,.34],point=[1.2,3.,2.],capture=True,response=[15,2.3],noise=0.)
    game="""return {step(f){
      const x=[0,-.95,-1.2,-.8,4.9,.25,30,30,.25][Math.floor((f.tick-1)/6)]
      if(PLANNED){
        const patch={point:[x,0,0]}
        if(f.tick===37)patch.keep=Array(8).fill(null)
        const e=f.extension("character-animation")
        e.write("one","AttentionPlan",patch)
        if(f.tick===9||f.tick===11)for(const id of ["one","two","fixed"])
          e.write(id,"Attention",{capture:f.tick===11})
      }
      return {}
    }}""".replace('PLANNED','true' if planned else 'false')
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1,actorView='none')),
         dict(op='terrain.configure',value=dict(form='flat',water='dry')),
         dict(op='script.set',id='game',source=game)]
    for name,x in zip(ACTORS,[0,3.5,5,-20,14]):
        control=dict(Attention=layer)
        if planned and name=='one':
            control['AttentionPlan']=dict(slots=3,changes=2,interval=6,fade=4,radius=.75,
                                         margin=.3,pairs=encode(PAIR),keep=['fixed']+[None]*7)
        ops.append(create(name,[x,0,0],Driver={},Visual=dict(kind='model',asset='body',clip='pause'),
                          **extension(**control)))
    p.rev=p.call('scene.patch',base=p.rev,ops=ops,requestKey='scene')['revision']

def record(p,planned):
    run=p.call('run.start',revision=p.rev,requestKey='open')['run']
    t=0
    frames={}
    try:
        for n in range(1,55):
            tick=p.call('run.step',run=run,expectedTick=t,ticks=1,requestKey='step/'+str(n))
            t=tick['tick'];assert t==n,tick.get('error')
            if t==32:checkpoint=p.call('run.snapshot',run=run,expectedTick=t,requestKey='save')['snapshot']
            command=p.call('play.inspect',run=run)['jointControls']
            gain={r['entity']:r['weights'][1] for r in command['rows']}
            actors=p.call('play.actors',run=run,fields=['extensions'],limit=16)['rows']
            state={a['id']:a['extensions'][build.NAME] for a in actors if a['id'] in ACTORS}
            assert len(state)==5
            current={name:row['Attention']['solved'] for name,row in state.items()
                     if row['Attention']['observedTick']==t}
            masked=planned and t in (9,10)
            if masked:
                assert not current and len(gain)==3
            else:assert set(current)==set(gain)
            frame=dict(digest=tick['digest'],gain=gain,markers=current)
            if planned:
                plan=state['one']['AttentionPlan']
                frame.update(eligible=plan['eligible'],sample=plan['sampleTick'],
                         active=sorted(x for x in plan['active'] if x))
                assert plan['population']==5 and plan['watchers']==len(current)
                assert len(gain)<=5 and len(frame['active'])<=3
                assert frame['sample']==1+6*((t-1)//6)
                for a,b in PAIR:
                    assert gain.get(a,0)==gain.get(b,0)
                    for key in ('active','entering','leaving'):
                        assert (a in plan[key])==(b in plan[key])
            else:assert len(gain)==5
            frames[t]=frame
        replay=p.call('run.restore',run=run,expectedTick=t,snapshot=checkpoint,requestKey='restore')
        t=replay['tick'];assert t==32
        for n in range(33,55):
            step=p.call('run.step',run=run,expectedTick=t,ticks=1,requestKey='replay/'+str(n))
            t=step['tick'];assert t==n and step['digest']==frames[n]['digest']
        save(p,'frames',frames)
        return frames
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey='stop')

def check(folder):
    directory=Path(folder).resolve()
    planned=session(directory/'paired')
    dormant(planned)
    setup(planned,True)
    active=record(planned,True)
    full=session(directory/'full')
    setup(full,False)
    reference=record(full,False)
    def current(t):return active[t]['active']
    assert not active[10]['markers'] and len(active[11]['markers'])==3
    assert current(1)==current(7)==['fixed','one','two']
    assert current(13)==current(19)==['fixed']
    assert current(25)==['fixed','four','three']
    assert current(31)==current(1)
    for t,v in enumerate(WEIGHTS,31):
        assert active[t]['gain']['one']==v and active[t]['gain'].get('three',0)==1-v
    assert active[37]['eligible']==0 and len(current(37))==1
    assert current(43)==[] and not active[46]['gain']
    assert current(49)==['one','two']
    exact=[dist(x['markers'][k],reference[t]['markers'][k]) for t,x in active.items()
           for k,v in x['gain'].items() if v==1 and k in x['markers']]
    assert max(exact)<.004,max(exact)
    report=dict(ticks=len(active),fullWeight=len(exact),worstErrorM=max(exact),restoredDuringFade=32,replayedTicks=22,
                controls=sum(len(row['gain']) for row in active.values()),
                reference=sum(len(row['gain']) for row in reference.values()),
                idleTicks=sum(not row['gain'] for row in active.values()),incoming=list(WEIGHTS),captureMuted=[9,10])
    build.guestbuild.write(directory/'summary.json',report)
    print(report,flush=True)

if __name__=='__main__':check(sys.argv[1])
