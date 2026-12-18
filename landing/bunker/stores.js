import {group,link,mesh,aim,light,patina,surface,glow,box,cyl,cord,pi,sin,cos,pick,rnd} from './studio.js'
const c=group('14 • Disused stores'),g=group('15 • Power cut')
const mat=n=>D.materials.get(n),steel=mat('Steel • scale'),olive=mat('Flaking olive enamel'),tar=mat('Pitch'),rust=mat('Oxidized pipe'),ochre=mat('Ochre'),chalk=mat('Bone paint')
let pine=patina('Dusty pine',[[.017,.011,.007],[.154,.089,.039],[.323,.242,.119]],5,.002,.78,0,[1.4,1.4,22])
let canvas=patina('Worn canvas',[[.018,.021,.012],[.109,.113,.073],[.259,.231,.159]],7,.004,.89)
function crate(x,y,z,a,broken){
 let root=link(c,'Packing crate',null,[x,y,z]);root.rotation_euler[2]=a
 for(let side of [-1,1]){
  for(let j=0;j<5;j++){
   if(!broken||j!==3||side===1)box(c,'Tongue and groove',[0,side*.315,.071+j*.12],[.839,.039,.117],pine,.0025,root)
   box(c,'End slat',[side*.435,0,.071+j*.12],[.035,.668,.117],pine,.002,root)
   if(!broken||j<3)box(c,'Lid',[0,-.26+j*.13,.621],[.863,.125,.024],pine,.003,root)
  }
  for(let k of [-1,1]){
   box(c,'Upright',[k*.375,side*.36,.327],[.089,.05,.645],pine,.004,root)
   box(c,'Hoop',[k*.273,side*.34,.332],[.035,.013,.646],steel,.002,root)
   box(c,'Top strap',[k*.273,0,.64],[.035,.68,.012],steel,.002,root)
   for(let t of [.078,.56])cyl(c,'Nail',[k*.375,side*.38,t],[k*.375,side*.391,t],.011,steel,.001,root,10)
  }
  for(let t of [.055,.602])box(c,'Rail',[0,side*.368,t],[.733,.048,.085],pine,.004,root)
  let plank=box(c,'Diagonal brace',[side===-1&&broken?.169:0,side*.36,.322],[side===-1&&broken?.367:.743,.045,.077],pine,.003,root)
  plank.rotation_euler[1]=side*.584
 }
}
crate(-2.06,.55,0,.13,false);crate(-2.115,.58,.654,-.079,true);crate(-1.887,-.399,0,-.48,true)
crate(-2.15,4.828,0,.21,false);crate(2.168,5.32,0,-.34,false)
for(let j=0;j<6;j++){
 let plank=box(c,'Splintered board',[pick(-2.14,-1.42),pick(.88,1.667),.018+j*.012],[pick(.35,.78),.094,.026],pine,.003);plank.rotation_euler=[pick(-.09,.09),.035,pick(-.85,.72)]
}
for(let i=0;i<2;i++){
 let x=i?1.94:-1.945,y=i?3.286:2.77
 for(let sx of [-1,1])for(let sy of [-1,1]){
  let a=x+sx*.415,b=y+sy*.956
  cyl(c,'Bunk post',[a,b,.004],[a,b,1.606],.024,steel)
  cyl(c,'Foot',[a,b,0],[a,b,.065],.042,rust,.004)
  for(let z of [.335,1.197,1.554]){
   if(sx===1)cyl(c,'End rail',[x-.421,b,z],[x+.421,b,z],.024,steel)
   if(z<1.4&&sy===1)box(c,'Frame',[a,y,z],[.051,1.939,.091],olive,.008)
  }
 }
 for(let z of [.352,1.219]){
   for(let j=0;j<18;j++)box(c,'Slat',[x,y-.88+.103*j,z],[.794,.062,.024],steel,.004)
   if(z<1&&i===1||z>1&&i===0){
    let o=box(c,'Abandoned mattress',[x,y,z+.081],[.78,1.871,.138],canvas,.059)
    for(let sy of [-1,1])cord(c,'Piping',[[x+sy*.391,y-.896,z+.105],[x+sy*.391,y+.896,z+.105]],.004,canvas)
   }
 }
}
let panel=link(g,'Fuse cabinet',null,[1.443,-.163,1.34]);panel.rotation_euler[2]=-pi/2
for(let i=0;i<2;i++){
 const root=i?panel:link(g,'Switchgear',null,[-1.836,6.233,1.37])
 box(g,'Cabinet',[0,0,0],[.682,.184,.838],olive,.017,root)
 box(g,'Reveal',[0,-.105,0],[.601,.062,.771],tar,.01,root)
 for(let k=0;k<5;k++)for(let j=0;j<3;j++){
  let x=-.177+.177*j,z=.25-k*.131
  box(g,'Breaker',[x,-.139,z],[.129,.039,.092],steel,.005,root)
  let l=box(g,'Handle',[x,-.175,z],[.071,.052,.016],rnd()<.13?ochre:tar,.004,root);l.rotation_euler[0]=pick(-.5,.51)
 }
 for(let k=0;k<4;k++){
  let x=-.186+.123*k
  cyl(g,'Steel conduit',[x,0,.418],[x,0,1.56],.025,steel,0,root)
  for(let z of [.44,.791])cyl(g,'Conduit socket',[x,0,z],[x,0,z+.045],.038,rust,.002,root)
  cord(g,'Loose cord',[[x,0,-.401],[x,-.057,-.497],[x-.062,-.061,-.568],[x-.163,-.061,-.631],[x-.353,-.059,-.682],[x-.37,-.063,-.77],[x-.311,-.065,pick(-1.28,-.933)]],.011,tar,root)
 }
}
// A bright barred vent breaks up the left wall
let vent=glow('Overcast sky',[.58,.85,1],4.9)
box(g,'Air intake',[-2.755,2.47,1.54],[.12,1.48,.44],steel,.009)
box(g,'Light well',[-2.673,2.47,1.54],[.05,1.362,.343],vent,.012)
for(let k=0;k<14;k++)box(g,'Vent bar',[-2.632,1.842+k*.096,1.54],[.051,.031,.374],tar,.004)
for(let k=0;k<4;k++){
 let fin=box(g,'Vent fin',[-2.596,2.47,1.396+.096*k],[.133,1.462,.024],olive,.003);fin.rotation_euler[1]=.22
}
let l=D.objects.get('Vent daylight');l.location=[-2.433,2.46,1.62];l.data.energy=91;l.data.shape='RECTANGLE';l.data.size_y=.34;aim(l,[.58,3,.13])
for(let j=0;j<3;j++){
 let path=[]
 for(let i=0;i<105;i++){
  let t=i/104
  path.push([-2.68+2.93*t+.237*sin(t*11+j*.42),4.389-3.368*t+.513*sin(t*7+j*.4),.018+.49*Math.exp(-28*t)])
 }
 cord(g,'Old cable',path,.016,tar)
}
return {objects:D.objects.length}
