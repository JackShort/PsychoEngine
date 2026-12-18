import {group,link,mesh,aim,light,patina,surface,glow,box,cyl,cord,pi,sin,cos,pick,rnd} from './studio.js'
const c=group('16 • Deterioration'),mat=n=>D.materials.get(n),tar=mat('Pitch'),steel=mat('Steel • scale'),rust=mat('Oxidized pipe'),paper=mat('Bone paint'),pine=mat('Dusty pine'),dust=mat('Aggregate • damp')
let loam=surface('Dirt',[.035,.022,.012],.9),ash=surface('Crushed plaster',[.21,.196,.166],.91)
let seen={}
for(let o of Array.from(D.collections.get('14 • Disused stores').objects)){
 if(o.name.startsWith('Lid')||o.name.startsWith('Top strap')){
  const key=o.parent.name+o.location.toArray().join(',')
  if(seen[key])D.objects.remove(o,{do_unlink:true})
  seen[key]=true
 }
}
D.objects.get('Packing crate.002').location=[-2.31,-.516,0]
D.objects.get('Packing crate.002').rotation_euler[2]=.36
D.objects.get('Packing crate.001').rotation_euler[2]=-.227
for(let o of D.collections.get('14 • Disused stores').objects)if(o.name.startsWith('Packing crate')){
 for(let t=0;t<6;t++){
  box(c,'Stencil',[.158+t*.018,-.339,.188],[pick(.003,.012),.002,.055],paper,0,o)
 }
}
// Shards and pea gravel collect along walls, seams and under the bunks.
let vs=[],fs=[],ids=[]
function chunk(x,y,r,m){
 const j=vs.length,n=5+Math.floor(3*rnd()),a=pick(0,pi),w=pick(.36,1),z=pick(.16,.75)*r
 for(let i=0;i<n;i++){
  let th=i*2*pi/n,u=cos(th)*r*pick(.69,1.24),v=sin(th)*r*w*pick(.64,1.34)
  vs.push([x+u*cos(a)-v*sin(a),y+v*cos(a)+u*sin(a),-.0008])
  vs.push([x+.83*u*cos(a)-.64*v*sin(a),y+.64*v*cos(a)+.83*u*sin(a),z*pick(.3,1.21)])
 }
 vs.push([x+r*.14,y+.12*r,z*1.17])
 for(let i=0;i<n;i++){
  let t=j+2*i,k=j+2*((i+1)%n)
  fs.push([t,k,k+1,t+1],[t+1,k+1,j+2*n]);ids.push(m,rnd()>.86?2:m)
 }
}
for(let i=0;i<155;i++){
 let x=pick(-2.8,2.43),y=pick(-1.12,5.98)
 if(i<60){y=pick(-1.17,.885);x=i%2?pick(-1.81,-1.35):pick(1.04,1.392)}
 if(i>60&&i<75)y=pick(.744,.9)
 let size=pick(.36,1.18)
 for(let j=0;j<25;j++){
   let a=pick(0,pi*2),d=.47*rnd()**2,u=x+d*cos(a),v=y+d*sin(a)
   if(u> -1.28&&u<1.03&&v<.704&&v>-.92)continue
   chunk(u,v,size*(.002+(.054*rnd()**6)),Math.floor(pick(0,5)))
 }
}
let rubble=mesh(c,'Loose concrete',vs,fs,dust)
for(let m of [ash,loam,tar,rust])rubble.data.materials.append(m)
rubble.data.polygons.foreach_set('material_index',ids)
function fracture(x,y,a,length,width,depth){
 let v=[],f=[],n=Math.ceil(length/.034)
 for(let j=0;j<=n;j++){
  let w=width*(1-j/n)*pick(.3,1.65)
  v.push([x-w*sin(a),y+w*cos(a),.00038],[x+w*sin(a),y-w*cos(a),.00038])
  if(j)f.push([j*2-2,j*2-1,j*2+1,j*2])
  if(depth&&rnd()<.114)fracture(x,y,a+pick(-1.45,1.45),pick(.056,.38),width*.62,depth-1)
  let t=a+pick(-.77,.77)
  x+=cos(t)*.034;y+=sin(t)*.034;a+=pick(-.29,.29)
 }
 mesh(c,'Hairline',v,f,tar)
}
for(let [x,y,a,l] of [[-.89,.806,-1.15,.39],[.302,-.6,2.2,.335],[-1.22,-.603,-.4,1.24],[1.46,.743,3.45,.88],[-.52,1.095,.58,2.01],[1.765,3.72,3.23,1.89],[-1.72,2.446,-.47,.88]])fracture(x,y,a,l,.004,2)
// Torn log sheets with creased corners
for(let i=0;i<23;i++){
 let x=i<8?pick(-1.89,-.734):pick(-1.31,1.973),y=i<8?pick(.57,1.71):pick(2.64,5.124)
 if(y<.8&&x>-1.28)continue
 let a=pick(-pi,pi),w=pick(.056,.13),h=w*pick(.71,1.64),v=[],f=[]
 for(let j=0;j<=6;j++){
  let u=(j/3-1)*w
  for(let k of [-1,1]){
   let d=h*k*pick(.84,1)
   v.push([x+u*cos(a)-d*sin(a),y+u*sin(a)+d*cos(a),.002+pick(0,.005)+.026*(j===0||j===6?rnd():0)])
  }
  if(j)f.push([j*2-2,j*2,j*2+1,j*2-1])
 }
 mesh(c,'Lost records',v,f,i%3?paper:pine)
}
// Broken enamel lane markings
for(let side of [-1,1])for(let i=0;i<75;i++){
 let y=1.249+i*.054
 if(i%13>8||rnd()<.19)continue
 box(c,'Walkway paint',[.995*side,y,.0004],[pick(.03,.047),.053,.0007],mat('Ochre'))
}
const wet=surface('Seepage',[.016,.018,.017],.119,.22)
for(let i=0;i<29;i++){
 let x=pick(-1.3,1.39),y=i<15?pick(3.47,4.93):pick(1.51,2.19),r=pick(.039,.359),v=[[x,y,.001]],f=[]
 for(let j=0;j<80;j++){
  let a=pi*j/40,u=r*(1+.16*sin(a*5)+.081*sin(a*11)+pick(-.069,.069))
  v.push([x+1.4*u*cos(a),y+u*sin(a),.00065]);f.push([0,j+1,(j+1)%80+1])
 }
 mesh(c,'Damp patch',v,f,wet)
}
const rig=D.collections.get('08 • Photography')
let fill=light(rig,'Doorway fill','AREA',[-1.68,-1.86,1.26],[.49,.72,1],26,1.63);aim(fill,[.46,.31,.15])
D.lights.get('Cold daylight').energy=146
D.lights.get('Emergency spill').energy=12
let rim=light(rig,'Floor rake','AREA',[-1.14,1.7,1.42],[.36,.68,1],21,.62);aim(rim,[.795,.058,.35])
const comp=D.node_groups.new('Lens','CompositorNodeTree')
comp.interface.new_socket({name:'Image',in_out:'OUTPUT',socket_type:'NodeSocketColor'})
let source=comp.nodes.new('CompositorNodeRLayers'),bloom=comp.nodes.new('CompositorNodeGlare'),out=comp.nodes.new('NodeGroupOutput')
source.location=[-360,0];out.location=[350,0]
bloom.inputs.get('Type').default_value='Fog Glow';bloom.inputs.get('Size').default_value=.48
comp.links.new(source.outputs.get('Image'),bloom.inputs.get('Image'))
comp.links.new(bloom.outputs.get('Image'),out.inputs.get('Image'))
C.scene.compositing_node_group=comp
return {objects:D.objects.length,facets:fs.length}
