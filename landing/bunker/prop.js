import {group,link,mesh,light,patina,surface,glow,box,cyl,cord,pi,sin,cos,rnd,pick} from './studio.js'
const c=group('03 • Red bundle'),g=group('04 • Beacon')
const root=link(c,'Bundle',null,[.752,.226,.218]);root.rotation_euler=[0,0,-.765]
let steel=D.materials.get('Steel • scale'),rust=D.materials.get('Oxidized pipe')
let red=patina('Red wax paper',[[.073,.004,.003],[.43,.021,.009],[.75,.095,.034]],11,.00085,.57)
let end=patina('Rolled ends',[[.062,.004,.002],[.33,.023,.012],[.61,.071,.028]],19,.0013,.7)
let band=patina('Blackened binding',[[.005,.006,.006],[.019,.022,.021],[.065,.061,.052]],11,.0016,.58,.18)
let dull=surface('Faded foil',[.44,.285,.116],.55,.45),black=surface('Rubber',[.009,.008,.007],.62)
function shaft(name,x,z,y,len,r,m,w=0,N=56){return cyl(c,name,[x,y-len*.5,z],[x,y+len*.5,z],r,m,w,root,N)}
for(let i=0;i<7;i++){
 const a=i*pi/3,x=i===6?0:.156*cos(a),z=i===6?0:.156*sin(a),y=i===6?-.022:pick(-.014,.014)
 shaft('Paper roll '+i,x,z,y,.801,.0775,red,.005)
 for(let side of [-1,1]){
  const k=y+side*.396
  shaft('Pleated cap',x,z,k,.016,.076,end,.005)
  shaft('Rolled seam',x,z,k+side*.008,.004,.067,red,.0018)
  shaft('Paper centre',x,z,k+side*.010,.004,.059,end,.0018)
  for(let j=0;j<22;j++){
   const th=j*pi/11+pick(-.05,.05),d=pick(.037,.063)
   cord(c,'Fold',[[x+.073*cos(th),k+side*.006,z+.073*sin(th)],[x+.066*cos(th),k+side*.010,z+.066*sin(th)],[x+d*cos(th+.032),k+side*.012,z+d*sin(th+.032)]],pick(.00035,.00105),red,root)
  }
  shaft('Paper edge',x,z,y+side*.368,.004,.0778,end)
 }
}
// Rounded wrap profile following the silhouette of the art prop.
for(let y of [-.225,.225]){
 let outline=[]
 for(let j=0;j<6;j++)for(let k=0;k<=12;k++){
  let t=j*pi/3,h=t+pi*(k/12-.5)/3
  outline.push([.156*cos(t)+.082*cos(h),.156*sin(t)+.082*sin(h)])
 }
 let a=outline.length,vs=[],fs=[]
 for(let dy of [-.054,.054])for(let [x,z] of outline)vs.push([x,y+dy,z])
 for(let i=0;i<a;i++){let j=(i+1)%a;fs.push([i,i+a,j+a,j])}
 let strap=mesh(c,'Binding',vs,fs,band,root);strap.data.shade_smooth()
 let solid=strap.modifiers.new('Heavy tape','SOLIDIFY');solid.thickness=.003
 for(let dy of [-.052,-.044,.044,.052])cord(c,'Binding rib',outline.concat([outline[0]]).map(([x,z])=>[x,y+dy,z]),.00165,band,root)
 for(let dx of [-.123,.123]){
  let clasp=box(c,'Crimp',[dx,y,.204],[.068,.115,.009],steel,.004,root);clasp.rotation_euler=[0,dx>0?.524:-.524,0]
 }
}
box(g,'Lamp plate',[0,0,.217],[.217,.255,.025],steel,.009,root)
box(g,'Bakelite',[0,0,.241],[.192,.231,.033],band,.011,root)
for(let x of [-.076,.076])for(let y of [-.092,.092])cyl(g,'Fastener',[x,y,.257],[x,y,.265],.009,steel,.001,root,6)
function disk(n,z,r,h,m,w=0){return cyl(g,n,[0,0,z-h/2],[0,0,z+h/2],r,m,w,root)}
disk('Black gasket',.265,.084,.019,black,.003)
disk('Lamp rim',.279,.082,.014,steel,.003)
disk('Trim',.287,.074,.005,dull,.001)
const lens=glow('Beacon • ruby',[1,.001,.0003],8)
disk('Flasher',.338,.061,.102,lens,.021)
for(let j=0;j<9;j++)disk('Fresnel',.3+.008*j,.062,.0025,lens,.001)
for(let j=0;j<6;j++){
 let a=j*pi/3
 cord(g,'Guard',[[.071*cos(a),.071*sin(a),.28],[.071*cos(a),.071*sin(a),.362],[.063*cos(a),.063*sin(a),.38],[.041*cos(a),.041*sin(a),.393],[0,0,.396]],.0032,steel,root)
}
disk('Crown',.397,.031,.008,steel,.001)
let flash=light(g,'Pulse','POINT',[0,0,.361],[1,.002,.0006],14,.109,root)
let socket=lens.node_tree.nodes.get('Principled BSDF').inputs.get('Emission Strength')
for(let i=0;i<=5;i++)for(let [dt,k] of [[0,1],[3,.55],[6,.01],[19,.01],[22,.3]]){
 let frame=1+i*24+dt
 flash.data.energy=24*k;flash.data.keyframe_insert('energy',{frame})
 socket.default_value=.18+18*k;socket.keyframe_insert('default_value',{frame})
}
C.scene.frame_set(1);C.view_layer.update()
return {front:root.matrix_world.matmul(Vector([0,-.43,0])).toArray(),count:D.objects.length}
