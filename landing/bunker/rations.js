import {group,link,box,cyl,cord,pi,patina,surface} from './studio.js'
const c=group('19 • Emergency provisions')
const old=Array.from(D.objects).filter(o=>o.name.startsWith('Packing crate'))
if(old.length!==5)throw new Error('Expected the five original packing crates')
for(const obj of old){
  for(let child of Array.from(obj.children))D.objects.remove(child,{do_unlink:true})
  D.objects.remove(obj,{do_unlink:true})
}
for(let obj of Array.from(D.objects))if(obj.name.startsWith('Splintered board'))D.objects.remove(obj,{do_unlink:true})
let steel=D.materials.get('Steel • scale'),tar=D.materials.get('Pitch')
let tin=patina('Tinplate',[[.03,.034,.028],[.25,.26,.24],[.54,.54,.5]],16,.00052,.47,.74)
let skin=patina('Provision cases • chipped grey enamel',[[.024,.025,.02],[.105,.138,.11],[.215,.246,.19]],6,.0018,.61,.41,[1,1,1.8])
let lettering=patina('Stencilled bone white',[[.037,.039,.035],[.52,.55,.48],[.72,.715,.644]],33,.00012,.81)
function stencil(parent,txt,pos,size,side=false,mat=lettering){
 const d=D.curves.new('Stencil','FONT');d.body=txt;d.align_x='CENTER';d.align_y='CENTER'
 d.size=size;d.extrude=.00035;d.offset=size*.012
 let o=link(c,txt,d,pos,mat,parent);o.rotation_euler=[pi/2,0,side?pi/2:0];return o
}
function locker(n,p,angle,open){
 const root=link(c,n,null,p);root.rotation_euler[2]=angle
 const B=(name,p,s,m,b=.003,parent=root)=>box(c,name,p,s,m,b,parent)
 B('Case floor',[0,0,.036],[.96,.646,.062],skin,.014)
 B('Liner',[0,0,.062],[.889,.576,.017],tar)
 for(let side of [-1,1]){
  B('Front shell',[0,side*.304,.208],[.956,.037,.365],skin,.009)
  B('Pressed end',[side*.462,0,.209],[.037,.611,.369],skin,.009)
  for(let z of [.033,.363]){
   B('Folded lip',[0,side*.324,z],[.973,.019,.028],steel,.004)
   B('Folded lip',[side*.482,0,z],[.017,.642,.028],steel,.004)
  }
  for(let k of [-1,1]){
   B('Corner guard',[side*.455,k*.326,.199],[.058,.018,.371],steel)
   B('Corner guard',[side*.483,k*.293,.199],[.017,.076,.371],steel)
   B('Foot',[side*.421,k*.264,.009],[.078,.078,.018],tar)
   for(let z of [.066,.335])cyl(c,'Rivet',[side*.454,k*.331,z],[side*.454,k*.34,z],.008,tin,.002,root,12)
   B('Pressed rib',[side*.485,k*.198,.206],[.024,.045,.258],skin,.01)
   B('Flute',[side*.378,k*.323,.193],[.037,.022,.229],skin,.009)
  }
  B('Handgrip recess',[side*.482,0,.251],[.009,.265,.1],steel,.004)
  let x=side*.512
  cord(c,'Carry handle',[[x,-.094,.267],[x,-.094,.18],[x,-.076,.166],[x,.076,.166],[x,.094,.18],[x,.094,.267]],.011,tin,root)
  B('Handgrip',[x,0,.166],[.033,.149,.033],tar,.012)
  B('Hasp base',[side*.306,-.342,.316],[.085,.021,.115],steel,.004)
  B('Toggle',[side*.306,-.357,.323],[.042,.012,.075],tin,.003)
  cyl(c,'Cross pin',[side*.306-.035,-.369,.295],[side*.306+.035,-.369,.295],.007,tin,0,root,12)
  if(!open)B('Catch',[side*.306,-.348,.381],[.036,.023,.069],steel,.003)
 }
 const lid=link(c,n+' • lid',null,[0,.318,.389],null,root)
 B('Pressed lid',[0,-.318,.032],[.981,.67,.064],skin,.011,lid)
 B('Gasket',[0,-.318,.001],[.931,.592,.012],tar,.006,lid)
 B('Inside of lid',[0,-.318,-.002],[.886,.55,.015],skin,.006,lid)
 for(let j=-2;j<=2;j++)B('Lid channel',[0,-.318+j*.109,.065],[.803,.037,.02],skin,.009,lid)
 if(open){
  lid.rotation_euler[0]=-1.774
  const note=B('Packing manifest',[.198,-.337,-.013],[.234,.328,.002],lettering,0,lid)
  for(let i=0;i<12;i++)B('Ledger',[.19,-.453+i*.021,-.015],[i%3===0?.133:.191,.005,.001],steel,0,lid)
  B('Lid pocket',[-.182,-.318,-.014],[.341,.228,.017],steel,.007,lid)
  for(let i=0;i<3;i++)B('Lid tab',[-.25+i*.074,-.33,-.032],[.031,.18,.028],skin,.004,lid)
 }
 stencil(root,'RATIONS',[0,-.324,.222],.131)
 stencil(root,'FIELD  /  12 MEALS',[0,-.324,.122],.044)
 stencil(root,'R - 04',[.482,0,.09],.059,true)
 return root
}
locker('Field case A',[-2.03,.63,0],.344,false)
locker('Field case B',[-2.045,.63,.454],.237,true)
locker('Pillaged case',[-2.26,-.585,0],.298,true)
locker('Store L',[-2.168,4.931,0],.16,false)
locker('Store R',[2.139,5.23,0],-.25,false)
C.view_layer.update()
return {objects:c.objects.length}
