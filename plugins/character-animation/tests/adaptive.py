"""Measure accepted movement, marker error and heading over a real slope."""
from api import *
from math import sin,cos,tan,dist,atan2
from voyage import create,extension,body

def trial(p):
    incline=.17
    ramp=[-3,.23,-1]
    floor=lambda z:.23+.09/cos(incline)+(z+1)*tan(incline)
    at=[-3,floor(-2)+.507,-2]
    end=[-3,floor(0)+.502,0]
    marker=[1,.5,0]
    source=(ROOT/'gameplay/animation.psy').read_text()+"""
return {step(f) {
  const e=f.extension("character-animation")
  const actors={}
  let worst=f.state.worst||0
  let peak=f.state.peak||0
  for (const name of ["climb","pivot"]) {
    actors[name]=animate(f,name,{stepHeight:.18,followSupport:true},{})
    const w=e.read(name,"Warp")
    if (w.age>1) {
      const delta=Math.hypot(w.accepted[0],w.accepted[1],w.accepted[2])
      peak=Math.max(peak,delta)
      if(name==="pivot")worst=Math.max(worst,delta)
    }
  }
  return {actors,state:{worst,peak,tick:f.tick}}
}}
"""
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='terrain.configure',value=dict(form='flat',water='dry',turf='#607868')),
         dict(op='script.set',id='game',source=source),
         create('slope',ramp,Body=body('static',[1.28,.18,2.68]),
                Transform=dict(translation=ramp,rotation=[-sin(incline/2),0,0,cos(incline/2)]))]
    for name,first,last,heading in [('climb',at,end,[0,1]),('pivot',marker,marker,[1,0])]:
        ops.append(create(name,first,Body=dict(kind='kinematic',shape=dict(
            type='capsule',radius=.17,halfHeight=.33)),**extension(Warp=dict(
            point=last,heading=heading,window=[1,61,2,1],bounds=[3.2,2.,1.47,.012]))))
    p.rev=p.call('scene.patch',base=p.rev,ops=ops,requestKey='setup')['revision']
    run=p.call('run.start',revision=p.rev,requestKey='walk')['run']
    t=0;rows={}
    try:
        for n in [1,6,13,19,25,32,39,46,53,59,61,64,72]:
            r=p.call('run.step',run=run,expectedTick=t,ticks=n-t,requestKey='advance-'+str(n))
            t=r['tick'];assert t==n,r.get('error')
            item={}
            for name in ('climb','pivot'):
                actor=p.call('play.actors',run=run,id=name)['rows'][0]
                q=actor['rotation'];w=actor['extensions'][build.NAME]['Warp']
                item[name]=dict(at=actor['translation'],yaw=2*atan2(q[1],q[3]),warp=w,movement=actor.get('movement'))
            state=p.call('play.inspect',run=run)['state']
            rows[t]=dict(**item,state=state)
            print(n,item['climb']['at'],item['pivot']['yaw'],state['worst'],state['peak'])
        save(p,'adaptive',dict(rows=rows,target=end,angle=incline))
        support=[row['climb']['movement'] for n,row in rows.items() if 1<n<61]
        print('slope sample',support[2])
        assert all(move['grounded'] and move['support']=='slope' and (
              abs(move['normal'][2]+sin(incline))<.002) for move in support),support[0]
        assert dist(item['climb']['at'],end)<.012
        assert item['pivot']['yaw']>1.55 and state['worst']<.002
        assert state['peak']<.054 and not item['climb']['warp']['active']
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey='stop')

if __name__=='__main__':trial(session())
