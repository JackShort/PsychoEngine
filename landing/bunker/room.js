import {group,link,aim,light,patina,surface,box,cyl,cord,pi,rnd,pick} from './studio.js'
const s=C.scene
s.frame_end=121;s.render.engine='CYCLES';s.cycles.samples=64;s.cycles.use_denoising=true;s.cycles.max_bounces=5
s.view_settings.view_transform='AgX';s.view_settings.look='AgX - Medium High Contrast'
s.world=D.worlds.new('Light well');s.world.color=[.014,.019,.025]
const house=group('01 • Sublevel'),mach=group('02 • Services'),rig=group('08 • Photography')
let cam=link(rig,'Floor • 43mm',D.cameras.new('Prime'),[0,-2.28,3.35]);cam.data.lens=43;aim(cam,[0,0,0]);s.camera=cam
const floor=patina('Aggregate • damp',[[.024,.027,.027],[.155,.158,.147],[.33,.31,.27]],3.4,.013,.82)
const wall=patina('Concrete • water streaks',[[.018,.021,.016],[.098,.105,.093],[.255,.25,.203]],4,.011,.86,0,[2,2,.33])
const steel=patina('Steel • scale',[[.008,.012,.014],[.054,.065,.063],[.21,.19,.16]],11,.002,.51,.77)
const rusty=patina('Oxidized pipe',[[.013,.02,.018],[.093,.046,.022],[.36,.124,.034]],7,.003,.73,.49)
const tar=surface('Pitch',[.01,.012,.011],.85)
box(house,'Subfloor',[0,0,-.137],[6,6,.09],tar)
const xs=[-3,-1.23,.305,1.45],ys=[-3,-.60,.805,1.095]
for(let i=0;i<3;i++)for(let j=0;j<3;j++){
 let x=xs[i],y=ys[j],dx=xs[i+1]-x,dy=ys[j+1]-y
 box(house,i===1&&j===1?'Marked slab':'Slab', [x+dx/2,y+dy/2,-.05],[dx-.006,dy-.006,.1],floor,.005)
}
for(let i=0;i<5;i++){
 let x=1.46-(i+.5)*.907
 box(house,'Shuttered concrete',[x,1.19,1.21],[.904,.2,2.5],wall,.004)
 box(house,'Skirting',[x,1.057,.059],[.903,.073,.118],wall,.006)
 box(house,'Return',[1.55,x-.405,1.21],[.2,.904,2.5],wall,.004)
 box(house,'Return kick',[1.417,x-.405,.059],[.073,.903,.118],wall,.005)
 for(let z of [.194,.71])for(let a of [-.327,.327]){
  cyl(house,'Tie hole',[x+a,1.091,z],[x+a,1.089,z],.015,tar)
 }
}
for(let i=0;i<2;i++){
 let z=.172+i*.155,r=i?.057:.033
 function line(n,a,b,rad,m,w=0,N=48){return cyl(mach,n,[a,.907,z],[b,.907,z],rad,m,w,null,N)}
 line('Service pipe',-3,1.45,r,i?rusty:steel,.002)
 for(let x of [-1.49,-.79,.34,1.17]){
   line('Ferrule',x-.052,x+.052,r+.009,steel,.003)
   for(let side of [-1,1]){
    let k=x+side*.042
    line('Collar',k-.009,k+.009,r+.015,rusty,.002)
   }
   box(mach,'Saddle',[x,1.009,z],[.05,.165,.051],steel,.004)
 }
}
for(let x of [-1.15,.85]){
 for(let dx of [-.016,.016])cyl(mach,'Flange',[x+dx-.014,.907,.327],[x+dx+.014,.907,.327],.102,rusty,.003)
 for(let j=0;j<8;j++){
  let a=pi*j/4,y=.907+.082*Math.cos(a),z=.327+.082*Math.sin(a)
  cyl(mach,'Stud',[x-.04,y,z],[x+.04,y,z],.011,steel,.001,null,6)
 }
}
for(let y of [.64,.355]){
 cyl(mach,'Riser',[1.302,y,0],[1.302,y,2],.066,rusty,.003)
 for(let z of [.035,.095,.54])cyl(mach,'Socket',[1.302,y,z-.024],[1.302,y,z+.024],.086,steel,.004)
}
for(let j=0;j<3;j++){
 let path=[]
 for(let i=0;i<110;i++){let t=i/109;path.push([1.31-.082*j+.045*Math.sin(9*t+j),.54-2.2*t,.017+j*.003+.25*Math.exp(-15*t)])}
 cord(mach,'Abandoned cable',path,.014,tar)
}
let key=light(rig,'Cold daylight','AREA',[-1.9,-.38,2.23],[.69,.835,1],158,1.03)
aim(key,[-.28,.28,0])
let fill=light(rig,'Bounce','AREA',[.25,-1.9,1.41],[.52,.69,.87],35,1.33);aim(fill,[.48,.2,.07])
let rim=light(rig,'Emergency spill','AREA',[.65,.76,1.45],[1,.58,.31],35,.68);aim(rim,[.7,.08,0])
return {objects:D.objects.length}
