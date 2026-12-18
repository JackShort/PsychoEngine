import {group,link,cord,patina,glow,light,cyl,pi,cos,sin,pick} from './studio.js'
// A cosmetic animated curve. Arc-length parameterisation keeps the ember on the tip
// on any seek. Scrub frames 1–121 in either direction, independent of prior frames.
const c=group('07 • Scroll track')
let braid=patina('Black cord',[[.012,.01,.007],[.056,.039,.017],[.19,.124,.071]],94,.001,.71)
let yarn=D.materials.get('Faded foil'),ember=glow('Coal • core',[1,.188,.013],28),spark=glow('Coal • sparks',[1,.32,.034],13)
let controls=[[.44,-.153,.218],[.343,-.293,.176],[.372,-.456,.054],[.533,-.542,.016],[.847,-.497,.016],[.934,-.621,.016],[.745,-.784,.016],[.297,-.783,.016],[-.076,-.633,.016],[-.449,-.669,.016],[-.818,-.822,.016],[-1.13,-.733,.016],[-1.354,-.456,.016]]
let curve=[],lengths=[],length=0
for(let i=0;i<controls.length-1;i++){
 let a=controls[Math.max(0,i-1)],b=controls[i],d=controls[i+1],e=controls[Math.min(i+2,controls.length-1)]
 for(let j=0;j<40;j++){
  let t=j/40,p=b.map((v,k)=>.5*(2*v+(-a[k]+d[k])*t+(2*a[k]-5*v+4*d[k]-e[k])*t*t+(-a[k]+3*v-3*d[k]+e[k])*t*t*t))
  p[2]=Math.max(.016,p[2]);if(curve.length)length+=Vector(p).sub(Vector(curve.at(-1))).length
  curve.push(p);lengths.push(length)
 }
}
let path=[],j=1,N=1440
for(let i=0;i<=N;i++){
 let l=length*i/N;while(j<lengths.length-1&&lengths[j]<l)j++
 let t=(l-lengths[j-1])/(lengths[j]-lengths[j-1])
 path.push(curve[j].map((k,a)=>k*t+(1-t)*curve[j-1][a]))
}
const core=cord(c,'Fuse • length',path,.0138,braid)
let cords=[core]
for(let h=0;h<3;h++){
 let sub=path.map((p,i)=>{
  let t=Vector(path[Math.min(N,i+1)]).sub(Vector(path[Math.max(0,i-1)])).normalized(),v=t.cross(Vector([0,0,1])).normalized(),u=v.cross(t)
  let a=i/N*2*pi*105+h*2*pi/3
  return Vector(p).add(v.mul(.011*cos(a))).add(u.mul(.011*sin(a))).toArray()
 })
 cords.push(cord(c,'Twist',sub,h===0?.0024:.0046,h===0?yarn:braid))
}
const tip=link(c,'Ember • scroll',null)
cyl(c,'Ember',[0,0,-.012],[0,0,.016],.021,ember,.012,tip,20)
light(c,'Ember bounce','POINT',[0,0,.042],[1,.18,.028],3.2,.041,tip)
for(let h=0;h<24;h++){
 let a=pick(0,pi*2),r=pick(.018,.135),d=pick(.008,.042),z=pick(.009,.128)
 let p=[cos(a)*r,sin(a)*r,z],q=[cos(a)*(r+d),sin(a)*(r+d),z+d*.6]
 cyl(c,'Fleck',p,q,pick(.00055,.00185),spark,0,tip,5)
}
for(let frame=1;frame<=121;frame++){
 let idx=N-12*(frame-1)
 for(let o of cords){
  o.data.bevel_factor_end=idx/N;o.data.keyframe_insert('bevel_factor_end',{frame})
 }
 tip.location=path[idx];tip.keyframe_insert('location',{frame})
 tip.rotation_euler[2]=frame*.41;tip.keyframe_insert('rotation_euler',{frame})
}
C.scene.frame_set(1)
return {length,points:path.length}
