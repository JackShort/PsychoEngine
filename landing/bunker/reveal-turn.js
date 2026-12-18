// From Bunker-Reveal.blend. The wide demolition and logo retain their original timing.
import {group,link,mesh,light,glow,surface,aim,cord,pi,sin,cos,rnd,pick} from './studio.js'
import {geometry} from './reveal-geometry.js'
const s=C.scene,cam=s.camera,stage=group('14  •  Suspended ignition')
const key=(o,id,f,v)=>{o[id]=v;o.keyframe_insert(id,{frame:f})}
const obj=n=>D.objects.get(n)
s.frame_set(1)
for(const a of D.actions)for(const layer of a.layers)for(const strip of layer.strips)
 for(const bag of strip.channelbags)for(const curve of bag.fcurves){
  for(let p of curve.keyframe_points){let [x,y]=p.co.toArray();p.co=[x+60,y]}
  curve.update()
 }
obj('The last roof').data.frame_start=109
s.frame_end=202
const ease=t=>{t=Math.max(0,Math.min(1,t));return t*t*(3-2*t)}
// Hermite splines with monotone tangents give one continuous position and heading.
function path(knots,t){
 let k=0
 while(k<knots.length-2&&t>knots[k+1][0])k++
 const [a,p]=knots[k],[b,q]=knots[k+1],u=Math.min(1,Math.max(0,(t-a)/(b-a)))
 const slope=i=>(knots[i+1][1]-knots[i][1])/(knots[i+1][0]-knots[i][0])
 function vel(i){
  if(!i||i===knots.length-1)return 0
  const l=slope(i-1),r=slope(i)
  return l*r<=0?0:2*l*r/(l+r)
 }
 return p+(q-p)*ease(u)+(b-a)*u*(1-u)*(vel(k)*(1-u)-vel(k+1)*u)
}
for(let f=1;f<=108;f++){
 const at=(...knots)=>path(knots,f)
 const x=at([1,-.204],[10,-.238],[21,-.598],[35,-.398],[41,-.19],[49,.18],[59,.194],[74,-.084],[91,-.24],[108,-.24])
 const y=at([1,-4.405],[8,-4.35],[16,-3.64],[25,-1.16],[36,2.41],[41,3.93],[44,4.69],[50,5.34],[61,5.68],[76,6.29],[85,7.2],[94,11.14],[108,19.395],[109,19.985])
 const z=at([1,1.518],[17,1.17],[28,1.02],[43,1.31],[54,1.26],[69,1.065],[88,1.31],[108,1.518])
 const tilt=at([1,-.24373],[14,-.193],[24,-.052],[38,-.012],[47,-.086],[59,-.063],[72,-.016],[97,0],[108,0])
 const yaw=at([1,.00419],[17,-.27],[25,-.13],[35,-.008],[39,.223],[44,1.43],[50,2.788],[58,pi-.024],[74,pi+.023],[88,pi],[108,pi])
 const lens=at([1,16.96],[15,21],[28,17.8],[43,15.1],[51,20.2],[62,42],[72,52],[78,49],[93,25],[108,22])
 key(cam,'location',f,[x,y,z]);key(cam,'rotation_euler',f,[pi/2+tilt,.069*sin(pi*ease((f-34)/22)),yaw])
 key(cam.data,'lens',f,lens)
}
// A single VDB instant remains motionless while the camera crosses the fire.
const volume=D.volumes.new('Suspended flame')
volume.filepath=params.dir+'/gas/frame_0009.vdb'
const fire=link(stage,'Stopped time',volume,[.643,-1.872,.24])
const mat=D.materials.get('Billowing ash').copy();mat.name='Suspended combustion'
const nt=mat.node_tree;nt.animation_data_clear()
nt.nodes.get('Math').inputs[1].default_value=21
volume.materials.append(mat)
const core=light(stage,'Incandescent core','POINT',[.65,-1.85,.57],[1,.185,.034],0,.62)
for(const [f,r,p] of [[1,.24,42],[4,.91,245],[9,1.62,506],[13,1.72,560],[86,1.72,560],[95,2.55,1580],[103,4.1,6400],[108,5.28,24000]]){
 key(fire,'scale',f,[r,r,r*.87]);key(core.data,'energy',f,p)
}
const shade=surface('Lightless silhouette',[.00026,.00024,.00021],1)
shade.node_tree.nodes.get('Principled BSDF').inputs.get('Specular IOR Level').default_value=0
const people=geometry([shade,shade,shade,shade])
people.person(0,0,-.06,0)
const watcher=people.output(stage,'Witness')
watcher.scale=[1.17,1.17,1.19];watcher.location=[-.241,-4.34,1.764]
const back=light(stage,'Wall behind witness','POINT',[-.238,-4.655,1.51],[.66,.73,.64],127,.45)
for(const o of [watcher,back]){
 key(o,'hide_render',22,true);key(o,'hide_render',23,false)
}
const hot=glow('Suspended sparks',[1,.173,.024],7.7),shell=D.materials.get('Scale')
for(let i=0;i<208;i++){
 const a=pick(0,pi*2),r=pick(.42,1.95),w=pick(.003,.015),l=w*pick(1.1,5.2),stone=i%6===0
 const o=mesh(stage,'Ignition fragment',[[w,0,0],[-w,0,0],[0,w,l],[0,-w,l],[0,0,-l]],[[0,2,1],[1,3,0],[0,3,4],[4,3,1],[1,2,4],[4,2,0]],stone?shell:hot)
 const v=[cos(a)*r,sin(a)*r,pick(.075,1.79)],origin=[.63,-1.87,.26]
 const stop=8+Math.floor(pick(0,5)),size=stone?3.48:1
 for(const [f,t] of [[1,.025],[stop,.99],[86,.99],[106,3.2]]){
  key(o,'location',f,origin.map((x,k)=>x+t*v[k]))
  key(o,'scale',f,[size,size,size].map(x=>x*Math.min(t,1)))
  key(o,'rotation_euler',f,[t*a*.66,t*r*2,a])
 }
}
// Keep the turn legible against the void with a pipe, loose wire and flying grit.
const steel=D.materials.get('Steel • scale')
for(let j=0;j<3;j++){
 const pts=[]
 for(let i=0;i<=44;i++){
  const t=i/44
  pts.push([-1.17-2.56*t,4.726+(.33+j*.23)*sin(pi*t),2.83-1.25*t-(.65+j*.28)*sin(pi*t)])
 }
 cord(stage,'Return cable',pts,.014+.008*j,steel)
}
for(let i=0;i<62;i++){
 const x=pick(-3.61,2.8),y=pick(5.93,9.32),z=pick(-1.6,3.98),w=pick(.003,.014)
 const o=mesh(stage,'Drifting ash',[[x-w,y,z],[x+w,y,z+.018],[x,y-w,z+4*w],[x,y+w,z+5*w]],[[0,2,1],[0,1,3],[0,3,2],[1,2,3]],i%3===0?hot:shell)
 key(o,'hide_render',38,true);key(o,'hide_render',39,false);key(o,'hide_render',58,true)
}
for(const o of stage.objects){
 if(o.name.startsWith('Drifting ash'))continue
 key(o,'hide_render',108,false);key(o,'hide_render',109,true)
}
s.frame_set(1);C.view_layer.update()
return {count:stage.objects.length,dimensions:fire.dimensions.toArray(),cam:cam.location.toArray()}
