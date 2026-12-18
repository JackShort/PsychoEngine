import {group,aim,box,light} from './studio.js'
let slab=D.objects.get('Marked slab')
C.view_layer.objects.active=slab
for(let n of ['Edge wear','Face normals','SCROLL DOWN • intaglio'])bpy.ops.object.modifier_apply({modifier:n})
const cam=C.scene.camera;cam.location=[-.08,-2.64,3.5];aim(cam,[0,.152,0])
const root=D.objects.get('Bundle');root.location=[.735,.155,.218]
let key=D.objects.get('Cold daylight')
key.location=[-2.31,.21,2.71];aim(key,[-.53,.16,0]);key.data.energy=110;key.data.size=.4;key.data.color=[.52,.77,1]
D.lights.get('Bounce').energy=7
D.lights.get('Emergency spill').energy=9
const c=group('06 • Slatted light well')
for(let [y,w] of [[-1.13,1.74],[-.07,.065],[.255,.104],[1.21,1.22]]){
 let b=box(c,'Window shadow',[-1.46,y,1.43],[4,w,.055],D.materials.get('Pitch'))
 b.rotation_euler[2]=-.43;b.visible_camera=false
}
let lamp=light(c,'Beacon • scatter','POINT',[.735,.155,.676],[1,.001,.0002],22,.15)
for(let i=0;i<=5;i++)for(let [dt,k] of [[0,1],[3,.55],[6,.01],[19,.01],[22,.3]]){
 lamp.data.energy=37*k;lamp.data.keyframe_insert('energy',{frame:1+i*24+dt})
}
C.scene.frame_set(1);C.view_layer.update()
return {slab:slab.data.polygons.length}
