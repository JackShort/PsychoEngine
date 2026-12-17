"""Check oriented support against exhaustive corners and chassis fit against source extrema."""
import json,math,os,random,sys
from pathlib import Path
package=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(package.parents[1]/'tools'))
import guestbuild as gb
def source(name):return (package/'examples/lib'/('vehicle-'+name+'.psy')).read_text()
def vector(rng):
 a=[rng.uniform(-1,1)for i in range(3)]
 n=math.hypot(*a)
 return [x/n for x in a]
def dot(a,b):return sum(x*y for x,y in zip(a,b))
def witness(spec,v):
 x,y,z=v;side=abs(x);radial=math.hypot(y,z)
 extent=spec['radius']*radial+spec['halfWidth']*side
 if 'hub'in spec:
  h=spec['hub']
  extent=max(extent,h['radius']*radial+h['halfWidth']*side)
 if 'tread'in spec:
  t=spec['tread']
  for j in range(t['count']):
   theta=2*math.pi*j/t['count'];c,s=math.cos(theta),math.sin(theta)
   # Enumerate both outer corners on both sides of each radial block.
   for tangent in (-t['halfDepth'],t['halfDepth']):
    for offset in (-t['halfWidth'],t['halfWidth']):
     pos=[offset,t['reach']*c-tangent*s,t['reach']*s+tangent*c]
     extent=max(extent,-dot(pos,v))
 return extent
def evaluate(p,code,data,key):
 return p.call('script.run',input=data,source=code,requestKey=key)['result']
def proof(p):
 seed=27723;rng=random.Random(seed)
 before=p.call('session.attach')['revision']
 normals=[[1,0,0],[-1,0,0],[0,1,0],[0,-1,0],[0,0,1],[0,0,-1]]+[vector(rng)for _ in range(46)]
 profiles=[dict(radius=.25,halfWidth=.042),
   dict(radius=.1,halfWidth=.06,hub=dict(radius=.08,halfWidth=.15))]
 for n in [3,4,5,9,12,22,27,42,61,87]:
  profiles.append(dict(radius=.365,halfWidth=.13,hub=dict(radius=.319,halfWidth=.207),
    tread=dict(count=n,reach=rng.uniform(.36,.42),halfWidth=rng.uniform(.08,.16),halfDepth=rng.uniform(.01,.06))))
 program=source('support')+'''
 return ctx.input.profiles.map(v=>{
   const profile=vehicleTireProfile(v)
   return {cast:profile.cast,rows:ctx.input.normals.map(n=>vehicleTireReach(profile,n))}
 })
 '''
 data=dict(profiles=profiles,normals=normals)
 a=evaluate(p,program,data,'support')
 b=evaluate(p,program,data,'repeat')
 assert a==b
 worst=0
 for i,s in enumerate(profiles):
  for j,n in enumerate(normals):
   e=witness(s,n)
   worst=max(worst,abs(a[i]['rows'][j]-e))
   assert a[i]['cast']>=e-1e-6
 assert worst<1e-6,worst
 body=dict(kind='dynamic',mass=1450,shape=dict(type='box',halfExtents=[.88,.3,1.9]))
 guards=[[x*.96,-.471,-2.21]for x in (-1,1)]+[[x*.93,-.437,2.166]for x in (-1,1)]
 points=[[i*.88,j*.30,k*1.9]for i in (-1,1)for j in (-1,1)for k in (-1,1)]+guards
 command=source('guard')+'\nreturn await vehicleGuardChassis(ctx.input.body,ctx.input.guards)'
 def guard(body,points,key):return evaluate(p,command,dict(body=body,guards=points),key)
 fit=guard(body,guards,'guard');reverse=guard(body,guards[::-1],'reverse')
 assert fit==reverse
 shape=fit['body']['shape']
 assert shape['type']=='convex'
 residual=max(abs(max(dot(q,n)for q in points)-max(dot(q,n)for q in shape['vertices']))for n in normals)
 assert residual<1e-5
 for i,x in enumerate(fit['body']['inertia']):
  d=body['shape']['halfExtents']
  assert abs(x-1450*(d[(i+1)%3]**2+d[(i+2)%3]**2)/3)<.001
 shifted=dict(body,centerOfMass=[.3,.1,.2],inertia=[55,66,77],inertiaOrientation=[.6,0,0,.8])
 moved=guard(shifted,guards,'shift')
 for k in ('centerOfMass','inertia','inertiaOrientation','mass'):assert moved['body'][k]==shifted[k]
 rejected=[]
 for key,src,obj,reason in [
  ('small',program,dict(profiles=[dict(radius=-1,halfWidth=.1)],normals=normals),'wheel.radius'),
  ('teeth',program,dict(profiles=[dict(radius=.3,halfWidth=.1,tread=dict(count=2))],normals=normals),'wheel.tread'),
  ('point',command,dict(body=body,guards=[[0,0]]),'guards[0]'),
  ('mass',command,dict(body=dict(body,mass=0),guards=guards),'body.mass'),
  ('shift-default',command,dict(body=dict(body,centerOfMass=[.1,0,0]),guards=guards),'displaced body'),
 ]:
  p.call('script.run',source=src,input=obj,requestKey=key,reject=reason)
  rejected.append(key)
 assert p.call('session.attach')['revision']==before
 return dict(pin=os.environ.get('PIN'),seed=seed,profiles=len(profiles),normals=len(normals),
  cases=len(profiles)*len(normals),errorMetres=worst,chassisErrorMetres=residual,fit=fit['report'],refusals=rejected)
if __name__=='__main__':
 with gb.sandbox()as session:report=proof(session)
 if len(sys.argv)>1:gb.write(Path(sys.argv[1]),report)
 print(json.dumps(report))
