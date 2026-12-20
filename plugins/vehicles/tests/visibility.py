"""Exercise the display mask, wheel detachment and per-tick scene-query counts."""
from pathlib import Path
import os,sys
root=Path(__file__).resolve().parents[1]
stock=root
sys.path.insert(0,str(stock/'tests/plugins'))
from showcase import with_libraries,resolve,install,guestbuild as gb
source="""
const play=(await call("project.inspect")).game.play
begin("Wheel support limits","Test an upstream visibility decision.",
 {sun:[.1,.9,.4],sunStrength:1,clouds:0,fog:0,vegetation:0},
 {controls:{move:false,look:false},state:{rows:[]},sdk:{version:1,preserveF32:true},plugins:play.plugins},
 [2,1,4],[0,1,0],50)
const a=ctx.input.assembly
entity("chassis",[0,.63,0],{Driver:{},Body:{...a.body,terrain:false},Extensions:{vehicles:a.components}})
shape("floor",[0,-.25,0],{kind:"box",size:[16,.5,16],color:"#69645c"},{Body:staticBox([16,.5,16])})
return await assemble()
"""
game="""
function step(f){
 const t=f.tick,s=f.state,v=f.extension("vehicles"),b=f.actors.chassis
 const car=v.read("chassis","Vehicle"),ground=v.read("chassis","Ground")
 const mask=t<3?0:t<5?5:t===5?8:15
 const profile=vehicleTireProfile({radius:.365,halfWidth:.11})
 const poses=vehicleWheelSupports(f,car,b.translation,b.rotation,"chassis",{
   selected:mask,ground,profile,terrain:false,layer:1,mask:t===10?0:car.mask})
 if(t===6)v.methods.detach("drop",{target:"chassis",id:ground.ids[0],wheel:true,owner:1})
 if(f.results.drop)s.released=f.results.drop.accepted
 s.rows.push({t,mask,active:ground.active,poses:poses.map(q=>q?q.support:null)})
 return {state:s}
}
return {step}
"""
def check(p):
 install(p)
 data=resolve(p,dict(preset='coupe'))
 code=(Path(os.environ['ENGINE_HOME'])/'examples/programs/lib/scene.psy').read_text()+source
 receipt=p.call('script.run',requestKey='project',source=code,input=dict(assembly=data,
   gameplay=(root/'examples/lib/vehicle-support.psy').read_text()+game,modules={}))['result']
 run=p.call('run.start',revision=receipt['revision'],seat=0,requestKey='start')['run']
 result=p.call('run.step',run=run,expectedTick=0,ticks=10,requestKey='show')
 assert result['tick']==10,result.get('failure')
 state=p.call('play.inspect',run=run)['state']
 report=p.call('run.profile',run=run)
 scene=next(m['scene']for m in report['rows']if m['module']=='world')
 assert state['released'],state['rows'][-3]
 counts=[]
 for r in state['rows']:
  t=r['t']
  assert r['active']&15==(15 if t<=6 else 14)
  expected=r['mask']&r['active'] if t<10 else 0
  found=sum(1<<i for i,x in enumerate(r['poses'])if x=='floor')
  assert found==expected,(r,expected)
  counts.append(bin(found).count("1"))
 assert sum(counts)==18,counts
 assert scene['hits']==sum(counts),scene
 return dict(pin=os.environ['PIN'],release=p.call('plugin.package.list')['lock']['vehicles']['sha256'],rows=state['rows'],casts=counts,scene=scene)
if __name__=='__main__':
 with gb.sandbox()as p:info=check(p)
 if len(sys.argv)>1:gb.write(Path(sys.argv[1]),info)
 print(info['casts'],info['scene'])
