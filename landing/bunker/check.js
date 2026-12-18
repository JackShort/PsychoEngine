const objects=['Paper roll 0','Paper roll 4','Paper roll 5','Flasher','Marked slab']
let fit=await ba.camera.project({objects,exact:true,occlusion:true})
let cross=await ba.scene.overlaps({objects,exact:true})
let shot=await ba.render.frame({preset:'workbench',path:params.path,width:1000,height:563,attach:'none'})
return {overlap:cross.overlap_count,fit,shot:shot.path}
