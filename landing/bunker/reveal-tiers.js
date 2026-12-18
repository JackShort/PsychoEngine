import {geometry} from './reveal-geometry.js'
import {group,link,surface,glow,pi,pick,rnd} from './studio.js'
const camp=D.collections.get('08  •  Open cell blocks'),ash=D.collections.get('09  •  Suspended fragments')
const close=group('10  •  Blast radius'),pitch=9.7/3
// A pool of fluorescent light on the rear plaster, vignetted toward the floor.
function wash(name,power){
 const m=surface(name,[.021,.054,.112],.94),nt=m.node_tree
 const bs=nt.nodes.get('Principled BSDF'),add=t=>nt.nodes.new('ShaderNode'+t)
 const uv=add('TexCoord').outputs.get('Object'),scale=add('VectorMath'),dist=add('VectorMath')
 scale.operation='MULTIPLY';scale.inputs[1].default_value=[.28,0,.37]
 dist.operation='DISTANCE';dist.inputs[1].default_value=[.08,0,.34]
 nt.links.new(uv,scale.inputs[0]);nt.links.new(scale.outputs[0],dist.inputs[0])
 const ramp=add('ValToRGB'),e=ramp.color_ramp.elements
 e[0].color=[.29,.59,1,1];e[1].color=[.013,.041,.128,1]
 e[1].position=1
 nt.links.new(dist.outputs.get('Value'),ramp.inputs[0]);nt.links.new(ramp.outputs[0],bs.inputs.get('Emission Color'))
 bs.inputs.get('Emission Strength').default_value=power
 m.cycles.emission_sampling='NONE'
 return m
}
const colors=[surface('Hydrocarbon grey',[.024,.043,.062],.92),surface('Lintel steel',[.007,.015,.029],.85),
 surface('Sleeping mat',[.049,.075,.111]),surface('In silhouette',[.0013,.0023,.005],1),
 glow('Mercury tube',[.34,.66,1],2.3),D.materials.get('Indicator'),wash('Full power',1.34),
 wash('Brownout',.48),wash('Failing circuit',.16),wash('Emergency reserve',.045)]
colors[3].node_tree.nodes.get('Principled BSDF').inputs.get('Specular IOR Level').default_value=0
colors[4].cycles.emission_sampling='NONE'
const {v,block,person,output}=geometry(colors)
function room(power,pose,detail,tier=0){
 const first=v.length
 block(0,-4.37,-1.52,6.38,.18,3.06,power)
 block(0,.12,-1.625,6.4,9.11,.153,0)
 block(0,.12,1.488,6.4,9.11,.119,0)
 block(0,4.633,-1.53,6.4,.16,.134,1)
 for(let s of [-1,1]){
  block(3.122*s,.12,-1.5,.15,9.05,3.045,0)
  block(3.044*s,4.62,-1.51,.148,.18,3,1)
  block(s*2.448,-1,-.99,1.01,3.3,.135,1)
  block(s*2.448,-1,-.855,.98,3.22,.1,2)
  if(detail){
   for(let k of [1.97,2.92])for(let y of [-2.61,.61])block(s*k,y,-1.51,.056,.056,2.28,1)
   block(s*2.448,-1,.28,1.01,3.3,.119,1)
   block(s*2.448,-1,.399,.98,3.22,.082,2)
   block(2.873*s,.15,1.217,.12,8.89,.13,1)
   block(s*2.46,2.25,-1.479,.82,1.21,.568,1)
   block(s*2.46,2.25,-.916,.87,1.24,.075,2)
   block(s*1.71,-4.198,-1.52,.045,.09,3,1)
  }
 }
 if(power<9)block(0,1.98,1.28,1.46,.69,.064,4)
 if(detail){
  block(0,4.72,-.702,6.4,.065,.044,1)
  for(let x of [-2.95,.0,2.95])block(x,4.72,-1.53,.041,.05,.86,1)
  block(0,4.72,-1.294,6.4,.052,.027,1)
  block(-2.87,4.71,.603,.154,.107,.31,1)
  if(power===8)block(-2.87,4.774,.79,.067,.042,.068,5)
 }
 if(pose>=0)person(pose===3?-.7:pick(-1.27,1.13),pick(2.1,3.57),pick(-1.15,1.12),pose)
 for(let i=first;i<v.length;i++)v[i][2]+=tier*pitch
 if(tier<1&&!detail)return
 let o=output(camp,'Gallery bay');o.hide_render=true;return o.data
}

const standard=[],occupied=[],banks=[]
for(let p=6;p<=9;p++)standard.push(room(p,-1,true))
for(let j=0;j<12;j++)occupied.push(room(j===8?7:6,j%4,true))
for(let i=0;i<16;i++){
 const power=6+Math.floor(pick(0,3.98))
 for(let j=-1;j<=1;j++){
  const data=room(rnd()<.5?power:Math.floor(pick(6,9.99)),-1,false,j)
  if(data)banks.push(data)
 }
}
const choose=a=>a[Math.floor(rnd()*a.length)]
let people=0
function bay(x,z,front=false){
 let force=(Math.abs(x)===6.4&&z===0)||(x===0&&z===pitch)||(x===-6.4&&z===-pitch)
 let human=force||rnd()<(front?.12:.085)
 if(human)people++
 const data=human?choose(occupied):choose(standard)
 const pos=[-x,0,1.518+z],o=link(close,'Chamber',data,pos)
 if(!front)return
 const r=Math.hypot(x,z),start=49+Math.floor(r*.35)
 const key=(id,f,v)=>{o[id]=v;o.keyframe_insert(id,{frame:f})}
 key('location',start,pos);key('rotation_euler',start,[0,0,0])
 key('location',start+33,[-x*1.85,pick(-24,-10),z*1.68-14])
 key('rotation_euler',start+33,[pick(-2,2),pick(-1,1),pick(-1,1)])
 key('scale',start,[1,1,1]);key('scale',start+14,[.001,.001,.001])
 key('hide_render',start+13,false);key('hide_render',start+14,true)
}
for(const o of Array.from(camp.objects)){
 if(!o.name.startsWith('Cell'))continue
 let [x,z]=o.location.toArray()
 if(Math.hypot(x,z)<104){
  o.hide_render=true
  for(let j=-1;j<=1;j++)bay(x,z+j*pitch)
 }else{
  o.data=choose(banks);o.location=[-x,0,z+1.518]
 }
}
for(const o of ash.objects)if(o.name.startsWith('Spalled concrete')){
 const [x,z,y]=o.location.toArray()
 o.location=[-x,y,z+1.518]
 o.rotation_euler[0]+=pi/2
}
for(let i=-3;i<=3;i++)for(let j=-6;j<=6;j++){
 const x=i*6.4,z=j*pitch
 if((i||j)&&Math.hypot(x,z)<20.7)bay(x,z,true)
}
C.scene.frame_set(43);C.view_layer.update()
return {people,rooms:close.objects.length}
