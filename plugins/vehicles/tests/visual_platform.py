"""Measure a masked tire rig against a moving, inclined plane with a decoy sensor."""
from pathlib import Path
import os,sys,math
from showcase import resolve,install,guestbuild as gb
from visual_rig import source,witness,dot
author="""
const a=ctx.input.assembly
const lock=(await call("project.inspect")).game.play.plugins
begin("Moving deck","Measure display clearance on an inclined moving surface.",
 {sun:[.1,.9,.4],sunStrength:1,clouds:0,fog:0,vegetation:0},
 {controls:{move:false,look:false},state:{rows:[],spec:ctx.input.spec},sdk:{version:1,preserveF32:true},plugins:lock},
 [3,2,4],[0,1,0],50)
const th=.102
const frame={rotation:[0,0,Math.sin(th/2),Math.cos(th/2)]}
const p=y=>[-Math.sin(th)*y,Math.cos(th)*y,0]
entity("chassis",p(1.03),{Transform:frame,Driver:{},Body:{...a.body,terrain:false},Extensions:{vehicles:a.components}})
shape("deck",p(0),{kind:"box",size:[12,.8,14],color:"#484b54"},
 {Transform:frame,Driver:{},Body:{kind:"kinematic",shape:{type:"box",halfExtents:[6,.4,7]},terrain:false}})
entity("ghost",p(.58),{Transform:frame,Body:{kind:"static",sensor:true,terrain:false,shape:{type:"box",halfExtents:[6,.03,7]}}})
return await assemble()
"""
game="""
function step(f){
 const t=f.tick,s=f.state,v=f.extension("vehicles"),b=f.actors.chassis,d=f.actors.deck
 const car=v.read("chassis","Vehicle"),ground=v.read("chassis","Ground")
 if(car.ready){
   const profiles=s.spec.map(spec=>vehicleTireProfile(spec))
   const poses=vehicleWheelSupports(f,car,b.translation,b.rotation,"chassis",{
       ground,profiles,layer:1,mask:car.mask,terrain:false})
   if(t===2||t%4===0)s.rows.push([t,d.translation,d.rotation,b.translation,b.rotation,poses])
 }
 const tilt=.102+.008*Math.sin(t*.054)
 return {state:s,actors:{deck:{translation:[0,.003*t,.001*t],
          rotation:[0,0,Math.sin(tilt/2),Math.cos(tilt/2)]}}}
}
return {step}
"""
def axes(q):
 x,y,z,w=q;s=2/sum(a*a for a in q)
 return [[1-s*(y*y+z*z),s*(x*y+z*w),s*(x*z-y*w)],
         [s*(x*y-z*w),1-s*(x*x+z*z),s*(y*z+x*w)],
         [s*(x*z+y*w),s*(y*z-x*w),1-s*(x*x+y*y)]]
def check(p):
 install(p)
 recipe=dict(preset="coupe",parts={name:dict(axis=[sign*.08,-.9968,0])for sign,name in
       [(-1,'frontLeft'),(1,'frontRight')]})
 car=resolve(p,recipe)
 assert car['ok'],car.get('issues')
 specs=[dict(radius=.365,halfWidth=.115,hub=dict(radius=.26,halfWidth=.185),
             tread=dict(count=n,reach=.3665,halfDepth=.0285,halfWidth=.1035))for n in (22,27,26,21)]
 shared=(Path(os.environ['ENGINE_HOME'])/'examples/programs/lib/scene.psy').read_text()
 args=dict(assembly=car,spec=specs,modules={},gameplay=source('support')+game)
 rev=p.call('script.run',input=args,source=shared+author,requestKey='deck')['result']['revision']
 live=p.call('run.start',revision=rev,seat=0,requestKey='start')['run']
 sample=p.call('run.step',run=live,ticks=48,expectedTick=0,requestKey='measure')
 assert sample['tick']==48,sample.get('failure')
 rows=p.call('play.inspect',run=live)['state']['rows']
 profile=p.call('run.profile',run=live)
 scene=next(r['scene']for r in profile['rows']if r['module']=='world')
 gaps=[]
 for row in rows:
  tick,deck,q,pos,orientation,poses=row
  n=axes(q)[1];threshold=dot(n,deck)+.4
  for i,pose in enumerate(poses):
   assert pose['support']=='deck'and not pose['atHitLimit']and pose['stop']==0,(tick,i,pose)
   norm=[dot(n,a)for a in axes(pose['rotation'])]
   r=witness(specs[i],norm)
   gaps.append(dot(n,pose['translation'])-threshold-r)
 assert len(gaps)==52 and scene['hits']==47*4,(len(gaps),scene)
 worst=max(map(abs,gaps))
 assert worst<.0003,worst
 dz=rows[-1][1][1]-rows[0][1][1]
 assert .13<dz<.16,dz
 return dict(pin=os.environ.get('PIN'),release=p.call('plugin.package.list')['lock']['vehicles']['sha256'],
   digest=sample['digest'],tested=len(gaps),minimum=min(gaps),maximum=max(gaps),verticalTravel=dz,
   profiles=specs,recipe=recipe,scene=scene,observations=rows)
if __name__=='__main__':
 with gb.sandbox()as p:r=check(p)
 if len(sys.argv)>1:gb.write(Path(sys.argv[1]),r)
 print(r['tested'],r['minimum'],r['maximum'],r['verticalTravel'])
