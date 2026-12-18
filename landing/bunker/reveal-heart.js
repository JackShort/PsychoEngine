import {link} from './studio.js'
const o=n=>D.objects.get(n),stage=D.collections.get('14  •  Suspended ignition')
const key=(o,id,frame,v)=>{o[id]=v;o.keyframe_insert(id,{frame})}
const v=o('Stopped time').data.copy()
v.filepath=params.dir+'/gas/frame_0010.vdb'
const m=v.materials[0].copy()
v.materials[0]=m
const nt=m.node_tree
nt.nodes.get('Math').inputs[1].default_value=19.5
nt.nodes.get('Principled Volume').inputs.get('Emission Color').default_value=[1,.286,.021,1]
const heart=link(stage,'White heat',v,[.652,-1.983,.097])
heart.rotation_euler=[-.3,-.133,.21]
o('Stopped time').rotation_euler=[.09,.056,-.91]
o('Ground flame').rotation_euler=[.2,-.39,-.03]
o('Witness').location.x=-.16
for(const [f,r] of [[1,.136],[4,.56],[9,.87],[13,.92],[86,.92],[95,1.34],[103,2.38],[108,3.05]]){
 key(heart,'scale',f,[r,r,r*.864])
 key(o('Stopped time'),'scale',f,[r*1.06,r*1.08,r*.707])
}
key(heart,'hide_render',108,false);key(heart,'hide_render',109,true)
C.scene.frame_set(1);return true
