// Start from Last-Bunker. Offset the site by whole storeys so the blast tears
// away from the inner lip of P. Leave the eye line and the eight neighbors fixed.
import {group,link,mesh,glow,pick,rnd,sin,cos,pi,light} from './studio.js'
const s=C.scene,cam=s.camera,pitch=9.7/3,drop=5*9.7+2.65-pitch
const key=(o,id,frame,v)=>{o[id]=v;o.keyframe_insert(id,{frame})}
const obj=n=>D.objects.get(n),collection=n=>D.collections.get(n)
s.frame_set(1)
const zone=collection('10  •  Blast radius'),columns=new Map()
const cell=(x,z)=>Math.round(x/6.4)+','+Math.round((z-1.518)/pitch)
for(let o of collection('08  •  Open cell blocks').objects)if(o.name.startsWith('Cell'))o.location.z-=drop
for(let o of zone.objects)if(o.name.startsWith('Chamber')&&!o.animation_data){
 o.location.z-=drop
 const [x,y,z]=o.location.toArray()
 if(Math.abs(x)<9&&Math.abs(z-1.518)<4)o.hide_render=true
 else columns.set(cell(x,z),o)
}
for(let o of zone.objects)if(o.name.startsWith('Chamber')&&o.animation_data){
 const [x,y,z]=o.location.toArray()
 if(columns.has(cell(x,z))){
  o.animation_data_clear();o.hide_render=true;continue
 }
 // Break up progressively from the lintel instead of shrinking whole boxes.
 const r=Math.hypot(x,z-1.518),start=49+Math.floor(r*.35)
 key(o,'scale',start+8,[.95,.93,.93])
 key(o,'hide_render',start+6,false);key(o,'hide_render',start+7,true)
 key(o,'location',start+7,[x*1.13,pick(-1.4,1.7),z-1.1-r*.08])
 key(o,'rotation_euler',start+7,[pick(-.31,.32),pick(-.25,.25),pick(-.23,.23)])
}
for(let o of collection('09  •  Suspended fragments').objects)if(o.name.startsWith('Spalled concrete')){
 o.location.z-=drop
 const [x,y,z]=o.location.toArray()
 if(Math.abs(x)<24&&Math.abs(z)<26)o.hide_render=true
}
const ease=t=>{t=Math.max(0,Math.min(1,t));return t*t*(3-2*t)}
for(let f=64;f<=142;f++){
 const d=ease((f-72)/70),a=ease((f-68)/38),b=ease((f-102)/40)
 key(cam.data,'shift_y',f,-.168*d-.0203*a)
 key(cam.data,'lens',f,22+15*ease((f-52)/84)-1.85*b)
}
const hot=obj('Fresh embers')
hot.animation_data_clear();hot.hide_render=true
const fire=obj('The last roof')
for(let [f,z] of [[49,1.45],[55,1.28],[64,.36],[75,-1.96],[88,-5.35],[97,-8.3]]){
 key(fire,'location',f,[(f-49)*.009,0,z])
}
const breach=obj('Breach')
for(let [f,w] of [[51,56000],[54,33000],[62,13200],[70,5900],[79,1800],[92,0],[108,0],[130,0]])key(breach.data,'energy',f,w)
const flash=light(zone,'Shearing concrete','POINT',[-.3,6.3,1.4],[1,.273,.085],0,2.9)
for(let [f,w] of [[48,0],[50,8500],[52,17900],[56,4400],[64,900],[75,0]])key(flash.data,'energy',f,w)
// Fractured slabs and incandescent chips shed from the upper edge. All
// streaks follow their own parabolic arcs, and cool before reaching the stem.
const chips=group('13  •  Fracture'),coals=glow('Cooling metal',[1,.103,.014],7)
const stone=D.materials.get('Scale'),wall=D.materials.get('Concrete • water streaks')
for(let i=0;i<285;i++){
 const c=i>96,big=i<36
 const x=pick(-14,12),z=pick(-3,7)+Math.max(0,-x*.45),y=pick(-1.8,4.52)
 const f=50+Math.floor(Math.abs(x)*.42+pick(0,c?15:6))
 const vx=pick(-3,2)+x*.21,vz=pick(-4,3),vy=pick(1,8)
 const w=big?pick(.6,2.45):c?pick(.023,.126):pick(.14,.77),h=pick(.29,.81)*w
 const o=mesh(chips,c?'Cinder trail':'Sheared slab',[[-w,-h,0],[w*.56,-h,-.19*h],[w,h,-.02],[.2*w,1.3*h,.26*h],[-.52*w,.43*h,h],[.42*w,-.22*h,-h]],
 [[0,1,4],[1,2,4],[2,3,4],[3,0,4],[1,0,5],[2,1,5],[3,2,5],[0,3,5]],c?coals:big?wall:stone)
 const end=f+Math.floor(pick(20,45))
 key(o,'hide_render',f-1,true);key(o,'hide_render',f,false)
 key(o,'hide_render',end,true);key(o,'hide_render',end-1,false)
 key(o,'rotation_euler',f,[y,x,z]);key(o,'rotation_euler',end,[y+pick(2,8),x+2,z-3])
 key(o,'scale',f,[1,1,1]);key(o,'scale',end-9,[.86,.86,.86]);key(o,'scale',end,[.01,.01,.01])
 for(let j=0;j<=48;j+=4){
  const t=j/18
  key(o,'location',f+j,[x+t*vx,y+vy*t,z+vz*t-4.905*t*t])
 }
}
s.frame_set(1);return {drop,rooms:columns.size}
