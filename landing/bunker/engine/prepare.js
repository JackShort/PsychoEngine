// Work in a private session. The packed Baku shot stays untouched on disk.
const scene=C.scene
scene.frame_set(13)
const groups={}
const path=Array.from(D.objects.get('Fuse • length').data.splines[0].points).filter((p,i)=>i%6===0).map(p=>[p.co[0],p.co[2],-p.co[1]])
fs.write('path.json',JSON.stringify(path))
for(const o of Array.from(D.objects)){
 const col=o.users_collection[0]?.name.slice(0,2),n=o.name.split('.')[0]
 if(col==='07'||n==='Haze'||n==='Pulse'||n==='Beacon • scatter'){o.hide_render=true;continue}
 if(!['MESH','CURVE','FONT'].includes(o.type)||o.hide_render||!o.visible_camera)continue
 let id=({'01':'shell','02':'pipes','03':'bundle','04':'bundle','05':'edges','10':'shell','11':'hatch','12':'pipes','13':'hatch','14':'bunks','15':'panels','16':'litter','17':'litter','18':'hatch','19':'cases','20':'food'})[col]
 if(['Slab','Marked slab'].includes(n))id='floor'
 if(n==='Pavement')id='aisle'
 if(['Subfloor','Subgrade','Under stairs'].includes(n))id='foundation'
 if(['Window shadow','Hand lettering • cutter'].includes(n))continue
 if(!id)continue
 if(['Flasher','Fresnel'].includes(n))id='beacon'
 if(o.type==='CURVE')o.data.bevel_resolution=Math.min(o.data.bevel_resolution,1)
 if(o.type==='FONT')o.data.resolution_u=3
 for(let mod of o.modifiers)if(mod.type==='BEVEL')mod.segments=Math.min(mod.segments,2)
 ;(groups[id]??=[]).push(o)
}
let stats={}
for(let [id,items] of Object.entries(groups)){
 bpy.ops.object.select_all({action:'DESELECT'})
 for(let o of items)o.select_set(true)
 C.view_layer.objects.active=items[0]
 bpy.ops.object.parent_clear({type:'CLEAR_KEEP_TRANSFORM'})
 bpy.ops.object.convert({target:'MESH'})
 if(items.length>1)bpy.ops.object.join()
 const o=C.view_layer.objects.active;o.name='PE_'+id
 bpy.ops.object.transform_apply({location:true,rotation:true,scale:true})
 let d=o.data
 // Remove any previous UVs before unwrapping.
 while(d.uv_layers.length)d.uv_layers.remove(d.uv_layers[0])
 stats[id]=[items.length,d.loops.length-2*d.polygons.length,d.materials.length,Array.from(o.dimensions.toArray()).map(a=>a.toFixed(2))]
}
return stats
