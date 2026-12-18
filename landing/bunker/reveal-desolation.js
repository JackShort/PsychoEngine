import {group,cord,cyl,box,pick,rnd,aim,sin,pi} from './studio.js'
const pitch=9.7/3,s=C.scene,light=D.objects.get('Threshold wash'),mat=n=>D.materials.get(n)
light.location=[-.1,7.98,2.71]
light.data.size=.89;light.data.energy=17
aim(light,[-.29,6.33,1.42])
// A few torn runs of service cable and bolted risers break up the flat piers.
const rack=group('12  •  Service runs'),steel=mat('Steel • scale'),rubber=mat('Pitch')
const key=(o,id,f,value)=>{o[id]=value;o.keyframe_insert(id,{frame:f})}
function loose(o,delay){
 let start=50+delay
 key(o,'location',start,o.location.toArray())
 let [x,y,z]=o.location.toArray()
 key(o,'location',start+17,[x*1.17,y-5,z-9])
 key(o,'rotation_euler',start,o.rotation_euler.toArray())
 key(o,'rotation_euler',start+17,[.86,pick(-.9,1.3),.5])
 key(o,'hide_render',start+13,false);key(o,'hide_render',start+14,true)
}
for(let x of [-9.6,-3.2,3.2,9.6]){
 const delay=Math.round(Math.abs(x)*.28)
 for(let j=0;j<2;j++){
  let X=x+j*.14-.072,r=j?.034:.057
  loose(cyl(rack,'Riser section',[X,4.649,-7.9],[X,4.649,11.13],r,j?steel:rubber,0,null,12),delay)
  for(let i=-2;i<4;i++){
   const z=i*pitch+.11
   loose(cyl(rack,'Ring',[X,4.649,z],[X,4.649,z+.084],r+.015,steel,0,null,12),delay)
  }
 }
 for(let i=-2;i<=2;i++){
  const z=i*pitch+2.48
  loose(box(rack,'Switch cover',[x+.19,4.66,z-.54],[.277,.148,.37],steel,.015),delay)
  if(rnd()<.38)continue
  const side=rnd()<.5?-1:1,w=pick(1.2,2.28),depth=pick(.32,1.92)
  for(let j=0;j<(i%2===0?2:1);j++){
   const p=[]
   for(let n=0;n<=27;n++){
    const t=n/27
    p.push([x+side*w*t,4.72+sin(t*pi)*.25,z+.38+.064*j-depth*(1-.27*j)*4*t*(1-t)-.09*t])
   }
   loose(cord(rack,'Loose feeder',p,j?.014:.024,rubber),delay)
  }
 }
}
// Ease into the distant exposure to avoid a bright band around the opening.
for(let m of D.materials)if(m.name.startsWith('Old limestone')){
 const value=m.node_tree.nodes.get('Principled BSDF').inputs.get('Emission Strength')
 const final=value.default_value
 key(value,'default_value',75,final*.057);key(value,'default_value',89,final*.26)
 key(value,'default_value',119,final*.94)
}
const concrete=mat('Concrete • water streaks'),p=concrete.node_tree.nodes.get('Principled BSDF')
p.inputs.get('Emission Color').default_value=[.072,.067,.055,1]
const value=p.inputs.get('Emission Strength')
key(value,'default_value',64,0);key(value,'default_value',88,.31);key(value,'default_value',119,1)
s.frame_set(40)
return {service:rack.objects.length}
