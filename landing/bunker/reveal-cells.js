import {group,link,mesh,glow,surface,rnd,pick,pi,cos,sin} from './studio.js'
import {distance,center,top} from './reveal-logo.js'
const s=C.scene
const world=s.world.node_tree
const path=world.nodes.new('ShaderNodeLightPath'),factor=world.nodes.new('ShaderNodeMath')
factor.operation='SUBTRACT';factor.inputs[0].default_value=.59
world.links.new(path.outputs.get('Is Camera Ray'),factor.inputs[1])
factor.use_clamp=true;world.links.new(factor.outputs[0],world.nodes.get('Background').inputs[1])
D.lights.get('Daybreak').rotation_euler=[.23,-.26,-.78]
D.lights.get('Daybreak').energy=3.5
const camp=group('08  •  Open cell blocks'),ash=group('09  •  Suspended fragments')
const colors=['Weathered roof','Pour lines','Edges','Sealed steel','Aperture','Indicator','Soot','Char','Scale','Cinder','Roadbed','Rim'].map(n=>D.materials.get(n))
colors.push(glow('Strip lights',[.6,.83,.92],2.5),surface('Stained cot',[.18,.205,.186]),surface('Oxide',[.12,.049,.024]))
let v=[],f=[],ids=[]
function face(i,m){f.push(i);ids.push(m)}
function block(x,y,z,w,h,H,m){
 let k=v.length
 for(let dz of [z,z+H])for(let [u,b] of [[-1,-1],[1,-1],[1,1],[-1,1]])v.push([x+u*w/2,y+b*h/2,dz])
 for(let i=0;i<4;i++){let j=(i+1)%4;face([k+i,k+j,k+j+4,k+i+4],m)}
 face([k+4,k+5,k+6,k+7],m);face([k+3,k+2,k+1,k],m)
}
function output(c,n){
 let o=mesh(c,n,v,f,colors[0])
 for(let m of colors.slice(1))o.data.materials.append(m)
 o.data.polygons.foreach_set('material_index',new Int32Array(ids));o.data.update()
 v=[];f=[];ids=[];return o
}
// All cells share one floor plan. Model the hardware in the first visible block.
const types=[]
for(let detail of [false,true]){
 block(0,0,-.92,6.38,9.66,.92,1)
 block(0,0,-.06,6.04,9.3,.08,0)
 for(let side of [-1,1]){
  block(3.02*side,0,0,.32,9.61,3.05,0)
  block(0,side*4.67,0,6.35,.31,3.05,0)
  block(side*2.25,2.31,1.16,1.08,3.62,.23,3)
  block(side*2.25,2.31,1.39,.95,3.46,.12,13)
  block(side*2.25,3.65,1.51,.69,.61,.085,11)
  block(side*2.61,.1,2.51,.15,8.66,.15,2)
  block(side*2.81,-.41,2.43,.09,2.16,.18,12)
  if(detail){
   for(let j=0;j<2;j++)for(let k=0;k<2;k++)block(side*(1.76+j*.99),.59+k*3.45,0,.064,.064,1.79,3)
   block(side*2.25,2.31,.31,1.07,3.54,.18,13)
   for(let y of [-3.41,-.1,3.45])block(side*2.61,y,2.49,.18,.17,.21,3)
   block(side*2.51,.1,2.42,.076,8.66,.074,14)
   for(let i=1;i<6;i++)block(0,-4.62+i*1.54,.022,5.9,.019,.008,2)
   for(let j of [-1.45,0,1.45])block(j,0,.022,.021,9.1,.01,2)
  }
 }
 block(0,4.43,0,1.49,.14,2.19,4)
 block(0,4.34,2.28,.17,.14,.1,5)
 block(-2.17,-2.76,.02,1.11,1.98,.65,3)
 block(-2.17,-2.76,.67,1.04,1.87,.04,2)
 block(2.36,-1.53,.05,.84,.37,1.76,2)
 if(detail){
  for(let j=0;j<4;j++)block(-2.17,-3.62+j*.49,.71,.98,.034,.035,3)
  for(let j=0;j<9;j++)block(pick(-1.42,1.12),pick(-3.7,3.8),.036,.21,.27,.015,11)
  block(.7,-1.75,.04,.46,.71,.36,14);block(.7,-1.75,.4,.09,.1,.09,5)
 }
 let o=output(camp,detail?'Open room detail':'Open room');o.hide_render=true;types.push(o)
}
const debris=[]
for(let j=0;j<14;j++){
 for(let i=0;i<15;i++){
  const x=pick(-3.1,3.1),y=pick(-4.7,4.7),z=pick(-3,.49),r=pick(.13,1.26)
  const k=v.length,m=[0,1,2,7,8,10,11][Math.floor(pick(0,7))]
  v.push([x-r,y-r,z],[x+r,y-.7*r,z+.18*r],[x+.3*r,y+r,z+.27*r],[x-.16*r,y+.35*r,z+.85*r],[x,y,z-r])
  face([k,k+1,k+3],m);face([k+1,k+2,k+3],m);face([k,k+3,k+2],2)
  face([k+1,k,k+4],8);face([k+2,k+1,k+4],8);face([k,k+2,k+4],8)
 }
 const o=output(ash,'Rupture');o.hide_render=true;debris.push(o)
}
let count=0,chips=0
for(let i=-31;i<=284;i++)for(let j=-101;j<=21;j++){
 const x=i*6.4+Math.floor((i+4)/10)*2.4,y=j*9.7+Math.floor((j+3)/7)*2.65
 if(x===0&&y===0)continue
 const d=distance(x,y),r=Math.hypot(x,y)
 if(d>48)continue
 const broken=d>pick(-3.4,4.3)||rnd()<.011
 if(!broken){
  let o=link(camp,'Cell',types[r<174?1:0].data,[x,y,-.03])
  count++
 }else if(d<pick(0,22)||(d<40&&rnd()<.08)){
   const o=link(ash,'Spalled concrete',debris[Math.floor(pick(0,14))].data,[x,y,pick(-6,.44)])
   const k=d>8?pick(.24,.85):pick(.78,1.28)
   o.scale=[k,k,k];o.rotation_euler=[pick(-.28,.28),pick(-.27,.27),pick(-.27,.27)]
   chips++
 }
}
for(const name of ['Weathered roof','Pour lines','Roadbed']){
 for(let node of D.materials.get(name).node_tree.nodes)if(node.type==='VECT_MATH'){
  if(node.operation==='SUBTRACT')node.inputs[1].default_value=[...center,0]
  if(node.operation==='MULTIPLY')node.inputs[1].default_value=[.00028,.00057,0]
 }
}
const cam=s.camera;cam.data.clip_end=4900
const sat=x=>Math.min(1,Math.max(0,x)),ease=x=>sat(x)**2*(3-2*sat(x))
s.frame_end=100
for(let frame=1;frame<=100;frame++){
 const p=ease((frame-13)/87),lift=ease((frame-1)/22),drift=ease((frame-31)/69)**2
 const z=1.518+lift*16.5+47*ease((frame-15)/36)+(top-65.018)*p**3.3
 const theta=1.32707*(1-ease((frame-1)/21))
 cam.location=[-.204*(1-lift)+center[0]*drift,-4.405*(1-lift)+center[1]*drift,z]
 cam.rotation_euler=[theta,0,.00419*(1-lift)]
 cam.keyframe_insert('location',{frame});cam.keyframe_insert('rotation_euler',{frame})
 cam.data.lens=16.37+20.63*ease((frame-1)/75);cam.data.keyframe_insert('lens',{frame})
}
s.frame_set(100)
return {count,chips,open:distance(0,0)}
