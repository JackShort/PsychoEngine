import {group,link,box,cyl,cord,light,glow,surface,aim,cos,sin,pi} from './studio.js'
// Cold fluorescents and an unlit opening at the vanishing point.
const c=group('18 • Blackout'),m=n=>D.materials.get(n),steel=m('Steel • scale'),tar=m('Pitch')
function drop(o){D.objects.remove(o,{do_unlink:true})}
const hatch=D.collections.get('11 • Pressure door')
let hinge=link(hatch,'Door pivot',null,[-.975,5.711,0])
for(let o of Array.from(hatch.objects)){
 const n=o.name.split('.')[0]
 if(['Warning strip','Diagonal','Sector','Designation','Gasket','Seal','Jamb'].includes(n)){drop(o);continue}
 if(['Drain','Louver','Door pivot'].includes(n))continue
 o.parent=hinge;o.location=o.location.sub(hinge.location)
}
hinge.rotation_euler[2]=-.882
let dark=surface('Unlit passage',[.00023,.00049,.00044],1)
dark.node_tree.nodes.get('Principled BSDF').inputs.get('Specular IOR Level').default_value=0
box(c,'Unlit stairwell',[-.24,5.976,1.134],[1.58,.053,2.305],dark)
for(let x of [-1.072,.592]){
 box(c,'Jamb',[x,5.936,1.172],[.14,.358,2.344],steel,.018)
 box(c,'Weather seal',[x+(x>0?-.073:.073),5.891,1.154],[.026,.171,2.292],tar,.007)
}
box(c,'Lintel',[-.24,5.94,2.356],[1.81,.369,.157],steel,.019)
box(c,'Sill',[-.24,5.928,.022],[1.73,.397,.044],steel,.01)
for(let o of Array.from(D.objects)){
 const n=o.name.split('.')[0]
 if(['Walkway paint','Exit lamp','Exit hood','Exit spill','Chain','Tube','Ballast','Failing tubes'].includes(n)){drop(o);continue}
 if(o.data?.materials?.length&&o.data.materials[0].name==='Ochre')o.data.materials[0]=steel
}
D.materials.remove(m('Ochre'))
for(let n of ['Dusty pine','Oxidized pipe','Worn canvas','Flaking olive enamel','Steel • scale','Red wax paper','Rolled ends','Crushed plaster','Bone paint']){
 let mat=m(n),tree=mat.node_tree,base=tree.nodes.get('Principled BSDF').inputs.get('Base Color')
 if(!base.links.length)continue
 let h=tree.nodes.new('ShaderNodeHueSaturation');h.location=[-20,650]
 h.inputs.get('Saturation').default_value=n==='Red wax paper'||n==='Rolled ends'?.84:.197
 h.inputs.get('Value').default_value=n==='Dusty pine'?.86:n==='Red wax paper'?.73:1
 tree.links.new(base.links[0].from_socket,h.inputs.get('Color'));tree.links.new(h.outputs[0],base)
}
m('Faded foil').node_tree.nodes.get('Principled BSDF').inputs.get('Base Color').default_value=[.175,.174,.151,1]
const white=glow('Mercury • glass',[.65,.79,.767],2.35)
for(let y of [1.625,3.88,5.46]){
 box(c,'Recess',[0,y,2.692],[1.034,.59,.082],steel,.014)
 box(c,'Prismatic diffuser',[0,y,2.648],[.954,.502,.015],white,.004)
 let l=light(c,'Struggling fluorescent','AREA',[0,y,2.605],[.626,.871,.868],y>5?58:y>2?36:42,.941)
 l.data.shape='RECTANGLE';l.data.size_y=.488
}
for(let [n,e] of [['Emergency spill',0],['Vent daylight',37],['Floor rake',12],['Cold daylight',90],['Doorway fill',19],['Skylight',23],['Return light',21],['Bounce',6]]){
 let d=D.lights.get(n);d.energy=e;d.color=[.545,.763,.81]
}
D.lights.get('Ember bounce').color=[1,.237,.085];D.lights.get('Ember bounce').energy=1.37
let lamp=glow('Standby',[1,.012,.003],4)
box(c,'Deadbolt panel',[-.24,6.12,2.532],[.237,.263,.15],steel,.008)
cyl(c,'Pilot',[-.24,6,2.524],[-.24,5.974,2.524],.038,lamp,.006)
light(c,'Pilot light','POINT',[-.24,5.865,2.538],[1,.007,.003],3,.085)
let s=C.scene;s.camera.data.lens=16.9;s.camera.data.shift_y=-.021;s.camera.location=[-.141,-2.557,1.507]
aim(s.camera,[-.164,3.6,.148])
s.view_settings.look='AgX - Medium High Contrast'
let tree=s.compositing_node_group,out=tree.nodes.get('Group Output')
let tint=tree.nodes.new('ShaderNodeMix')
tint.data_type='RGBA';tint.blend_type='ADD';tint.inputs.get('Factor').default_value=1;tint.inputs.get('B').default_value=[.003,.005,.006,1]
tree.links.new(out.inputs[0].links[0].from_socket,tint.inputs.get('A'));tree.links.new(tint.outputs.get('Result'),out.inputs[0])
return {objects:D.objects.length}
