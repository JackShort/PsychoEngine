"""A moving local target and a released control on an ordinary Visual."""
from math import dist,hypot
from api import *
from fixture import character
from voyage import create,extension
from author.bind import bind

def verify(p):
    p.rev=p.call('models.prepare',base=p.rev,requestKey='rig',**character())['revision']
    profile={'joints':['neck','head']}
    reader,_=bind(p,'body',profile,'guide')
    layer=dict(placement=[reader['part'],reader['asset'],*reader['nodes'][:2]],mesh=reader['mesh'],
               limits=[.53,.31],target='lantern',point=[0,.15,0],cadence=3,capture=True,
               response=[17,2.2],noise=0.)
    program="""return {step(f) {
      const n=f.tick
      const e=f.extension("character-animation")
      const prior=e.read("guide","Attention")
      const right=n<=32
      if(n===70)e.write("guide","Attention",{weight:0})
      return {actors:{lantern:{translation:[right?1.4:-1.4,right?2.8:1.,2.]}},
        state:{observed:prior.observedTick,source:prior.sourceTick}}
    }}"""
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='terrain.configure',value=dict(form='flat',water='dry')),
         dict(op='script.set',id='game',source=program),
         create('lantern',[1,2.8,2],Driver={}),
         create('guide',[0,0,0],Driver={},Visual=dict(kind='model',asset='body',clip='pause'),
                **extension(Attention=layer))]
    p.rev=p.call('scene.patch',base=p.rev,ops=ops,requestKey='scene')['revision']
    run=p.call('run.start',revision=p.rev,requestKey='open')['run']
    stamp=0;rows={}
    try:
        for n in (1,2,31,32,33,36,68,70,73):
            result=p.call('run.step',run=run,expectedTick=stamp,ticks=n-stamp,requestKey='step/'+str(n))
            stamp=result['tick'];assert stamp==n,result.get('error')
            observed=p.call('play.inspect',run=run)
            row=p.call('play.actors',run=run,id='guide')['rows'][0]['extensions'][build.NAME]['Attention']
            assert row['observedTick']==row['sourceTick']==n
            assert observed['state']==dict(observed=n-1,source=n-1)
            assert observed['jointControls']['count']==int(n<70)
            assert n-row['sampleTick']<3
            assert hypot(*row['motion'][2:])<=2.2001
            if n-1 in rows:assert dist(row['prior'],rows[n-1]['solved'])<.00001
            if n>=70:assert dist(row['incoming'],row['solved'])<.00001
            rows[n]=row
        assert rows[31]['motion'][0]>.35 and rows[31]['motion'][1]>.16
        assert rows[68]['motion'][0]<-.35 and rows[68]['motion'][1]<-.05
        save(p,'attention',rows)
        print('attention',rows[31]['motion'],rows[68]['motion'])
    finally:p.call('run.stop',run=run,expectedTick=stamp,requestKey='stop')
if __name__=='__main__':verify(session())
