import {group,link,mesh,surface,glow,light,aim,rnd,pick,pi,sin,cos} from './studio.js'
const film=C.scene
film.render.engine='CYCLES';film.cycles.samples=3;film.cycles.device='GPU'
film.cycles.max_bounces=2;film.cycles.volume_bounces=0;film.cycles.use_denoising=true
film.cycles.use_adaptive_sampling=false
film.render.use_persistent_data=true;film.frame_end=88
film.view_settings.look='AgX - Medium High Contrast'
const sky=D.worlds.new('Cold dawn');film.world=sky;sky.use_nodes=true
const bg=sky.node_tree.nodes.get('Background')
bg.inputs[0].default_value=[.32,.44,.52,1];bg.inputs[1].default_value=.53
const camp=group('01  •  Civil defence'),ruins=group('02  •  Lost shelters'),hero=group('03  •  Last cell'),rig=group('04  •  Aerial unit')
const key=light(rig,'Daybreak','SUN',[0,0,88],[.91,.96,1],2.25,1)
key.rotation_euler=[.48,-.55,-.4];key.data.angle=.19
function stone(n,col,scale=.76){
 const m=surface(n,col,.82),nt=m.node_tree,t=nt.nodes.new('ShaderNodeTexNoise'),r=nt.nodes.new('ShaderNodeValToRGB')
 t.inputs.get('Scale').default_value=scale;t.inputs.get('Detail').default_value=5;t.inputs.get('Roughness').default_value=.71
 nt.links.new(nt.nodes.new('ShaderNodeNewGeometry').outputs.get('Position'),t.inputs[0])
 const e=r.color_ramp.elements
 for(let i=0;i<2;i++){e[i].position=i?.68:.29;e[i].color=[...col.map(c=>c*(i?1.47:.34)),1]}
 nt.links.new(t.outputs[0],r.inputs[0]);nt.links.new(r.outputs[0],nt.nodes.get('Principled BSDF').inputs.get('Base Color'))
 return m
}
const palette=[stone('Weathered roof',[.33,.36,.36]),stone('Pour lines',[.173,.19,.182]),surface('Edges',[.105,.125,.125]),
 surface('Sealed steel',[.033,.044,.044],.54,.54),surface('Aperture',[.003,.006,.006]),glow('Indicator',[1,.009,.002],5),
 stone('Soot',[.012,.009,.008]),surface('Char',[.026,.021,.02]),surface('Scale',[.053,.052,.047]),
 glow('Cinder',[1,.044,.002],2.4),stone('Roadbed',[.16,.19,.19],.32),surface('Rim',[.39,.41,.41])]
let v=[],f=[],ids=[]
function face(face,id){f.push(face);ids.push(id)}
function shell(x,y,z,w,h,H,m,t=0,cut=.04,a=0){
 let k=v.length
 for(let j of [0,1]){
   let X=w*.5-t*j,Y=h*.5-t*j,b=Math.min(X,Y,cut)
   for(let [u,r] of [[-X+b,-Y],[X-b,-Y],[X,-Y+b],[X,Y-b],[X-b,Y],[-X+b,Y],[-X,Y-b],[-X,-Y+b]])
     v.push([x+u*cos(a)-r*sin(a),y+u*sin(a)+r*cos(a),z+H*j])
 }
 for(let i=0;i<8;i++){let j=(i+1)%8;face([k+i,k+j,k+j+8,k+i+8],m)}
 face([0,1,2,3,4,5,6,7].map(i=>k+8+i),m)
 face([7,6,5,4,3,2,1,0].map(i=>k+i),m)
}
function emit(c,n){
 const obj=mesh(c,n,v,f,palette[0])
 for(let m of palette.slice(1))obj.data.materials.append(m)
 obj.data.polygons.foreach_set('material_index',new Int32Array(ids))
 obj.data.update()
 v=[];f=[];ids=[]
 return obj
}
const variants=[]
for(let l=0;l<9;l++){
 shell(0,0,.001,8.56,8.56,.1,6)
 const n=28
 let k=v.length
 for(let i=0;i<n;i++){
  let a=2*pi*i/n,dx=cos(a),dy=sin(a),s=1/Math.max(Math.abs(dx),Math.abs(dy))
  for(let [r,z] of [[.1,.111],[pick(1.65,2.37),.14],[pick(2.7,3.5),pick(.32,1.16)],[4.22,.11]])
   v.push([r*dx*s,r*dy*s,z])
 }
 for(let i=0;i<n;i++)for(let b=0;b<3;b++){
   let a=k+i*4+b,j=k+((i+1)%n)*4+b
   face([a,a+1,j+1],b?rnd()<.63?6:7:4);face([a,j+1,j],b?6:4)
 }
 for(let j=0;j<47;j++){
  let a=pick(0,2*pi),r=pick(1.7,4),x=r*cos(a),y=r*sin(a),z=pick(.17,.52)
  shell(x,y,z,pick(.13,.83),pick(.2,1.23),pick(.19,.65),rnd()<.17?8:7,.04,.036,a)
 }
 for(let j=0;j<21;j++){
  let a=pick(0,pi*2),r=pick(.45,2.66)
  shell(r*cos(a),r*sin(a),.28,.045,pick(.09,.58),.05,j<4&&l>4?9:7,0,.01,a)
 }
 variants.push(emit(ruins,'Caved roof '+l))
}
const pit=variants.pop();pit.name='Fresh impact'
for(let o of variants)o.hide_render=true
const lens=D.cameras.new('Extraction')
const cam=link(rig,'Aerial',lens,[129,-38.7,380])
film.camera=cam;lens.lens=37;lens.clip_end=1450;lens.clip_start=.18
const vis=(o,before,after)=>{
 for(const [frame,hidden] of [[1,before],[6,before],[7,after]]){o.hide_render=hidden;o.keyframe_insert('hide_render',{frame})}
}
vis(pit,true,false)
film.frame_set(88)
return {instances:D.objects.length,ground:pit.name}
