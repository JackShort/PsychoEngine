import {geometry} from './reveal-geometry.js'
// Replace the gallery proxies in Through-the-Door with repeating pressure-door bunkers.
import {group,link,surface,glow,pick,rnd} from './studio.js'
const scene=C.scene,ob=n=>D.objects.get(n),mat=n=>D.materials.get(n),pitch=9.7/3
scene.frame_set(1)
const hero=ob('Chamber zero'),camp=D.collections.get('08  •  Open cell blocks'),zone=D.collections.get('10  •  Blast radius'),row=group('11  •  Adjacent shelters')
const key=(o,id,frame,val)=>{o[id]=val;o.keyframe_insert(id,{frame})}
const sky=scene.world.node_tree.nodes.get('Background')
sky.inputs[0].default_value=[.175,.175,.162,1]
const sun=ob('Daybreak').data
sun.color=[1,.967,.895];sun.energy=.88
D.lights.get('Threshold wash').color=[.9,.92,.83]
D.lights.get('Threshold wash').energy=32
for(let name of ['Concrete • water streaks','Aggregate • damp']){
 const nt=mat(name).node_tree,base=nt.nodes.get('Principled BSDF').inputs.get('Base Color')
 const tone=nt.nodes.new('ShaderNodeHueSaturation')
 tone.inputs.get('Saturation').default_value=.26
 nt.links.new(base.links[0].from_socket,tone.inputs.get('Color'));nt.links.new(tone.outputs[0],base)
}
for(let [name,p] of [['Scale',.025],['Pour lines',.036],['Rim',.052]]){
 const b=mat(name).node_tree.nodes.get('Principled BSDF')
 b.inputs.get('Emission Color').default_value=[p,p*.966,p*.902,1]
}
function paint(name,rgb,strength){
 const m=glow(name,rgb,strength)
 const bs=m.node_tree.nodes.get('Principled BSDF')
 bs.inputs.get('Roughness').default_value=.92
 m.cycles.emission_sampling='NONE'
 return m
}
const colors=[mat('Concrete • water streaks'),mat('Steel • scale'),mat('Flaking olive enamel'),mat('In silhouette'),
 paint('Faded tube',[.68,.715,.64],1.05),paint('Kiln red',[1,.018,.006],3.6),mat('Aggregate • damp'),
 paint('Inner recess',[.052,.056,.05],.7),paint('Dead recess',[.009,.01,.009],.12),mat('Pitch'),
 paint('Dying alarm',[.52,.009,.003],1.25),paint('Spent bulb',[.11,.016,.012],.45)]
for(let power of [.043,.074,.118,.164]){
 const m=paint('Old limestone',[.097,.095,.084],power/.097)
 const nt=m.node_tree,bs=nt.nodes.get('Principled BSDF')
 const noise=nt.nodes.new('ShaderNodeTexNoise'),r=nt.nodes.new('ShaderNodeValToRGB')
 noise.inputs.get('Scale').default_value=.064;noise.inputs.get('Detail').default_value=5
 nt.links.new(nt.nodes.new('ShaderNodeNewGeometry').outputs.get('Position'),noise.inputs[0])
 const e=r.color_ramp.elements
 e[0].position=.22;e[0].color=[.021,.022,.02,1];e[1].position=.73;e[1].color=[.19,.185,.164,1]
 nt.links.new(noise.outputs.get('Fac'),r.inputs[0]);nt.links.new(r.outputs[0],bs.inputs.get('Emission Color'))
 colors.push(m)
}
const {v,block,person,output}=geometry(colors)

function facade(tier,detail,wall,alarm){
 const first=v.length
 const X=-.24
 for(let [a,b] of [[-3.18,-1.03],[.55,3.18]])block((a+b)/2,4.36,-1.56,b-a,.35,3.17,wall)
 block(X,4.36,.76,1.58,.35,.85,wall)
 block(0,4.45,-1.617,6.38,.92,.128,detail?6:1)
 for(let x of [-1.082,.602])block(x,4.552,-1.518,.13,.15,2.33,1)
 block(X,4.552,.767,1.84,.15,.14,1)
 block(X,4.59,1.002,.48,.13,.2,9)
 block(X,4.67,1.047,.32,.08,.109,alarm)
 const k=v.length
 block(-.97,detail?3.215:4.277,-1.478,.108,detail?1.47:.45,2.198,2)
 for(let j=k;j<v.length;j++)v[j][0]+=(3.96-v[j][1])*.142
 if(detail){
  block(0,-.05,-1.615,6.39,9.14,.1,6)
  block(0,-.05,1.443,6.39,9.14,.15,0)
  block(0,-4.55,-1.5,6.36,.28,3.01,7)
  for(let side of [-1,1]){
   block(3.066*side,.02,-1.5,.178,9.24,3,0)
   block(side*2.37,.12,-1.04,1.01,3.52,.15,9)
   block(side*2.37,.12,.11,1.01,3.52,.15,9)
   block(side*2.39,3.11,-1.51,1.05,1.13,.74,2)
   block(X+side*.755,4.1,-1.515,.041,.48,2.257,9)
  }
  for(let y of [3.27,.31,-2.41]){
   block(0,y,1.05,1.04,.53,.098,alarm===11?7:4)
   block(0,y-.43,1.13,5.89,.14,.32,0)
  }
  block(X,4.39,-1.477,1.681,.354,.057,1)
  block(.53,-2.36,-1.498,.49,.53,.328,9)
  block(.53,-2.36,-1.163,.119,.121,.113,alarm)
 }else{
  block(X,3.957,-1.49,1.67,.12,2.33,alarm===11?8:7)
  block(X,4.129,.532,.66,.136,.067,alarm===11?8:4)
 }
 for(let j=first;j<v.length;j++)v[j][2]+=tier*pitch
}
const far=[],near=[],wreck=[]
for(let i=0;i<16;i++){
 let wall=12+Math.floor(pick(0,4))
 for(let j=-1;j<=1;j++)facade(j,false,wall,rnd()<.53?5:rnd()<.8?10:11)
 const o=output(camp,'Shelter stack');o.hide_render=true;far.push(o.data)
}
for(let alarm of [5,10,11]){
 facade(0,true,0,alarm)
 const o=output(camp,'Deep shelter');o.hide_render=true;near.push(o.data)
 const d=o.data.copy()
 for(const slot of [4,5,10,11]){
  const m=d.materials[slot].copy();d.materials[slot]=m
  const e=m.node_tree.nodes.get('Principled BSDF').inputs.get('Emission Strength')
  key(e,'default_value',50,e.default_value);key(e,'default_value',54,0)
 }
 wreck.push(d)
}
for(let o of camp.objects)if(o.name.startsWith('Cell')&&!o.hide_render)o.data=far[Math.floor(pick(0,16))]
let copies=0,shadows=0
for(let o of Array.from(zone.objects)){
 if(!o.name.startsWith('Chamber'))continue
 const [x,y,z]=o.location.toArray(),dz=z-1.518,local=!!o.animation_data
 const index=rnd()<.52?0:rnd()<.8?1:2
 o.data=(local?wreck:near)[index]
 if(!local||Math.abs(x)>6.41||Math.abs(dz)>pitch+.01)continue
 // Match all surfaces, practicals and dressing until the shock front reaches this bay.
 const duplicate=link(row,'Neighbouring bunker',null,[x,-1.8,dz])
 duplicate.instance_type='COLLECTION';duplicate.instance_collection=hero.instance_collection
 const start=49+Math.floor(Math.hypot(x,dz)*.35)
 key(duplicate,'hide_render',start-1,false);key(duplicate,'hide_render',start,true)
 key(o,'hide_render',start-1,true);key(o,'hide_render',start,false)
 copies++
 if((x>6&&Math.abs(dz)<.1)||(x< -6&&dz>3)){
  person(-.16,3.71,x>0?.91:-.57,x>0?0:2)
  const shade=output(row,'Presence')
  shade.location=[x,0,z];key(shade,'hide_render',start-1,false);key(shade,'hide_render',start,true)
  shadows++
 }
}
scene.frame_set(40);C.view_layer.update()
return {copies,shadows}
