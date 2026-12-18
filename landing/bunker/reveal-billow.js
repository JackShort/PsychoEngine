import {link} from './studio.js'
const s=C.scene,stage=D.collections.get('14  •  Suspended ignition')
const obj=n=>D.objects.get(n),key=(o,id,frame,v)=>{o[id]=v;o.keyframe_insert(id,{frame})}
s.frame_set(11)
const o=obj('Stopped time'),nt=o.data.materials[0].node_tree
nt.nodes.get('Math').inputs[1].default_value=4.7
const vol=nt.nodes.get('Principled Volume')
vol.inputs.get('Blackbody Intensity').default_value=.085
vol.inputs.get('Density').default_value=6.6
o.data.filepath=params.dir+'/gas/frame_0023.vdb'
o.rotation_euler=[.078,-.196,-1.1]
obj('Witness').location.x=-.08
for(let z of stage.objects)if(z.name.startsWith('Ignition fragment')){
 for(let v of z.data.vertices)v.co=v.co.mul(.47)
}
const sub=o.data.copy();sub.filepath=params.dir+'/gas/frame_0017.vdb'
const puff=link(stage,'Secondary flame',sub,[.58,-1.968,.18])
puff.rotation_euler=[-.52,.54,1.513]
const third=link(stage,'Ground flame',sub,[.52,-1.84,.19])
third.rotation_euler=[-.2,-.91,-.28]
for(const [f,r,p] of [[1,.17,26],[4,.56,140],[9,1.03,320],[13,1.13,415],[86,1.13,415],[95,1.62,1250],[103,2.28,3700],[108,2.83,11200]]){
 key(o,'scale',f,[r,r,r*.73])
 key(puff,'scale',f,[r*.74,r*.7,r*.64])
 key(third,'scale',f,[r*.44,r*.5,r*.395])
 key(obj('Incandescent core').data,'energy',f,p)
}
for(const n of [puff,third]){
 key(n,'hide_render',108,false);key(n,'hide_render',109,true)
}
s.frame_set(70);C.view_layer.update();return o.dimensions.toArray()
