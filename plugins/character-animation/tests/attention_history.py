"""Grounded turns before admission, static and deliberately unsupported targets.

Run 'python3 -B tests/attention_history.py NEW_FOLDER' after building the guest.
"""
import json
from math import degrees,dist
from api import *
from author.bind import bind
from fixture import character
from voyage import create,extension

# Yaw endpoints in degrees, target sampling cadence. Actors 3, 4 and 5
# respectively have a static heading, an ambiguous turn and an entity target.
CASES=((50,-10,1),(-43,16,5),(25,-11,2),(0,0,1),
       (150,-20,1),(30,-17,3),(0,0,1),(15,-30,3))
TICKS=(1,49,55,60,61,64,66,67,68,70,74,80)
def stage(p,variant):
    p.rev=p.call('models.prepare',base=p.rev,requestKey='body',**character())['revision']
    reader,_=bind(p,'body',{'joints':['neck','head']},'lead0')
    look=dict(placement=[reader['part'],reader['asset'],*reader['nodes'][:2]],mesh=reader['mesh'],
           limits=[.47,.29],point=[0.,1.6,4.],capture=True,response=[12,2.25],noise=0.)
    script="""const tracks=CASES
    return {step(f){
      const n=f.tick
      const actors={}
      if(PLAN && n===61)f.extension("character-animation").write("lead0","AttentionPlan",{point:[0,0,0]})
      actors.focus={translation:[Math.sin(n*.04),1.6,4]}
      for(let i=0;i<tracks.length;i++){
        const k=Math.max(0,Math.min((n-49)/12,1))
        const u=i===2?k*k*(3-2*k):k
        const a=(tracks[i][0]*(1-u)+tracks[i][1]*u)*Math.PI/360
        actors["lead"+i]={translation:[i===6?1.4-2.7*k:0,0,0],rotation:[0,Math.sin(a),0,Math.cos(a)]}
      }
      return {actors}
    }}""".replace("CASES",json.dumps(CASES)).replace("PLAN",'false' if variant=='full' else 'true')
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1,actorView='none')),
         dict(op='terrain.configure',value=dict(form='flat',water='dry')),
         dict(op='script.set',id='game',source=script),create('focus',[0,1.6,4],Driver={})]
    for i,(_,_,cadence) in enumerate(CASES):
        layer=dict(look,cadence=cadence)
        if i==5:layer.update(target='focus',point=[0,0,0])
        setup=dict(Attention=layer)
        if variant!='full' and i==0:
            setup['AttentionPlan']=dict(slots=8,changes=8,fade=6,interval=12,margin=.1,
                            radius=2,point=[0,0,40],headingHistory=variant=='history')
        ops.append(create('lead'+str(i),[0,0,0],Driver={},Visual=dict(kind='model',asset='body',clip='pause'),
                   **extension(**setup)))
    p.rev=p.call('scene.patch',base=p.rev,ops=ops,requestKey='actors')['revision']

def record(p,variant):
    key='observe'+str(time.time_ns())
    run=p.call('run.start',revision=p.rev,requestKey=key)['run']
    t=0;frames={}
    try:
        for n in TICKS:
            state=p.call('run.step',run=run,expectedTick=t,ticks=n-t,requestKey=key+'/'+str(n))
            t=state['tick'];assert t==n,state.get('error')
            if t==55:snap=p.call('run.snapshot',run=run,expectedTick=t,requestKey=key+'/save')['snapshot']
            rows=p.call('play.actors',run=run,fields=['extensions'],limit=16)['rows']
            members={v['id']:v['extensions'][build.NAME] for v in rows if v['id'].startswith('lead')}
            controls=p.call('play.inspect',run=run)['jointControls']
            count=8 if t>=61 or variant=='full' else 0
            assert len(members)==8 and controls['count']==count
            if variant!='full':assert members['lead0']['AttentionPlan']['watchers']==count
            shots=[members['lead'+str(i)]['Attention'] for i in range(8)]
            assert all(v['sourceTick']==v['observedTick']==(t if count else 0) for v in shots)
            frames[t]=dict(digest=state['digest'],actors=shots)
        replay=p.call('run.restore',run=run,expectedTick=t,snapshot=snap,requestKey=key+'/reset')
        t=replay['tick'];assert t==55
        for n in [61,66,80]:
            step=p.call('run.step',run=run,expectedTick=t,ticks=n-t,requestKey=key+'/again/'+str(n))
            t=step['tick'];assert t==n and step['digest']==frames[n]['digest']
        save(p,'history',frames)
        return frames
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey=key+'/done')
def check(path):
    folder=Path(path).resolve()
    data={}
    for variant in ('history','regular','full'):
        p=session(folder/variant);stage(p,variant);data[variant]=record(p,variant)
    rows=[]
    for i in range(len(CASES)):
        history=data['history'][61]['actors'][i]
        assert history['historyTick']==61
        span,correction=history['history']
        assert span==(0 if i in (4,5) else 12)
        def discrepancy(name,t):
            return degrees(dist(data[name][t]['actors'][i]['motion'][:2],
                                data['full'][t]['actors'][i]['motion'][:2]))
        a,b=[discrepancy(name,66) for name in ('regular','history')]
        rows.append(dict(actor=i,sampleTicks=CASES[i][-1],span=span,
                    priorDegrees=degrees(correction),original=a,predicted=b))
        if i in (3,4,5):
            for t in TICKS:
                assert data['history'][t]['actors'][i]['motion']==data['regular'][t]['actors'][i]['motion']
        else:assert b<a and b<2.,rows[-1]
    build.guestbuild.write(folder/'summary.json',dict(admit=61,fullWeight=66,restore=55,replayed=[61,66,80],rows=rows))
    print('Full weight error in degrees at tick 66',[(round(v['original'],3),round(v['predicted'],3)) for v in rows])
if __name__=='__main__':check(sys.argv[1])
