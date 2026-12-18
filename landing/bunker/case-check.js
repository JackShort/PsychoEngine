const masks=Array.from(D.objects).filter(o=>o.name==='Haze'||o.name.startsWith('Window shadow'))
const objects=['Front shell','RATIONS','RATIONS.001','Pressed lid.001','Pressed lid.002','Marked slab','Ember']
for(let o of masks)o.hide_render=true
const fit=await ba.camera.project({objects,exact:true,occlusion:true})
const cross=await ba.scene.overlaps({objects,exact:true})
const shot=await ba.render.frame({width:1088,height:612,preset:'workbench',path:params.path,attach:'none'})
for(let o of masks)o.hide_render=false
return {fit:fit.objects.map(o=>[o.name,o.cropped,o.occlusion.unoccluded_fraction]),pairs:cross.pairs,shot:shot.path}
