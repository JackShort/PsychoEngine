// Shift the light pools up to the bunks so the side bays still read at grazing angles.
// Far banks use shallow recesses to keep the whole painted stroke luminous.
import {pi} from './studio.js'
const s=C.scene,cam=s.camera
for(const o of D.collections.get('08  •  Open cell blocks').objects){
 if(!o.name.startsWith('Gallery bay'))continue
 const d=o.data,far=d.vertices.length===8*3*12||Array.from(d.vertices).some(v=>v.co[2]>2.25)
 for(const v of d.vertices){
  const [x,y,z]=v.co.toArray()
  if(y<-4.25)v.co=[x,y+(far?8.22:5.18),z]
  else if(!far&&Math.abs(x)>1.91&&Math.abs(x)<3&&y>=-2.68&&y<.68)v.co=[x,y+1.16,z]
 }
 d.update()
}
for(const name of ['Full power','Brownout','Failing circuit','Emergency reserve']){
 const m=D.materials.get(name),nt=m.node_tree
 // Repeat the falloff per floor in each three-storey instance.
 const mul=nt.nodes.get('Vector Math'),tex=nt.nodes.get('Texture Coordinate')
 const wrap=nt.nodes.new('ShaderNodeVectorMath');wrap.operation='WRAP'
 wrap.inputs[1].default_value=[5,5,9.7/6];wrap.inputs[2].default_value=[-5,-5,-9.7/6]
 nt.links.new(tex.outputs.get('Object'),wrap.inputs[0]);nt.links.new(wrap.outputs[0],mul.inputs[0])
 mul.inputs[1].default_value=[.243,0,.308]
 const bs=nt.nodes.get('Principled BSDF')
 bs.inputs.get('Emission Strength').default_value*=1.48
}
for(let [name,c] of [['Hydrocarbon grey',[.014,.038,.085]],['Lintel steel',[.002,.006,.015]],['Scale',[.016,.031,.056]],['Pour lines',[.012,.024,.045]],['Rim',[.023,.052,.095]]]){
 const b=D.materials.get(name).node_tree.nodes.get('Principled BSDF')
 b.inputs.get('Emission Color').default_value=[...c,1];b.inputs.get('Emission Strength').default_value=1
}
D.objects.get('The last roof').rotation_euler=[-pi/2,0,0]
const hot=D.objects.get('Fresh embers')
hot.rotation_euler=[-pi/2,0,0];hot.location=[0,.4,1.49]
const ease=x=>x*x*(3-2*x)
for(let frame=50;frame<=142;frame++){
 const t=(frame-49)/93,u=ease(t),y=19.985+54.87*t+2355*u**2.26
 cam.location=[-.24,y,1.518];cam.keyframe_insert('location',{frame})
}
s.frame_set(44);return {frame:s.frame_current}
