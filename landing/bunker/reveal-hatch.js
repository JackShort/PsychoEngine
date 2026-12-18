// Start from the saved Open-Cells checkpoint. Retain the simulated fire and sparks.
import {box,light,aim,pi} from './studio.js'
const scene=C.scene,cam=scene.camera,hero=D.objects.get('Chamber zero')
const obj=n=>D.objects.get(n)
cam.animation_data_clear();cam.data.animation_data_clear()
const delay=42
for(const action of D.actions){
 if(!/^(Spark|Roof fragment|Billowing ash|Breach|Chamber zero|Fresh embers|Fresh impact|The last roof)/.test(action.name))continue
 for(const layer of action.layers)for(const strip of layer.strips)for(const bag of strip.channelbags)for(const curve of bag.fcurves){
  for(const p of curve.keyframe_points){
   let [x,y]=p.co.toArray()
   p.co=[x+delay,y]
  }
  curve.update()
 }
}
obj('The last roof').data.frame_start=7+delay
obj('Breach').location=[-.24,2,1.58]
obj('Fresh impact').animation_data_clear();obj('Fresh impact').hide_render=true
const sun=obj('Daybreak')
sun.rotation_euler=[-1.06,.26,-.48];sun.data.energy=.62;sun.data.color=[.36,.56,1]
scene.world.node_tree.nodes.get('Background').inputs[0].default_value=[.102,.16,.26,1]
for(let c of hero.instance_collection.children)for(let o of c.objects){
 if(/^(Main soffit|Recess|Prismatic diffuser|Slack cable|Spanning rib|Struggling fluorescent|Vent daylight|Doorway fill|Skylight|Pilot light|Return light|Cold reflection|Pulse|Hatch reflection)/.test(o.name))o.hide_render=false
 if(/^(Unlit stairwell|Door wall|Shuttered concrete|Tie hole|Skirting)/.test(o.name))o.hide_render=true
}
obj('Door pivot').rotation_euler=[0,0,-1.46]
const hall=D.collections.get('10 • Shelter'),wall=D.materials.get('Concrete • water streaks'),steel=D.materials.get('Steel • scale')
for(let [a,b] of [[-3.18,-1.03],[.55,3.18]])box(hall,'Threshold pier',[(a+b)/2,6.16,1.54],[b-a,.35,3.19],wall,.009)
box(hall,'Door header',[-.24,6.16,2.74],[1.58,.35,.91],wall,.009)
box(hall,'Inner wall',[0,-3.06,1.54],[6.33,.21,3.17],wall,.01)
for(const x of [-1.082,.602])box(hall,'Outer seal',[x,6.352,1.15],[.13,.15,2.33],steel,.012)
box(hall,'Outer transom',[-.24,6.352,2.36],[1.84,.15,.14],steel,.012)
box(hall,'Alarm housing',[-.24,6.39,2.62],[.48,.13,.2],steel,.02)
box(hall,'Exit alarm',[-.24,6.47,2.62],[.32,.08,.109],D.materials.get('Indicator'),.026)
light(hall,'Alarm bounce','POINT',[-.24,6.62,2.61],[1,.006,.001],7,.21)
let rim=light(hall,'Threshold wash','AREA',[-1.4,7.5,3.12],[.26,.47,1],65,2.4)
aim(rim,[0,6,1.4])
// One travel axis. Reverse the viewing direction on the black threshold frame.
const ease=t=>{t=Math.min(1,Math.max(0,t));return t*t*(3-2*t)}
const key=(o,id,f,v)=>{o[id]=v;o.keyframe_insert(id,{frame:f})}
cam.name='Through the pressure door';cam.data.clip_start=.028;cam.data.clip_end=5500
scene.frame_end=142
for(let f=1;f<=scene.frame_end;f++){
 const t=(f-1)/22,u=ease((f-49)/93),drift=ease((f-72)/70)
 const y=f<=23?-4.405+9.05*t*t*(1.5-.5*t):f<=49?4.645+(f-23)*.59:19.985+54.87*(f-49)/93+2355*u**3.27
 key(cam,'location',f,[-.204-.036*ease(t),y,1.518])
 key(cam,'rotation_euler',f,[pi/2-(pi/2-1.32707)*(1-ease((f-1)/19)),0,f>=24?pi:.00419*(1-ease(t))])
 key(cam.data,'lens',f,16.37+5.63*ease(t)+15*ease((f-52)/84))
 key(cam.data,'shift_x',f,.338*drift);key(cam.data,'shift_y',f,-.168*drift)
}
scene.frame_set(47);C.view_layer.update()
return {hero:hero.hide_render,light:obj('Breach').data.energy,keys:obj('The last roof').animation_data.action.frame_range.toArray()}
