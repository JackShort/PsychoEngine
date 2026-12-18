let s=C.scene,tip=D.objects.get('Ember • scroll'),rope=D.objects.get('Fuse • length'),samples=[]
for(let frame of [1,12,61,97,121,61,1]){
 s.frame_set(frame)
 samples.push([frame,rope.data.bevel_factor_end,tip.location.toArray(),D.lights.get('Pulse').energy])
}
const objects=['Flasher','Paper roll 0','Ember','Marked slab','Hatch']
if(D.objects.get('Field case B')){
 objects.push('RATIONS.001','Ration tin.014')
 for(const region of ['Aisle','Hatch wall','Return wall']){
  const mask=D.images.get('Dried blood • '+region)
  if(!mask?.packed_file)throw new Error('Missing packed stain mask for '+region)
 }
 if(D.objects.get('Packing crate'))throw new Error('Old crate still present')
}
for(const [frame,fraction] of samples){
 if(Math.abs(fraction-(121-frame)/120)>.00001)throw new Error('Wrong fuse length at '+frame)
}
if(JSON.stringify(samples[2])!==JSON.stringify(samples[5])||JSON.stringify(samples[0])!==JSON.stringify(samples[6]))
 throw new Error('The fuse did not return to its original position')
const fit=await ba.camera.project({objects,exact:true,occlusion:true})
const cross=await ba.scene.overlaps({objects:['Marked slab','Flasher','Paper roll 1','Paper roll 0','Binding','Panel'].filter(n=>!!D.objects.get(n)),exact:true})
return {samples,visible:fit.objects.map(o=>[o.name,o.cropped,o.occlusion.unoccluded_fraction]),overlaps:cross.overlap_count,pairs:cross.pairs?.slice(0,3)}
