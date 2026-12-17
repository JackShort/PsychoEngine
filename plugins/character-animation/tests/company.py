"""Sixteen live authored skeletons, faces, searches and concurrent reaches."""
from api import *
from voyage import create,extension,audio_cues
from author.bind import bind,key
from author.database import database,intent
from posture import human
import fixture,dialogue

SCRIPT="""
return {step(f){
  const actors={}
  const n=f.tick
  const e=f.extension("character-animation")
  if(n===1)f.sound("welcome",{instance:"narrator",bus:"dialogue"})
  let contacts=0,spoken=0,queries=0
  for(let i=0;i<16;i++) {
    const id="actor"+i
    const a=animationAgent(f,id,profile)
    const name="hold"+id
    if(n===1)a.reach(name,{id:"rail",limb:"palmL",weight:1,fadeTicks:3,
      target:{local:true,point:[.39,1.235,.46]}})
    if(n===2)a.checked(name)
    const feed=animationPresentation(f,id)
    actors[id]=animate(f,id,profile,{},null,feed)
    if(n>1){
      const body=feed.read("Posture"),voice=feed.read("Dialogue"),clock=feed.read("Mover")
      if(body.active===7)contacts++
      if(voice.active&&voice.sourceTick===n-1)spoken++
      if(clock.sourceTick===n-1&&clock.state[0][0])queries++
    }
  }
  return {actors,state:{tick:n,contacts,spoken,queries}}
}}
"""

def stage(p):
    p.rev=fixture.prepare(p,p.rev)
    rig=human()
    clips=[dict(name=name,action=1 if name=='pause' else 2,style=1) for name,*_ in fixture.CYCLES]
    bank,_=database(p,'body',p.rev,clips,['ankle.L','ankle.R','wrist.L','wrist.R'],
                     ['ankle.L','ankle.R'],fallback='pause')
    track=dialogue.prepare(p)
    profile=dict(**rig,components=['Posture','PoseInput','Mover','Dialogue'],clips=bank['clips'],constraints=dict(rail=1),jointWrites=True,controlFeet=True,
                 attention=[dict(node='head',y=1.62,weight=.58,limit=.55)],face=fixture.profile([])['morphs'])
    reader,_=bind(p,'courier',rig,'actor0',feed=True,stage='beforeIK',weights={'head':0})
    reader['capture']=True
    src=(ROOT/'gameplay/animation.psy').read_text()+'\nconst profile='+json.dumps(profile)+'\n'+SCRIPT
    ops=[audio_cues(),dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='terrain.configure',value=dict(form='flat',water='dry',turf='#557872')),
         dict(op='script.set',id='game',source=src),
         create('rig',[0,0,0],**extension(Rig=rig['rig']))]
    for node in bank['entities']+track['entities']:
        ops.append(create(node['id'],[0,0,0],**extension(**node['components'])))
    for i in range(16):
        name='actor'+str(i)
        ops.append(create(name,[(i%4-1.5)*1.7,0,-(i//4)*1.6],Driver={},
              Visual=dict(kind='model',asset='courier',clip='pause'),
              **extension(PoseInput=dict(reader,source=name),Posture=dict(rig='rig',plantMask=3),
                Dialogue=dict(line='welcome',requested=i%3+1,instance=key('narrator')),
                Mover=dict(library=bank['id'],input=intent(action=1,pages=1,cadence=4)),
                MotionDetails={})))
    for i in range(0,len(ops),61):
        p.rev=p.call('scene.patch',base=p.rev,requestKey='company-'+str(i),ops=ops[i:i+61])['revision']

def trial(p):
    run=p.call('run.start',revision=p.rev,requestKey='lead')['run']
    tick=0;frames={}
    try:
        for n in (1,2,8,17,24):
            update=p.call('run.step',run=run,expectedTick=tick,ticks=n-tick,requestKey='next-'+str(n))
            tick=update['tick'];assert tick==n,update.get('error')
            frame=p.call('play.inspect',run=run)
            state=frame['state'];controls=frame['jointControls']
            assert controls['count']==240 and controls['placements']==16
            if n>=8:assert all(state[k]==16 for k in ('spoken','contacts','queries')),state
            frames[n]=dict(state=state,writes=controls['count'],placements=controls['placements'],
                           digest=update['digest'],calls=update.get('script'))
            print('16 full',n,state,controls['count'])
        save(p,'company',frames)
    finally:p.call('run.stop',run=run,expectedTick=tick,requestKey='stop')

if __name__=='__main__':p=session();stage(p);trial(p)
