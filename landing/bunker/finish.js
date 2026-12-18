import {group,mesh,box,link,light,aim,pi,cos,sin,pick,rnd} from './studio.js'
let s=C.scene,c=group('17 • Dust and markings')
let wet=D.materials.get('Seepage'),bs=wet.node_tree.nodes.get('Principled BSDF')
bs.inputs.get('Base Color').default_value=[.033,.035,.032,1]
bs.inputs.get('Roughness').default_value=.246
let stone=D.materials.get('Aggregate • damp')
for(let o of D.collections.get('16 • Deterioration').objects){
 if(o.name.startsWith('Damp patch')){
  let v=o.data.vertices,origin=v[0].co.toArray()
  for(let vert of v){
   let a=vert.co.toArray();a[1]=origin[1]+.66*(a[1]-origin[1]);a[0]=origin[0]+.78*(a[0]-origin[0]);vert.co=a
  }
 }
 if(o.name.startsWith('Lost records')){
  let v=o.data.vertices
  function sample(u,t){
   let j=Math.floor(u),r=u-j
   let v1=v[2*j].co.lerp(v[2*j+1].co,t),v2=v[2*j+2].co.lerp(v[2*j+3].co,t)
   let a=v1.lerp(v2,r).toArray();a[2]+=.00083;return a
  }
  let vs=[],fs=[]
  for(let j=0;j<17;j++){
   let t=.16+j*.038,h=j===0?.029:.009
   if(j===1||j===8)continue
   let w=pick(3.74,5.22)
   for(let i=1;i<5;i++){
    if(i>=w)continue
    let end=Math.min(w,i+1),k=vs.length
    vs.push(sample(i,t),sample(end,t),sample(end,t+h),sample(i,t+h));fs.push([k,k+1,k+2,k+3])
   }
  }
  mesh(c,'Type',vs,fs,D.materials.get('Pitch'))
 }
}
let v=[],f=[]
for(let j=0;j<980;j++){
 let x=pick(-2.53,2.46),y=pick(.37,6.25),z=pick(.07,2.72),r=pick(.00041,.0037),i=v.length
 v.push([x-r,y,z],[x+r,y,z],[x,y+.0005,z+r*2]);f.push([i,i+1,i+2])
}
mesh(c,'Motes',v,f,D.materials.get('Bone paint'))
const mist=D.materials.new('Still air');mist.use_nodes=true
const nt=mist.node_tree,volume=nt.nodes.new('ShaderNodeVolumeScatter')
volume.inputs.get('Density').default_value=.012
volume.inputs.get('Anisotropy').default_value=.27
nt.links.new(volume.outputs[0],nt.nodes.get('Material Output').inputs.get('Volume'))
box(c,'Haze',[0,3.7,1.47],[5.81,5.25,2.92],mist)
s.cycles.volume_bounces=1
let entry=light(c,'Skylight','AREA',[.07,-1.42,2.64],[.62,.77,1],22,1.94)
aim(entry,[0,.5,.06])
D.lights.get('Doorway fill').energy=16
D.lights.get('Vent daylight').energy=164
D.lights.get('Exit spill').energy=49
const lens=D.materials.get('Beacon • ruby').node_tree.nodes.get('Principled BSDF')
lens.inputs.get('Emission Color').default_value=[.47,.00008,.00001,1]
let copper=D.materials.get('Faded foil')
copper.node_tree.nodes.get('Principled BSDF').inputs.get('Base Color').default_value=[.595,.354,.151,1]
for(let o of D.collections.get('07 • Scroll track').objects)if(o.name.startsWith('Twist')&&o.data.materials[0].name==='Faded foil')o.data.bevel_depth=.0044
for(let [name,frame] of [['Full fuse',1],['Three quarters',31],['Half length',61],['One quarter',91],['End',121]])s.timeline_markers.new(name,{frame})
s.frame_set(1)
return {objects:D.objects.length}
