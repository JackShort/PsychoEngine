// Extend the cooler upper fringe of the stopped blast with two curls of soot.
// Use the same frozen density field for parallax on both sides of the door.
import {link} from './studio.js'
const stage=D.collections.get('14  •  Suspended ignition')
const v=D.objects.get('Stopped time').data.copy()
const m=D.materials.new('Suspended soot')
m.use_nodes=true
const tree=m.node_tree
tree.nodes.clear()
const vol=tree.nodes.new('ShaderNodeVolumePrincipled')
const out=tree.nodes.new('ShaderNodeOutputMaterial')
tree.links.new(vol.outputs[0],out.inputs.get('Volume'))
vol.inputs.get('Density Attribute').default_value='density'
vol.inputs.get('Density').default_value=12.5
vol.inputs.get('Color').default_value=[.103,.099,.096,1]
vol.inputs.get('Anisotropy').default_value=.16
v.materials[0]=m
const key=(o,id,frame,x)=>{o[id]=x;o.keyframe_insert(id,{frame})}
for(const [name,rotation,offset,scale] of [
 ['Soot roll',[-.12,-.47,1.3],[-.12,-.23,.78],[.85,.78,.71]],
 ['Soot wake',[.24,.36,-2.64],[.42,.08,.64],[.74,.73,.82]]
]){
 const base=[.643,-1.872,.24]
 const puff=link(stage,name,v,base)
 puff.rotation_euler=rotation
 for(const [f,r] of [[1,.02],[5,.26],[10,.79],[13,1],[86,1],[95,1.58],[103,2.29],[108,2.95]]){
   key(puff,'location',f,base.map((x,i)=>x+offset[i]*r))
   key(puff,'scale',f,scale.map(x=>x*r))
 }
 key(puff,'hide_render',108,false)
 key(puff,'hide_render',109,true)
}
C.scene.frame_set(12)
return m.name
