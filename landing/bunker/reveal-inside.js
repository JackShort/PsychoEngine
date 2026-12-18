// Use the actual interior for the first lift, with the slab above it removed.
const names=['20 • Abandoned meals','19 • Emergency provisions','18 • Blackout','17 • Dust and markings','16 • Deterioration','15 • Power cut','14 • Disused stores','13 • Fixtures','12 • Conduit','11 • Pressure door','10 • Shelter','05 • Incised lettering','04 • Beacon','03 • Red bundle','02 • Services','01 • Sublevel']
const src=D.collections.new('Original chamber')
for(let name of names){
 let c=D.collections.get(name)
 src.children.link(c)
 for(let o of c.objects){
   if(o.type==='CAMERA'||o.type==='LIGHT'||/^(Main soffit|Haze|Recess|Prismatic diffuser|Slack cable|Spanning rib)/.test(o.name))o.hide_render=true
 }
}
const hero=D.objects.new('Chamber zero',null)
C.scene.collection.objects.link(hero)
hero.instance_type='COLLECTION';hero.instance_collection=src;hero.location=[0,-1.8,0]
function key(o,name,frame,value){o[name]=value;o.keyframe_insert(name,{frame})}
key(hero,'hide_render',1,false);key(hero,'hide_render',6,false);key(hero,'hide_render',7,true)
const pit=D.objects.get('Fresh impact')
for(let [f,z] of [[7,0],[16,-.2],[35,-12],[54,-45],[73,-110]]){
 key(pit,'location',f,[0,0,z]);key(pit,'rotation_euler',f,[z*.034,z*.022,0])
}
for(let name of ['Fresh impact','Fresh embers','The last roof']){
 let o=D.objects.get(name)
 key(o,'hide_render',55,false);key(o,'hide_render',56,true)
}
const s=C.scene,cam=s.camera
for(let frame=1;frame<=100;frame++){
 s.frame_set(frame)
 const p=cam.location.toArray()
 // Carry the original cell within frame as the camera centres the whole site.
 let a=Math.max(0,(p[2]-38)/(2430-38))
 if(frame>22)key(cam,'location',frame,[799.52*a**1.18,-397.8*a**1.18,p[2]])
}
s.frame_set(1);C.view_layer.update()
return {location:cam.location.toArray(),visible:!hero.hide_render}
