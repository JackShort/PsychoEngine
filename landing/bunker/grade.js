import {aim} from './studio.js'
let s=C.scene
s.camera.data.lens=16.37
s.camera.data.shift_y=-.011
s.camera.location=[-.204,-2.605,1.518]
aim(s.camera,[-.23,3.6,.131])
for(const name of ['Aggregate • damp','Concrete • water streaks','Exposed limestone','Dirt','Crushed plaster']){
 let mat=D.materials.get(name),tree=mat.node_tree,input=tree.nodes.get('Principled BSDF').inputs.get('Base Color')
 let vector=tree.nodes.new('ShaderNodeVectorMath');vector.operation='MULTIPLY';vector.inputs[1].default_value=[.73,.95,1.02];vector.location=[100,470]
 if(input.links.length)tree.links.new(input.links[0].from_socket,vector.inputs[0]);else vector.inputs[0].default_value=input.default_value.toArray().slice(0,3)
 tree.links.new(vector.outputs[0],input)
}
D.lights.get('Pilot light').energy=7.2
D.lights.get('Struggling fluorescent.002').energy=25
D.lights.get('Vent daylight').energy=63
D.lights.get('Cold daylight').energy=110
D.objects.get('Door pivot').rotation_euler[2]=-.962
for(let o of D.collections.get('12 • Conduit').objects)if(o.name.startsWith('Slack'))o.location.z+=.085
for(let o of D.collections.get('08 • Photography').objects)if(o.name.startsWith('Window shadow'))o.display_type='WIRE'
s.frame_set(1)
const result=await ba.scene.validate({})
return {result,paint:D.materials.get('Ochre')!==null,packed:Array.from(D.images).filter(i=>!!i.packed_file).length}
