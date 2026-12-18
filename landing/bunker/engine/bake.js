// Preserve authored pigments, tangent bump, roughness and metallic in mesh UVs.
const scene=C.scene
scene.cycles.samples=params.samples??2
scene.cycles.device='GPU'
scene.cycles.max_bounces=3
scene.cycles.use_denoising=false
scene.render.bake.use_pass_glossy=false
scene.render.bake.use_pass_transmission=false
scene.render.bake.margin_type='EXTEND'
scene.view_settings.view_transform='Standard'
scene.view_settings.look='None'
let stats={}
for(const [id,size] of Object.entries(params.maps)){
 const obj=D.objects.get('PE_'+id),d=obj.data
 bpy.ops.object.select_all({action:'DESELECT'});obj.select_set(true);C.view_layer.objects.active=obj
 while(d.uv_layers.length)d.uv_layers.remove(d.uv_layers[0])
 if(id==='floor'||id==='aisle'){
   const layer=d.uv_layers.new({name:'Lightmap'})
   const uv=new Float32Array(2*d.loops.length),coords=new Float32Array(3*d.vertices.length),idx=new Int32Array(d.loops.length)
   d.vertices.foreach_get('co',coords);d.loops.foreach_get('vertex_index',idx)
   for(let face of d.polygons){
    let top=face.normal[2]>0.001
    for(let j=face.loop_start;j<face.loop_start+face.loop_total;j++){
      let x=coords[3*idx[j]],y=coords[3*idx[j]+1]
      uv[2*j]=top?(id==='floor'?(x+3.02)/4.5:(x+3.1)/7.8):.001
      uv[2*j+1]=top?(id==='floor'?(y+3.02)/4.18:(y-1.04)/6.72):.001
    }
   }
   layer.data.foreach_set('uv',uv);d.update()
 }else{
   bpy.ops.object.mode_set({mode:'EDIT'});bpy.ops.mesh.select_all({action:'SELECT'})
   bpy.ops.uv.smart_project({angle_limit:1.25,island_margin:1.8/size,margin_method:'FRACTION',area_weight:.4})
   bpy.ops.object.mode_set({mode:'OBJECT'})
 }
 // Bake tangent normals before temporarily routing the pigment and ORM into emission.
 const materials=Array.from(d.materials)
 const maps={}
 for(const pass of ['normal','base','orm']){
   const img=D.images.new(id+'_'+pass,size,size,{alpha:false})
   if(pass!=='base')img.colorspace_settings.name='Non-Color'
   const edits=[]
   for(const m of materials){
     const tree=m.node_tree,tex=tree.nodes.new('ShaderNodeTexImage')
     const out=tree.nodes.get('Material Output').inputs.get('Surface')
     const prev=out.links[0].from_socket
     const nodes=[tex]
     if(pass!=='normal'){
       const bs=tree.nodes.get('Principled BSDF')
       const emission=tree.nodes.new('ShaderNodeEmission')
       nodes.push(emission)
       function route(key,socket){
         const src=bs.inputs.get(key)
         if(src.links.length)tree.links.new(src.links[0].from_socket,socket)
         else socket.default_value=key==='Base Color'?src.default_value.toArray():src.default_value
       }
       if(pass==='base')route('Base Color',emission.inputs[0])
       else{
         const pack=tree.nodes.new('ShaderNodeCombineColor')
         nodes.push(pack)
         pack.inputs[0].default_value=1
         route('Roughness',pack.inputs[1]);route('Metallic',pack.inputs[2])
         tree.links.new(pack.outputs[0],emission.inputs[0])
       }
       tree.links.new(emission.outputs[0],out)
     }
     tex.image=img;tree.nodes.active=tex
     edits.push({tree,nodes:nodes.map(n=>n.name)})
   }
   try {
     bpy.ops.object.bake({type:pass==='normal'?'NORMAL':'EMIT',margin:3})
     maps[pass]=params.dir+'/'+id+'_'+pass+'.png'
     await ba.image.save({image:img.name,path:maps[pass],raw:pass!=='base'})
   }finally{
     for(const {tree,nodes,prev,out} of edits){
       if(pass!=="normal")tree.links.new(tree.nodes.get('Principled BSDF').outputs[0],tree.nodes.get('Material Output').inputs.get('Surface'))
       for(const n of nodes)tree.nodes.remove(tree.nodes.get(n))
     }
   }
 }
 stats[id]=maps
}
return stats
