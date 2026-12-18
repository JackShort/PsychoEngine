// Use private Fab maps. Triplanar world projection keeps the grain continuous across cuts.
for(const [name,file,size] of [['Aggregate • damp','Old_Concrete_sb0krwp0',1.57],['Concrete • water streaks','Cast_In_Situ_Concrete_sg0tbcya',2.74]]){
 const m=D.materials.get(name),nt=m.node_tree,bs=nt.nodes.get('Principled BSDF')
 let node=(type,x,y)=>{let n=nt.nodes.new('ShaderNode'+type);n.location=[x,y];return n}
 let wire=(a,b)=>nt.links.new(a,b)
 const pos=node('NewGeometry',-1450,-1150),scale=node('VectorMath',-1210,-1150)
 scale.operation='SCALE';scale.inputs.get('Scale').default_value=1/size;wire(pos.outputs.get('Position'),scale.inputs[0])
 function tex(k,i){
   let t=node('TexImage',-950,-1000-335*i)
   t.image=D.images.load(params.maps+'/'+file+'_4K_'+k+'.jpg')
   if(k!=='BaseColor')t.image.colorspace_settings.name='Non-Color'
   t.projection='BOX';t.projection_blend=.2;wire(scale.outputs[0],t.inputs[0]);return t.outputs[0]
 }
 for(let [k,i,mode,factor] of [['Base Color',0,'MULTIPLY',.94],['Roughness',1,'MIX',.63]]){
   const input=bs.inputs.get(k),old=input.links[0].from_socket
   let mix=node('MixRGB',-440,-1040-i*270);mix.blend_type=mode;mix.inputs[0].default_value=factor
   wire(old,mix.inputs[1]);wire(tex(i?'Roughness':'BaseColor',i),mix.inputs[2])
   let out=mix.outputs[0]
   if(!i){
    let mul=node('VectorMath',-195,-1060);mul.operation='SCALE';mul.inputs.get('Scale').default_value=3.1;wire(out,mul.inputs[0]);out=mul.outputs[0]
   }
   wire(out,input)
 }
 let normal=bs.inputs.get('Normal')
 for(let [k,i,d] of [['Displacement',2,.017],['Bump',3,.004]]){
  let b=node('Bump',-410+(i-2)*210,-1610);b.inputs.get('Strength').default_value=.68;b.inputs.get('Distance').default_value=d
  wire(tex(k,i),b.inputs.get('Height'));wire(normal.links[0].from_socket,b.inputs.get('Normal'));wire(b.outputs[0],normal)
 }
}
return {images:D.images.length}
