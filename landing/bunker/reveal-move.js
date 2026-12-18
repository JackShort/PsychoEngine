import {group,link,light,pi,pick,rnd,sin,cos,mesh,glow} from './studio.js'
const s=C.scene,cam=s.camera
const fx=group('05  •  Breakthrough')
function key(o,id,f,value){o[id]=value;o.keyframe_insert(id,{frame:f})}
let volume=D.volumes.new('Blast simulation')
volume.filepath=params.dir+'/gas/frame_0001.vdb'
volume.is_sequence=true;volume.frame_start=7;volume.frame_duration=66;volume.sequence_mode='EXTEND'
const smoke=link(fx,'The last roof',volume,[0,0,.6])
for(let [f,x,z] of [[1,.01,1],[6,.01,1],[7,3.8,1.4],[12,6.3,1.5],[28,6,1.4],[52,5,.8],[88,4,.5]]){
 key(smoke,'scale',f,[x,x,x*.86]);key(smoke,'location',f,[(f-7)*.02,0,z])
}
const material=D.materials.new('Billowing ash');material.use_nodes=true
let nt=material.node_tree
nt.nodes.remove(nt.nodes.get('Principled BSDF'))
let vol=nt.nodes.new('ShaderNodeVolumePrincipled')
nt.links.new(vol.outputs[0],nt.nodes.get('Material Output').inputs.get('Volume'))
vol.inputs.get('Density').default_value=1.7
vol.inputs.get('Color').default_value=[.115,.109,.106,1]
vol.inputs.get('Blackbody Intensity').default_value=1
volume.materials.append(material)
let flash=light(fx,'Breach','POINT',[0,0,5.25],[1,.158,.029],14000,1.7)
for(let [f,w] of [[1,0],[5,0],[6,5800],[7,230000],[8,156000],[10,37000],[15,12800],[23,6700],[42,2800],[66,1550],[88,1170]])
 key(flash.data,'energy',f,w)
const coals=glow('Hot dust',[1,.063,.003],6)
const rock=D.materials.get('Scale')
for(let j=0;j<106;j++){
 const a=pick(0,2*pi),r=pick(.12,2.88),vx=cos(a)*pick(3,11),vy=sin(a)*pick(3,10),vz=pick(5,15)
 const ember=j>38,w=ember?pick(.014,.07):pick(.09,.6)
 const d=mesh(fx,ember?'Spark':'Roof fragment',[[-w,-w,0],[w*.4,-w,.21*w],[w,w,0],[-w,.6*w,.1*w],[-.5*w,0,w],[0,-.5*w,-w*.6]],
 [[0,1,4],[1,2,4],[2,3,4],[3,0,4],[1,0,5],[2,1,5],[3,2,5],[0,3,5]],ember?coals:rock)
 const begin=7+Math.floor(pick(0,4))
 key(d,'scale',begin-1,[0,0,0]);key(d,'scale',begin,ember?[1,1,3.3]:[1,1,1])
 let end=begin
 for(let i=0;i<=48;i+=2){
   let t=i/18,z=3.2+vz*t-6.2*t*t
   end=begin+i
   key(d,'location',end,[r*cos(a)+vx*t,r*sin(a)+vy*t,z])
   key(d,'rotation_euler',end,[a+4*t,a-7*t,2*a+t*3])
   if(z<2.7)break
 }
 key(d,'scale',end-4,ember?[1,1,3]:[1,1,1]);key(d,'scale',end,[.001,.001,.001])
}
s.frame_set(15);C.view_layer.update()
return {bounds:smoke.dimensions.toArray(),grids:Array.from(volume.grids,g=>g.name),inputs:Array.from(vol.inputs,n=>n.name)}
