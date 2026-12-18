// Baku / Blender 5.3. All dimensions are scene coordinates.
export const pi=Math.PI, sin=Math.sin, cos=Math.cos
let seed=39137
export function rnd(){seed=(seed*16807)%2147483647;return seed/2147483647}
export function pick(a,b){return a+rnd()*(b-a)}
export function group(name){let c=D.collections.new(name);C.scene.collection.children.link(c);return c}
export function link(c,n,d,p=[0,0,0],m=null,parent=null){
  const o=D.objects.new(n,d);c.objects.link(o);if(parent)o.parent=parent
  o.location=p;if(m)d.materials.append(m);return o
}
export function mesh(c,n,v,f,m,parent=null){
  let d=D.meshes.new(n);d.from_pydata(v,[],f);d.update()
  return link(c,n,d,[0,0,0],m,parent)
}
export function bevel(o,w){if(w){
  let b=o.modifiers.new('Edge wear','BEVEL');b.width=w;b.segments=3;b.harden_normals=true
  o.modifiers.new('Face normals','WEIGHTED_NORMAL')
}return o}
export function box(c,n,p,size,m,w=0,parent=null){
 let [x,y,z]=size.map(t=>t/2)
 const o=mesh(c,n,[[-x,-y,-z],[x,-y,-z],[x,y,-z],[-x,y,-z],[-x,-y,z],[x,-y,z],[x,y,z],[-x,y,z]],[[3,2,1,0],[4,5,6,7],[0,1,5,4],[1,2,6,5],[2,3,7,6],[3,0,4,7]],m,parent)
 o.location=p;return bevel(o,w)
}
export function cyl(c,n,a,b,r,m,w=0,parent=null,N=48){
 const dir=Vector(b).sub(Vector(a)),v=[],f=[]
 for(let j=0;j<2;j++)for(let i=0;i<N;i++)v.push([r*cos(2*pi*i/N),r*sin(2*pi*i/N),(j-.5)*dir.length])
 let cap=[]
 for(let i=0;i<N;i++){let k=(i+1)%N;f.push([i,k,k+N,i+N]);cap.push(i)}
 f.push(cap.map(i=>i+N),cap.reverse())
 const o=mesh(c,n,v,f,m,parent)
 o.location=Vector(a).add(dir.mul(.5));o.rotation_euler=dir.to_track_quat('Z','Y').to_euler()
 for(let i=0;i<N;i++)o.data.polygons[i].use_smooth=true
 return bevel(o,w)
}
export function cord(c,n,path,r,m,parent=null){
 const d=D.curves.new(n,'CURVE');d.dimensions='3D';d.bevel_depth=r;d.bevel_resolution=2;d.use_fill_caps=true
 const s=d.splines.new('POLY');s.points.add(path.length-1)
 s.points.foreach_set('co',path.flatMap(p=>[...p,1]))
 return link(c,n,d,[0,0,0],m,parent)
}
export function aim(o,t){o.rotation_euler=Vector(t).sub(o.location).to_track_quat('-Z','Y').to_euler()}
export function light(c,n,t,p,col,power,r,parent=null){
 const d=D.lights.new(n,t);d.color=col;d.energy=power
 if(t==='AREA')d.size=r;else d.shadow_soft_size=r
 return link(c,n,d,p,null,parent)
}
export function surface(name,color,rough=.65,metal=0){
 const m=D.materials.new(name);m.use_nodes=true;m.diffuse_color=[...color,1]
 const bs=m.node_tree.nodes.get('Principled BSDF')
 bs.inputs.get('Base Color').default_value=[...color,1];bs.inputs.get('Roughness').default_value=rough;bs.inputs.get('Metallic').default_value=metal
 return m
}
export function glow(n,color,k){
 let m=surface(n,color,.26),bs=m.node_tree.nodes.get('Principled BSDF')
 bs.inputs.get('Emission Color').default_value=[...color,1];bs.inputs.get('Emission Strength').default_value=k
 return m
}
// Multi-scale fractal weathering, separate grain for micro-normal and wet patches.
export function patina(name,colors,scale,depth,rough=.72,metal=0,stretch=[1,1,1]){
 const m=surface(name,colors[1],rough,metal),nt=m.node_tree,bs=nt.nodes.get('Principled BSDF')
 const node=(t,x,y)=>{let n=nt.nodes.new('ShaderNode'+t);n.location=[x,y];return n}
 const wire=(a,b)=>nt.links.new(a,b)
 const pos=node('NewGeometry',-1320,180).outputs.get('Position')
 let mult=node('VectorMath',-1100,240);mult.operation='MULTIPLY';wire(pos,mult.inputs[0]);mult.inputs[1].default_value=stretch
 function noise(s,y,detail,src){
   let n=node('TexNoise',-875,y);n.inputs.get('Scale').default_value=s;n.inputs.get('Detail').default_value=detail
   n.inputs.get('Roughness').default_value=.74;wire(src,n.inputs[0]);return n.outputs.get('Fac')
 }
 let clouds=noise(scale,400,9,mult.outputs[0]),grain=noise(185,-220,4,pos),pits=noise(38,-610,5,pos)
 function ramp(input,stops,x,y){
   let n=node('ValToRGB',x,y),e=n.color_ramp.elements
   for(let i=0;i<stops.length;i++){let [p,c]=stops[i],el=i<2?e[i]:e.new(p);el.position=p;el.color=[...c,1]}
   wire(input,n.inputs[0]);return n.outputs[0]
 }
 let dye=ramp(clouds,[[.29,colors[0]],[.51,colors[1]],[.67,colors[2]]],-575,500)
 const mix=node('MixRGB',-240,420);mix.blend_type='MULTIPLY';mix.inputs[0].default_value=.8;wire(dye,mix.inputs[1])
 wire(ramp(grain,[[.22,[.05,.045,.04]],[.69,[1.5,1.43,1.4]]],-570,205),mix.inputs[2]);wire(mix.outputs[0],bs.inputs.get('Base Color'))
 const wet=Math.max(.15,rough-.33)
 wire(ramp(clouds,[[.36,[wet,wet,wet]],[.58,[rough,rough,rough]]],-545,-85),bs.inputs.get('Roughness'))
 let last=null
 for(const [src,d,x] of [[clouds,depth,-560],[pits,depth*.52,-340],[grain,depth*.19,-115]]){
   let b=node('Bump',x,-440);b.inputs.get('Distance').default_value=d;b.inputs.get('Strength').default_value=.72;wire(src,b.inputs.get('Height'));if(last)wire(last,b.inputs.get('Normal'));last=b.outputs[0]
 }
 wire(last,bs.inputs.get('Normal'));return m
}
