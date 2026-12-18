// Flashover.blend. Switch only the focal room to a broken copy. The neighboring
// instances keep their original beacon and their seven intact paper rolls.
import {group,link,mesh,box,glow,surface,pick,pi,cos,sin} from './studio.js'
const scene=C.scene,h=D.objects.get('Chamber zero'),b=D.objects.get('Bundle')
scene.frame_set(1)
const stage=group('15 • Rupture')
const room=D.collections.new('Broken chamber')
for(const c of h.instance_collection.children){
 if(c.name!=='03 • Red bundle'&&c.name!=='04 • Beacon')room.children.link(c)
}
const broken=link(stage,'Chamber after ignition',null,h.location.toArray())
broken.instance_type='COLLECTION'
broken.instance_collection=room
const key=(o,id,frame,value)=>{o[id]=value;o.keyframe_insert(id,{frame})}
const visible=(o)=>{
 for(const [f,off] of [[3,true],[4,false],[108,false],[109,true]])key(o,'hide_render',f,off)
}
visible(broken)
key(h,'hide_render',3,false);key(h,'hide_render',4,true);key(h,'hide_render',108,true)
const mat=n=>D.materials.get(n)
const red=mat('Red wax paper'),cap=mat('Rolled ends'),band=mat('Blackened binding')
const char=surface('Split core',[.033,.009,.004],.96)
const glass=glow('Fractured ruby',[1,.012,.001],1.15)
const origin=[.735,-1.645,.218],yaw=b.rotation_euler.z
const turn=([x,y,z])=>[x*cos(yaw)-y*sin(yaw),x*sin(yaw)+y*cos(yaw),z]
function throwPiece(o,start,v,spin,floor){
 visible(o)
 const from=turn(start),drift=turn(v)
 const end=pick(.88,1.1)
 for(const [f,t] of [[4,.018],[6,.29],[9,.73],[13,1],[86,1],[95,1.66],[103,2.25],[108,2.65]]){
   const a=t*end
   const p=origin.map((x,i)=>x+from[i]+a*drift[i])
   p[2]=Math.max(floor,p[2]-.19*a*a)
   key(o,'location',f,p)
   key(o,'rotation_euler',f,[spin[0]*a,spin[1]*a,yaw+spin[2]*a])
 }
}
const spin=k=>[pick(-k,k),pick(-k,k),pick(-k,k)]
// Match the torn boundaries on both sides of each cut. Retain the original
// red end caps, with darker, splintered faces where each roll breaks.
for(let i=0;i<7;i++){
 const angle=pi*i/3,x=i===6?0:.156*cos(angle),z=i===6?0:.156*sin(angle)
 const cy=D.objects.get('Paper roll '+i).location.y
 const N=24
 const rings=[-.403,pick(-.272,-.165),pick(-.084,.07),pick(.156,.276),.403].map((y,k)=>
   Array.from({length:N},(_,j)=>{
     const a=j*pi*2/N,r=k===0||k===4?.077:.077*pick(.87,1.06)
     return [r*cos(a),y+(k===0||k===4?0:pick(-.039,.039)),r*sin(a)]
   }))
 for(let k=0;k<4;k++){
   const y=(rings[k][0][1]+rings[k+1][0][1])*.5
   const vs=rings.slice(k,k+2).flat().map(([x,y0,z])=>[x,y0-y,z])
   const fs=[]
   vs.push([0,rings[k][0][1]-y,0],[0,rings[k+1][0][1]-y,0])
   for(let j=0;j<N;j++){
     const l=(j+1)%N
     fs.push([j,j+N,l+N,l],[j,l,2*N],[j+N,2*N+1,l+N])
   }
   const o=mesh(stage,'Torn roll',vs,fs,red)
   o.data.materials.append(char);o.data.materials.append(cap)
   for(let j=0;j<N;j++){
      o.data.polygons[3*j].use_smooth=true
      o.data.polygons[3*j+1].material_index=k===0?2:1
      o.data.polygons[3*j+2].material_index=k===3?2:1
   }
   const outward=pick(.83,2.68),up=pick(.26,.85)+z*2.4
   throwPiece(o,[x,cy+y,z],[x*outward+pick(-.23,.19),y*pick(.71,2.14),up],spin(2.65),.092)
 }
}
// Split bands, curled red paper and scattered slivers from the lamp.
for(let i=0;i<104;i++){
 const strap=i<10,lens=i>=88,a=pick(0,2*pi),r=strap?.235:pick(.06,.23)
 const w=strap?.05:pick(.008,.031),length=strap?pick(.17,.27):pick(.026,.135)
 const vs=[],fs=[],curl=pick(-1.6,1.6)
 for(let j=0;j<=6;j++){
   const t=j/6-.5
   for(const side of [-1,1]){
     vs.push([t*length,side*w*pick(.52,1),length*(curl*t*t+pick(-.045,.045))])
   }
   if(j)fs.push([2*j-2,2*j-1,2*j+1,2*j])
 }
 const o=mesh(stage,strap?'Loose binding':lens?'Lamp chip':'Torn wrapper',vs,fs,strap?band:lens?glass:red)
 const p=lens?[.055*cos(a),.055*sin(a),.34]:[r*cos(a),strap?(i%2?.225:-.225):pick(-.38,.38),r*sin(a)]
 const speed=pick(.38,1.48)
 throwPiece(o,p,[cos(a)*speed,sin(a)*speed,pick(.25,lens?1.68:1.37)],spin(5.7),.054)
}
for(let i=0;i<7;i++){
 const o=box(stage,'Cracked lamp housing',[0,0,0],[.086,.064,.023],i%2?mat('Steel • scale'):band,.003)
 throwPiece(o,[.05*(i%3-1),.06*(Math.floor(i/3)-1),.231],[pick(-.66,.54),pick(-.74,.77),pick(.49,1.18)],spin(3.6),.05)
}
scene.frame_set(12)
return {count:stage.objects.length,original:h.hide_render,broken:!broken.hide_render}
