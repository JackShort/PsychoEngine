// One glTF metallic/roughness material per group. No light or colour in emission.
const report={}
for(const obj of Array.from(D.objects).filter(o=>o.name.startsWith('PE_'))){
 const id=obj.name.slice(3)
 const m=D.materials.new('PBR_'+id);m.use_nodes=true
 const tree=m.node_tree,bs=tree.nodes.get('Principled BSDF')
 function image(suffix){
   const node=tree.nodes.new('ShaderNodeTexImage')
   node.image=D.images.load(params.dir+'/'+id+'_'+suffix+'.png')
   if(suffix!=='base')node.image.colorspace_settings.name='Non-Color'
   return node.outputs.get('Color')
 }
 function connect(a,b){tree.links.new(a,b)}
 if(!['beacon','edges','foundation'].includes(id)){
   connect(image('base'),bs.inputs.get('Base Color'))
   const unpack=tree.nodes.new('ShaderNodeSeparateColor')
   connect(image('orm'),unpack.inputs[0])
   connect(unpack.outputs[1],bs.inputs.get('Roughness'))
   connect(unpack.outputs[2],bs.inputs.get('Metallic'))
   const bump=tree.nodes.new('ShaderNodeNormalMap')
   connect(image('normal'),bump.inputs.get('Color'))
   connect(bump.outputs[0],bs.inputs.get('Normal'))
 }else{
   const rgb=({beacon:[.42,.002,.001],edges:[.39,.38,.33],foundation:[.012,.012,.012]})[id]
   bs.inputs.get('Base Color').default_value=[...rgb,1]
   bs.inputs.get('Roughness').default_value=id==='beacon'?.2:.77
 }
 obj.data.materials.clear();obj.data.materials.append(m)
 const result=await ba.export.glb({objects:[obj.name],path:params.dir+'/'+id+'.glb',apply_modifiers:false})
 report[id]=[result.triangles,result.bytes]
}
return report
