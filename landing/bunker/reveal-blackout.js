import {link,pick,pi,cos,sin} from './studio.js'
const s=C.scene,zone=D.collections.get('10  •  Blast radius')
const material=new Map(),plans=new Map()
function key(o,id,frame,val){o[id]=val;o.keyframe_insert(id,{frame})}
// The affected block loses power just as it breaks up.
for(const o of Array.from(zone.objects)){
 if(!o.animation_data)continue
 const old=o.data
 if(!plans.has(old.name)){
  let copy=old.copy()
  for(let slot of [4,5,6,7,8,9]){
   const source=old.materials[slot]
   if(!material.has(source.name)){
    let m=source.copy()
    m.name=source.name+' • Trip'
    let input=m.node_tree.nodes.get('Principled BSDF').inputs.get('Emission Strength')
    let power=input.default_value
    key(input,'default_value',50,power);key(input,'default_value',53,power*.18);key(input,'default_value',56,0)
    material.set(source.name,m)
   }
   copy.materials[slot]=material.get(source.name)
  }
  plans.set(old.name,copy)
 }
 o.data=plans.get(old.name)
}
const chunks=Array.from(D.collections.get('09  •  Suspended fragments').objects).filter(o=>o.name.startsWith('Rupture'))
for(let i=0;i<62;i++){
 const a=pick(0,pi*2),r=pick(.6,13),t=49+Math.round(r*.4),d=pick(6,22),size=pick(.08,.43)
 const rock=link(zone,'Concrete spray',chunks[i%chunks.length].data)
 key(rock,'scale',t-1,[0,0,0]);key(rock,'scale',t,[size,size,size]);key(rock,'scale',t+25,[size*.32,size*.32,size*.32]);key(rock,'scale',t+46,[0,0,0])
 key(rock,'location',t,[r*cos(a),3,1.5+r*sin(a)])
 key(rock,'location',t+18,[(r+d)*cos(a),pick(-6,14),1.5+(r+d)*sin(a)-2])
 key(rock,'location',t+46,[(r+2*d)*cos(a),pick(-10,22),1.5+(r+2*d)*sin(a)-22])
 key(rock,'rotation_euler',t,[a,r,a])
 key(rock,'rotation_euler',t+46,[a+pick(-8,8),r+7,a+4])
}
s.frame_set(1);return {blocks:plans.size}
