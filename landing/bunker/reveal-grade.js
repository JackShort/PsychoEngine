import {group,light,glow,mesh,pi,sin,cos,pick} from './studio.js'
const col=group('06  •  Scorched earth')
for(const name of ['Weathered roof','Pour lines','Roadbed']){
 const tree=D.materials.get(name).node_tree
 const base=tree.nodes.get('Principled BSDF').inputs.get('Base Color')
 const from=base.links[0].from_socket
 const node=type=>tree.nodes.new('ShaderNode'+type)
 const connect=(a,b)=>tree.links.new(a,b)
 const pos=node('NewGeometry').outputs.get('Position')
 const centre=node('VectorMath');centre.operation='SUBTRACT';centre.inputs[1].default_value=[129,-38.7,0];connect(pos,centre.inputs[0])
 const scale=node('VectorMath');scale.operation='MULTIPLY';scale.inputs[1].default_value=[.00475,.00843,0];connect(centre.outputs[0],scale.inputs[0])
 const length=node('VectorMath');length.operation='LENGTH';connect(scale.outputs[0],length.inputs[0])
 const ramp=node('ValToRGB'),e=ramp.color_ramp.elements
 e[0].position=.57;e[0].color=[.98,1,1,1];e[1].position=1;e[1].color=[.14,.185,.214,1]
 connect(length.outputs.get('Value'),ramp.inputs[0])
 const clouds=node('TexNoise');clouds.inputs.get('Scale').default_value=.019;clouds.inputs.get('Detail').default_value=6
 connect(pos,clouds.inputs[0])
 const mult=node('MixRGB');mult.blend_type='MULTIPLY';mult.inputs[0].default_value=.57
 connect(from,mult.inputs[1]);connect(clouds.outputs[0],mult.inputs[2])
 const edge=node('MixRGB');edge.blend_type='MULTIPLY';edge.inputs[0].default_value=.94
 connect(mult.outputs[0],edge.inputs[1]);connect(ramp.outputs[0],edge.inputs[2])
 connect(edge.outputs[0],base)
}
const sparks=glow('Afterburn',[1,.078,.003],7.5)
let v=[],faces=[]
for(let i=0;i<55;i++){
 const a=pick(0,2*pi),r=pick(.3,3.2),x=r*cos(a),y=r*sin(a),z=pick(.41,1.15),k=v.length
 v.push([x,y,z],[x+pick(.11,.4),y,z+.03],[x+.28,y+pick(.13,.58),z+.06]);faces.push([k,k+1,k+2])
}
const embers=mesh(col,'Fresh embers',v,faces,sparks)
for(let [f,hidden] of [[1,true],[7,false]]){
 embers.hide_render=hidden;embers.keyframe_insert('hide_render',{frame:f})
}
C.scene.frame_set(12)
return {updated:true}
