import {pi,pick,rnd,cos,sin} from './studio.js'
// Paint coverage in world metres within Baku. Underlying scans still supply relief,
// grain and edge wear. The three masks are packed with the shot.
function stains(name,plane,x0,y0,sx,sy,density){
 const w=Math.round(sx*density),h=Math.round(sy*density)
 let mask=new Float32Array(w*h)
 function dab(x,y,rx,ry,v){
  let X=(x-x0)*density,Y=(y-y0)*density,a=Math.max(.7,rx*density),b=Math.max(.7,ry*density)
  for(let j=Math.max(0,Math.floor(Y-b));j<Math.min(h,Math.ceil(Y+b));j++){
   let q=(j-Y)/b,k=1-q*q
   for(let i=Math.max(0,Math.floor(X-a));i<Math.min(w,Math.ceil(X+a));i++){
    let p=(i-X)/a,u=k-p*p
    if(u<=0)continue
    const t=j*w+i
    mask[t]=Math.max(mask[t],Math.min(1,u*5)*v)
   }
  }
 }
 function spatter(x,y,rx,ry,n,scale){
  for(let j=0;j<n;j++){
   let a=rnd()*pi*2,t=rnd()**.57,r=scale*(.07+rnd()**5)*(1.25-.62*t)
   dab(x+rx*t*cos(a),y+ry*t*sin(a),r,r*pick(.57,1.51),pick(.46,1.07))
  }
 }
 function smear(points,radius,count){
  let path=[]
  for(let i=1;i<points.length;i++){
   let a=points[Math.max(0,i-2)],b=points[i-1],c=points[i],d=points[Math.min(i+1,points.length-1)]
   let n=Math.ceil(Math.hypot(b[0]-c[0],b[1]-c[1])*density*.81)
   for(let j=0;j<n;j++){
    let t=j/n
    path.push(b.map((v,k)=>.5*(2*v+(c[k]-a[k])*t+(2*a[k]-5*v+4*c[k]-d[k])*t*t+(3*v-3*c[k]-a[k]+d[k])*t*t*t)))
   }
  }
  for(let j=0;j<count;j++){
   let delta=pick(-1,1),span=pick(.07,.71),start=pick(-.22,.93),stroke=(.0014+radius*.109*rnd()**3),offset=pick(0,6),opacity=pick(.27,.99)
   let end=Math.min(path.length-1,Math.floor((start+span)*path.length))
   for(let k=Math.max(0,Math.floor(start*path.length));k<end;k++){
    let t=k/path.length,p=path[k],q=path[k+1],a=Math.atan2(q[1]-p[1],q[0]-p[0])
    let u=(t-start)/span,side=radius*(delta+.04*sin(t*11+offset)+.017*sin(t*26+offset))*p[2]
    let r=stroke*pick(.72,1.1)*Math.min(1,10*u,4*(1-u))
    let f=.78+.29*sin(13*t+offset)+.115*sin(t*53+offset)
    if(rnd()<.037)continue
    dab(p[0]-sin(a)*side,p[1]+cos(a)*side,r,r,f*opacity*pick(.78,1.11))
   }
  }
 }
 function drip(x,y,n,spread,len){
  for(let i=0;i<n;i++){
   let a=x+pick(-spread,spread),b=y+pick(-.075,.075),d=len*pick(.13,1),r=pick(.0019,.0087),phase=pick(0,13)
   for(let j=0;j<=d*density;j++){
    const t=j/density
    dab(a+.0026*sin(27*t+phase),b-t,r*pick(.6,1)*(1-.45*t/d),r,.886)
   }
   dab(a+.0026*sin(27*d+phase),b-d,r,r*1.61,.94)
  }
 }
 function apply(source,objs){
  // Broken contact on the high points of the concrete.
  const grit=(step,amount)=>{
   let stride=Math.ceil(w/step)+1,noise=new Float32Array(stride*(Math.ceil(h/step)+1))
   for(let i=0;i<noise.length;i++)noise[i]=rnd()
   for(let i=0;i<mask.length;i++){
    if(!mask[i])continue
    let u=(i%w)/step,v=Math.floor(i/w)/step,k=Math.floor(v)*stride+Math.floor(u)
    u-=Math.floor(u);v-=Math.floor(v)
    let d=(noise[k]*(1-u)+noise[k+1]*u)*(1-v)+(noise[k+stride]*(1-u)+noise[k+stride+1]*u)*v
    mask[i]=Math.max(0,mask[i]-Math.max(0,d-.426)*amount)
   }
  }
  grit(29,.98);grit(8,.67);grit(2,.35)
  let im=D.images.new('Dried blood • '+name,w,h,{alpha:false})
  im.colorspace_settings.name='Non-Color'
  let pixels=new Float32Array(4*mask.length)
  for(let k=0;k<mask.length;k++){
   let v=mask[k]?Math.min(1,mask[k]*pick(.81,1.195)):0
   pixels[4*k]=pixels[4*k+1]=pixels[4*k+2]=v;pixels[4*k+3]=1
  }
  im.pixels.foreach_set(pixels);im.update();im.pack()
  let base=D.materials.get(source),m=base.copy();m.name='Blood • '+name
  let nt=m.node_tree,bs=nt.nodes.get('Principled BSDF')
  function node(n,x,y){let o=nt.nodes.new('ShaderNode'+n);o.location=[x,y];return o}
  const wire=(a,b)=>nt.links.new(a,b)
  let point=node('NewGeometry',-1540,-2340),split=node('SeparateXYZ',-1310,-2340),coords=node('CombineXYZ',-1100,-2340)
  wire(point.outputs.get('Position'),split.inputs[0]);wire(split.outputs.get(plane[0]),coords.inputs[0]);wire(split.outputs.get(plane[1]),coords.inputs[1])
  let uv=node('VectorMath',-891,-2340);uv.operation='MULTIPLY_ADD';uv.inputs[1].default_value=[1/sx,1/sy,1];uv.inputs[2].default_value=[-x0/sx,-y0/sy,0];wire(coords.outputs[0],uv.inputs[0])
  let tex=node('TexImage',-666,-2340);tex.image=im;tex.extension='CLIP';wire(uv.outputs[0],tex.inputs[0])
  // Suppress projection onto the perpendicular ends and bevels of panels.
  let normal=node('SeparateXYZ',-1240,-2720)
  wire(point.outputs.get('Normal'),normal.inputs[0])
  let face=node('Math',-960,-2730);face.operation='ABSOLUTE'
  wire(normal.outputs.get(plane==='XY'?'Z':plane==='XZ'?'Y':'X'),face.inputs[0])
  let gate=node('Math',-744,-2740);gate.operation='GREATER_THAN';gate.inputs[1].default_value=.965;wire(face.outputs[0],gate.inputs[0])
  let maskNode=node('Math',-521,-2780);maskNode.operation='MULTIPLY'
  wire(gate.outputs[0],maskNode.inputs[0]);wire(tex.outputs[0],maskNode.inputs[1])
  let fade=node('ValToRGB',-314,-2340),stops=fade.color_ramp.elements
  stops[0].position=.045;stops[1].position= .605;stops[1].color=[.992,.992,.992,1];wire(maskNode.outputs[0],fade.inputs[0])
  let colour=bs.inputs.get('Base Color'),under=colour.links[0].from_socket
  let ox=node('MixRGB',120,-1780);ox.blend_type='MULTIPLY';ox.inputs[0].default_value=1
  ox.inputs[2].default_value=[1.225,.022,.032,1];wire(under,ox.inputs[1])
  let stain=node('MixRGB',355,-1720);wire(fade.outputs[0],stain.inputs[0]);wire(under,stain.inputs[1]);wire(ox.outputs[0],stain.inputs[2]);wire(stain.outputs[0],colour)
  let rough=bs.inputs.get('Roughness'),crust=node('MixRGB',355,-2120);wire(maskNode.outputs[0],crust.inputs[0]);wire(rough.links[0].from_socket,crust.inputs[1])
  crust.inputs[2].default_value=[.534,.534,.534,1];wire(crust.outputs[0],rough)
  let changed=0
  for(let o of Array.from(D.objects))if(objs.test(o.name)&&o.data.materials[0]===base){o.data.materials[0]=m;changed++}
  return [name,changed,!!im.packed_file]
 }
 return {smear,drip,dab,spatter,apply}
}
let floor=stains('Aisle','XY',-2,-1.5,4,8,264)
floor.smear([[.286,5.79,.47],[.46,5.19,.82],[.22,4.36,1.05],[-.407,3.44,.443],[-.58,3.02,1.23],[-.25,2.38,.86],[.21,1.983,.41],[.636,1.307,.676],[.748,.91,.233]],.284,125)
floor.smear([[.37,5.12,.8],[-.273,3.87,1],[-.6,3.5,.48],[-.869,2.865,.9],[-.405,2.18,.32]],.052,63)
floor.smear([[-.49,2.88,1],[-.263,2.524,.73],[.21,2.203,.58],[.65,1.711,.2]],.093,107)
floor.spatter(-.658,3.04,.68,.756,227,.036)
floor.spatter(.233,1.95,.732,.56,183,.036)
floor.spatter(.73,1.032,.386,.43,83,.029)
floor.spatter(.887,4.734,.441,.652,115,.028)
floor.smear([[1.393,-.763,.93],[1.115,-.784,1],[.833,-1.046,.67],[.419,-1.21,.22]],.097,76)
floor.spatter(1.077,-.841,.324,.372,157,.017)
floor.smear([[1.304,-.625,.54],[1.075,-.783,1],[.734,-.929,.91],[.366,-.908,.83],[.065,-1.044,.44],[-.15,-1.067,.16]],.102,117)
floor.smear([[.838,-.806,.55],[.55,-.84,1],[.237,-.869,.41],[-.057,-1.004,.19]],.036,54)
floor.spatter(.496,-.916,.578,.195,142,.019)
floor.spatter(.906,-.914,.293,.207,106,.039)
floor.spatter(-.246,2.44,.81,.671,212,.051)
floor.spatter(.458,1.965,.42,.652,157,.045)
floor.smear([[.669,1.25,.18],[.329,1.55,1.1],[-.054,1.734,.33],[-.285,2.07,.9]],.069,62)
floor.smear([[-.217,3.43,.39],[-.465,3.28,1],[-.537,2.886,.65],[-.291,2.63,.17]],.144,109)
let back=stains('Hatch wall','XZ',-3,0,6,2.5,252)
back.smear([[.837,1.877,.29],[1.032,1.624,1],[1.511,1.296,.94],[1.89,1.227,.32]],.157,139)
back.smear([[1.09,1.68,.62],[1.42,1.594,.9],[1.666,1.412,.54]],.057,73)
back.drip(1.069,1.575,16,.14,.735);back.drip(1.41,1.34,21,.209,.844)
back.spatter(1.142,1.551,.629,.581,263,.027)
back.smear([[1.005,1.917,.39],[1.223,1.698,.9],[1.52,1.428,.45],[1.793,1.221,.08]],.071,88)
back.spatter(1.322,1.413,.537,.614,198,.045)
let side=stains('Return wall','YZ',-.95,0,2,2.5,446)
side.smear([[-.823,1.084,.17],[-.724,.93,.72],[-.59,.808,1.34],[-.433,.639,.59],[-.193,.526,.52],[.038,.397,.05]],.121,103)
side.smear([[-.786,1.106,.17],[-.655,.967,1],[-.466,.849,.4]],.029,67)
side.smear([[-.766,.881,.15],[-.637,.792,.86],[-.533,.645,.9],[-.323,.433,.19]],.073,61)
side.spatter(-.554,.681,.26,.385,133,.031)
side.drip(-.613,.773,22,.191,.445);side.drip(-.305,.594,14,.15,.39)
side.spatter(-.599,.748,.359,.494,218,.021)
side.smear([[.328,1.702,.8],[.607,1.592,.96],[.845,1.345,.1]],.082,83)
side.drip(.578,1.584,15,.114,.464)
return [floor.apply('Aggregate • damp',/^(Slab|Marked slab|Pavement)/),back.apply('Concrete • water streaks',/^(Shuttered concrete|Door wall)/),side.apply('Concrete • water streaks',/^Return(\.|$)/)]
