"""Map a 16-joint character and monitor full/partial physical control."""
from math import sqrt,dist
from api import *
from voyage import extension,create,body
from author.bind import bind
from author.physics import cone_stops
from ensemble import rotate
from fixture import character
from posture import human

SCRIPT="""
function step(f) {
  const n=f.tick
  const g=animationAgent(f,'guide',profile)
  if(n===2)g.physical("arm",112,.82,5,[.23,.14,.06],[0,.67,0])
  if(n===3)g.checked("arm")
  if(n===12)g.physical("full",65535,1,5,[.06,.11,.08],[0,.2,0])
  if(n===13)g.checked("full")
  if(n===36)g.recover("rise",28)
  if(n===37)g.checked("rise")
  const puppet=g.read("Puppet")
  const guide=animate(f,'guide',profile,{})
  const pose=g.read("PoseInput")
  let maxJoint=0,peak=f.state.peak||{fraction:0,excess:0,tick:0}
  // The fixture has identity rest orientations. Inspect the committed body
  // orientations independently of the guest's diagnostic and visual clamps.
  let index=0
  for(const name of puppet.bodies) {
    const d=f.extension("character-animation").read(name,"Drive")
    maxJoint=Math.max(maxJoint,d.violation)
    if(index>0){
      const parent=puppet.bodies[profile.rig.bind[index][3]-1]
      const qa=f.actors[parent].rotation,qb=f.actors[name].rotation
      const dot=Math.abs(qa[0]*qb[0]+qa[1]*qb[1]+qa[2]*qb[2]+qa[3]*qb[3])
      const cos=Math.min(1,dot/(Math.hypot(...qa)*Math.hypot(...qb)))
      const angle=2*Math.atan2(Math.sqrt(Math.max(0,1-cos*cos)),cos)
      const limit=d.cone[0]
      const fraction=angle/limit
      if(fraction>peak.fraction)peak={name,parent,angle,limit,tick:n-1,fraction,excess:Math.max(0,angle-limit)}
    }
    index++
  }
  const applied=pose.finalTick>0
  const hip=applied?pose.finalPose[0]:[0,0,0]
  const q=f.actors.guide.rotation
  const t=f.actors.guide.translation
  const point=rotatePoint(q,hip).map((v,i)=>v+t[i])
  const original=f.state.last||point
  const delta=Math.hypot(...point.map((v,i)=>v-original[i]))
  const error=Math.hypot(...point.map((v,i)=>v-f.actors.link0.translation[i]))
  return {actors:{guide},state:{maxJoint,peak,delta,last:point,tick:n,
     hipError:error,controlled:pose.controlled,mode:puppet.mode,applied:pose.finalTick}}
}
return {step}
"""

def stage(p,up=True,blocked=False,stops=None):
    obj=character()
    # Two short, ordinary settle tracks for the face-up and face-down route.
    for name,sign in [('rollBack',1),('riseFront',-1)]:
        obj['settings']['animations'].append(dict(name=name,channels=[
            dict(node='spine',path='rotation',times=[0,.2,.47,1.06],
                 values=[[sign*x,0,0,sqrt(1-x*x)] for x in [.27,.19,.04,0.]])]))
    p.rev=p.call('models.prepare',base=p.rev,requestKey='rig',**obj)['revision']
    profile=human()
    read,meta=bind(p,'body',profile,'guide',feed=True,stage='afterIK')
    read['capture']=True
    profile.update(jointWrites=True,clips={'11':'rollBack','12':'riseFront'},recoveryOffset=[0,.9,0])
    source=(ROOT/'gameplay/animation.psy').read_text()+'\nconst profile='+json.dumps(profile)+'\n'+SCRIPT
    rig=profile['rig'];joint=[];actors=[]
    q=[(-1 if up else 1)*sqrt(.5),0,0,sqrt(.5)]
    center=[0,.265,.9 if up else -.9]
    keys=['link'+str(i) for i in range(16)]
    xyz=rig['bind']
    for i,name in enumerate(keys):
        point=xyz[i][:3]
        v=rotate(q,point)
        at=[a+b for a,b in zip(center,v)]
        drive=dict(puppet='guide',joint=i,point=point,followBase=True)
        if i:
            j=int(xyz[i][3])-1
            direct=i in (5,8,11,14)
            kind=dict(type='hinge',axisA=[1,0,0],axisB=[1,0,0]) if direct else dict(type='ball')
            local=[xyz[i][k]-xyz[j][k] for k in range(3)]
            joint.append(dict(a=keys[j],b=name,anchorA=local,kind=kind))
            drive.update(relativeTo=keys[j],cone=[.76 if direct else .46,380,13,14])
            if stops is not None:
                joint.extend(cone_stops(keys[j],name,drive['cone'][0],
                    anchorA=local,hingeB=kind.get('axisB'),**stops))

        radius={0:.185,1:.18,2:.12,3:.229}.get(i,.095)
        config=dict(kind='dynamic',mass=1.,canSleep=False,layer=2,mask=1,
                    shape=dict(type='sphere',radius=radius))
        actors.append(create(name,at,Body=config,Transform=dict(translation=at,rotation=q),
                      **extension(Drive=drive)))
    puppet=dict(count=16,root=0,bodies=keys,recoveryClips=[11,12])
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='game.set',field='play.physics',value=dict(joints=joint,iterations=22,substeps=3)),
         dict(op='terrain.configure',value=dict(form='flat',water='dry',turf='#647578')),
         dict(op='script.set',id='game',source=source),
         create('guide',center,Driver={},Transform=dict(translation=center,rotation=q),
                Visual=dict(kind='model',asset='body',clip='pause'),
                **extension(Rig=rig,PoseInput=read,Posture=dict(rig='guide'),Puppet=puppet)),*actors]
    if blocked:ops.append(create('beam',[0,1.16,0],Body=body('static',[2,.24,2],layer=1)))
    p.rev=p.call('scene.patch',base=p.rev,requestKey='setup',ops=ops)['revision']

def measure(p,up=True,blocked=False,check_cones=False):
    bind=human()['rig']['bind']
    run=p.call('run.start',revision=p.rev,requestKey='test')['run'];rows={};t=0
    try:
        for n in (3,7,9,13,17,19,27,35,36,37,38,44,56,63,64,65,69):
            r=p.call('run.step',run=run,expectedTick=t,ticks=n-t,requestKey='next-'+str(n))
            t=r['tick'];assert t==n,r.get('error')
            pose=p.call('play.actors',run=run,id='guide')['rows'][0]
            ext=pose['extensions'][build.NAME]
            state=p.call('play.inspect',run=run)['state']
            row=dict(puppet=ext['Puppet'],position=pose['translation'],clip=pose['clip'],state=state,
                     controlled=ext['PoseInput']['controlled'],solved=ext['PoseInput']['finalPose'][:16])
            q=ext['PoseInput']['finalOrientation']
            p0=row['solved'];deviation=[];over=[]
            for i in range(1,16):
                parent=int(bind[i][3])-1
                deviation.append(abs(dist(p0[i][:3],p0[parent][:3])-dist(bind[i][:3],bind[parent][:3])))
                from math import acos
                twist=2*acos(min(1,abs(sum(a*b for a,b in zip(q[i],q[parent])))))
                over.append(max(0,twist-(.76 if i in (5,8,11,14) else .46)))
            row['extension']=max(deviation);row['limit']=max(over)
            rows[n]=row
            print(n,row['controlled'],row['puppet']['mode'],row['clip'],
                  *(round(state[k],5) for k in ('hipError','delta','maxJoint')),flush=True)
        save(p,'physical-poses',rows)
        print('measured', max(row['limit'] for row in rows.values()),max(row['extension'] for row in rows.values()))
        assert max(row['limit'] for row in rows.values())<.001
        assert max(row['extension'] for row in rows.values())<.005
        if check_cones:
            peak=rows[69]['state']['peak']
            assert .05<peak['fraction']<=1.001,peak
            assert max(r['state']['maxJoint'] for r in rows.values())<.001
        assert rows[9]['controlled']==3 and rows[19]['controlled']==16
        assert max(rows[n]['state']['hipError'] for n in (19,27,35,36,37))<.001
        assert max(rows[n]['state']['delta'] for n in (36,37,38,63,64,65))<.035
        assert row['puppet']['owner']==int(blocked)
        if blocked:
            assert row['puppet']['blocked']==2 and row['controlled']==16
        else:
            assert row['puppet']['faceUp']==up and row['controlled']==0
            assert row['clip']==('rollBack' if up else 'riseFront')
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey='stop')

def trial(folder,up=True,blocked=False):
    p=session(folder);stage(p,up,blocked,stops={});measure(p,up,blocked,check_cones=True)

if __name__=='__main__':trial(sys.argv[1])
