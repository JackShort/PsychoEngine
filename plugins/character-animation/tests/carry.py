"""Two independent skinned actors grip a moving crate using the mounted-role API."""
from api import *
from author.bind import bind
from fixture import character
from voyage import create,panel,extension
from posture import human
from ensemble import setup

def measure(p,stop=0):
    p.rev=p.call('models.prepare',base=p.rev,requestKey='prepare',**character())['revision']
    profile=human()
    profile.update(jointWrites=True,clips={'3':'stride','7':'stride'},constraints={'handle':1})
    reader,_=bind(p,'body',profile,'west',feed=True,stage='afterIK')
    group=setup(True)[0]['components']['Ensemble']
    group.update(seconds=[1.08,1.08,0,0],offsets=[[-.72,0,0,0],[.72,0,0,2],[0]*4,[0]*4],
                 windows=[[12,80,4,5],[12,80,4,5],[0]*4,[0]*4])
    props=panel([.58,.36,.53],'#aa7654',translation=[0,.91,.1])
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='terrain.configure',value=dict(form='flat',water='dry',turf='#687a77')),
         create('duet',[0,0,0],**extension(Ensemble=group)),
         create('case',[0,0,0],Driver={},Visual=props),
         create('rig',[0,0,0],**extension(Rig=profile['rig']))]
    people=[]
    for name,d,side in [('west',-1,'L'),('east',1,'R')]:
        ops.append(create(name,[d*.72,0,0],Driver={},Visual=dict(kind='model',asset='body',clip='stride'),
            **extension(Role=dict(group='duet'),Posture=dict(rig='rig'),PoseInput=dict(reader,source=name))))
        people.append(dict(id=name,limb='palm'+side,point=[d*.29,1.09,.26],offset=[d*.72,0,0],
            sample=dict(actor=name,part=reader['part'],asset=reader['asset'],mesh=reader['mesh'],
                        node=reader['nodes'][profile['joints'].index('wrist.'+side)])))
    script=(ROOT/'gameplay/animation.psy').read_text()+'\nconst stop='+str(stop)+'\n'
    script+='const people='+json.dumps(people)+'\nconst profile='+json.dumps(profile)+'\n'+SCRIPT
    ops.append(dict(op='script.set',id='game',source=script))
    p.rev=p.call('scene.patch',base=p.rev,ops=ops,requestKey='scene')['revision']
    run=p.call('run.start',revision=p.rev,requestKey='start')['run']
    t=0
    try:
        r=p.call('run.step',run=run,expectedTick=0,ticks=100,requestKey='carry')
        t=r['tick']
        assert t==100,r.get('error')
        state=p.call('play.inspect',run=run)['state']
        save(p,'carry',state);print('carry',stop,state,flush=True)
        assert state['active']==0 and state['contacts']==0
        assert state['worst']<.015 and state['count']==(0 if stop==7 else 14 if stop==31 else 104)
        if not stop:assert state['events']==8
        else:assert state['mode']==4
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey='stop')


SCRIPT="""
return {step(f){
  const n=f.tick
  const lead=animationAgent(f,"west",profile)
  if(n===1)lead.synchronize("start","duet",1,false)
  if(n===2)lead.checked("start")
  if(stop&&n===stop)lead.synchronize("halt","duet",1,true)
  if(stop&&n===stop+1)lead.checked("halt")
  const yaw=.52*Math.sin(.041*n)
  const crate={translation:[.48*Math.sin(n*.032),.04*Math.sin(.076*n),n*.015],
               rotation:[0,Math.sin(yaw/2),0,Math.cos(yaw/2)]}
  const actors={case:crate}
  const owner=f.actors.case
  const drop=stop||76
  let active=0,contacts=0,worst=f.state.worst||0,count=f.state.count||0
  for(const role of people){
    const id=role.id
    const a=animationAgent(f,id,profile)
    const start="start"+id,end="end"+id
    if(drop>=13){
      if(n===13)a.reach(start,{id:"handle",limb:role.limb,target:{actor:"case",point:role.point},fadeTicks:6})
      if(n===14)a.checked(start)
      if(n===drop)a.release(end,"handle",6)
      if(n===drop+1)a.checked(end)
    }
    const home=rotatePoint(crate.rotation,role.offset).map((v,i)=>v+crate.translation[i])
    actors[id]=animate(f,id,profile,{translation:home,rotation:crate.rotation},{case:crate},a)
    if(a.read("Role").active)active++
    if(a.read("Posture").active)contacts++
    if(n>=25&&n<=drop){
      const wrist=f.extension("character-animation").methods.sampleBone(role.sample)
      if(!wrist.found||wrist.tick!==n-1)throw Error("Missing wrist")
      const m=wrist.current
      const tip=[0,1,2].map(i=>m[12+i]-.04*m[i+4]+.03*m[i+8])
      const target=rotatePoint(owner.rotation,role.point)
      const error=Math.hypot(...tip.map((v,i)=>v-owner.translation[i]-target[i]))
      worst=Math.max(worst,error)
      count++
    }
  }
  const sequence=f.extension("character-animation").read("duet","Ensemble")
  return {actors,state:{active,contacts,worst,count,events:sequence.events,mode:sequence.status}}
}}
"""

def verify(folder):
    for tick in (0,7,31):measure(session(Path(folder)/str(tick)),tick)

if __name__=='__main__':verify(sys.argv[1])
