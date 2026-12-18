import {group,link,mesh,aim,light,patina,surface,glow,box,cyl,cord,pi,sin,cos,pick,rnd} from './studio.js'
const c=group('10 • Shelter'),h=group('11 • Pressure door'),p=group('12 • Conduit'),g=group('13 • Fixtures')
const mat=n=>D.materials.get(n)
const wall=mat('Concrete • water streaks'),floor=mat('Aggregate • damp'),steel=mat('Steel • scale'),rust=mat('Oxidized pipe'),tar=mat('Pitch')
const cam=link(c,'Shelter • entrance',D.cameras.new('Wide prime'),[-.055,-2.54,1.57]);cam.data.lens=17.5;cam.data.shift_y=-.045;aim(cam,[-.05,3,.22]);C.scene.camera=cam
const olive=patina('Flaking olive enamel',[[.015,.021,.018],[.076,.103,.077],[.205,.204,.151]],4.5,.002,.58,.39,[1.6,1.6,.6])
const ochre=patina('Ochre',[[.057,.035,.014],[.43,.265,.057],[.73,.455,.115]],11,.0014,.67,.12)
const chalk=patina('Bone paint',[[.064,.064,.057],[.48,.454,.36],[.73,.687,.58]],12,.002,.79)
for(const o of Array.from(D.collections.get('01 • Sublevel').objects)){
 if(/^(Shuttered|Skirting|Tie hole)/.test(o.name))o.location.y+=5.22
 if(/^Return/.test(o.name)&&o.location.y<-.73)D.objects.remove(o,{do_unlink:true})
}
for(const o of D.collections.get('02 • Services').objects){
 if(!/^(Riser|Socket|Abandoned)/.test(o.name))o.location.y+=5.22
 if(o.name.startsWith('Riser')){o.scale.z=1.45;o.location.z=1.45}
}
for(let x of [-2.99,2.99]){
 box(c,'Footing',[x,1.8,.125],[.22,9.2,.25],wall,.012)
 for(let i=0;i<6;i++)box(c,'Poured wall',[x,5.57-1.5*i,1.48],[.18,1.495,3.04],wall,.009)
}
box(c,'Main soffit',[0,2,3.055],[6,9,.19],wall,.011)
box(c,'Emergency return',[2.25,.99,1.46],[1.6,.205,2.96],wall,.007)
box(c,'Entrance pillar',[1.55,.125,2.695],[.2,1.85,.57],wall,.007)
box(c,'Door wall',[0,6.54,1.49],[6,.28,3.1],wall,.009)
box(c,'Upper bulkhead',[0,6.36,2.71],[6,.15,.59],wall,.007)
box(c,'Subgrade',[0,4,-.162],[6,6,.14],tar)
for(let i=0;i<5;i++)for(let j=0;j<5;j++){
 let x=-3.045+i*1.53,y=1.095+j*1.31
 box(c,'Pavement',[x+.765,y+.655,-.05],[1.522,1.302,.1],floor,.007)
}
box(c,'Under stairs',[2.26,-.98,-.05],[1.6,4.14,.1],floor,.009)
for(let y of [1.25,3.57,5.92]){
 box(c,'Spanning rib',[0,y,2.853],[5.88,.28,.252],wall,.017)
 for(let side of [-1,1]){
  box(c,'Pier',[side*2.81,y,1.43],[.29,.286,2.86],wall,.018)
  let brace=box(c,'Haunch',[side*2.553,y,2.567],[.275,.275,.874],wall,.018)
  brace.rotation_euler[1]=-side*.785
  box(c,'Steel base',[side*2.78,y,.199],[.36,.365,.398],steel,.009)
 }
}
// Twin banks of overhead lines and hanging cross brackets
for(let side of [-1,1])for(let i=0;i<4;i++){
 let x=side*(1.48+i*.238),z=2.58-i*.021,r=[.043,.115,.067,.054][i]
 cyl(p,'Feed',[x,-1,z],[x,6.25,z],r,i===1?rust:steel)
 for(let y of [1.27,2.73,3.54,4.995,5.93]){
  cyl(p,'Pipe collar',[x,y-.05,z],[x,y+.05,z],r+.016,steel,.003)
  if(i===0){
   box(p,'Suspension',[side*1.844,y,2.402],[1.04,.058,.051],steel,.004)
   for(let u of [1.365,2.31])cyl(p,'Drop rod',[side*u,y,2.38],[side*u,y,2.95],.011,rust)
  }
 }
}
for(let j=0;j<5;j++){
 let path=[]
 for(let i=0;i<95;i++){
  let t=i/94
  path.push([-1.54+3.16*t,3.745+.53*j+.24*sin(t*5+j),2.49-(.24+.046*j)*sin(pi*t)+.056*sin(2*pi*t+j)])
 }
 cord(p,'Slack cable',path,.011+.003*j,tar)
}
for(let i=0;i<4;i++){
 let z=1.77+.135*i
 cyl(p,'Left return',[-2.595,-2,z],[-2.595,6.14,z],i===1?.061:.033,i===1?rust:steel)
 for(let y of [.28,1.25,2.39,3.57,5.1,5.92])cyl(p,'Joint',[-2.595,y-.041,z],[-2.595,y+.041,z],i===1?.076:.046,steel,.003)
}
// Far steel pressure hatch, external dogs, wheel and recessed vision port
let X=-.24
function door(n,x,y,z,w,d,l,m,b=.008){return box(h,n,[X+x,y,z],[w,d,l],m,b)}
door('Seal',0,6.05,1.21,1.89,.23,2.42,tar,.095)
door('Jamb',0,5.917,1.216,1.8,.13,2.41,steel,.07)
door('Gasket',0,5.842,1.163,1.535,.038,2.259,tar,.018)
door('Hatch',0,5.802,1.151,1.47,.094,2.2,olive,.045)
for(let x of [-.626,.626]){
 door('Stiffener',x,5.722,1.15,.065,.073,2.11,steel)
 for(let z of [.225,.66,1.11,1.63,2.04]){
  door('Crossbar',x/2,5.725,z,.594,.06,.046,olive)
  cyl(h,'Latch pin',[X+x,5.671,z],[X+x,5.63,z],.036,steel,.004,null,6)
  door('Dog',x*1.102,5.66,z,.314,.051,.071,rust)
 }
 for(let z of [.37,1.84])cyl(h,'Hinge',[X+x*1.155,5.689,z-.132],[X+x*1.155,5.689,z+.132],.063,steel,.007)
}
door('Inspection port',0,5.72,1.824,.56,.054,.241,steel,.019)
door('Dark glass',0,5.689,1.824,.462,.014,.164,tar)
for(let x of [-.175,-.088,0,.088,.175])door('Grille',x,5.67,1.822,.011,.019,.18,steel,.003)
cyl(h,'Hub',[X,5.77,1.104],[X,5.492,1.104],.094,steel,.015)
let wheel=[]
for(let i=0;i<=90;i++){
 let a=i*pi/45,v=[X+.332*cos(a),5.53,1.104+.332*sin(a)];wheel.push(v)
 if(i%15===0)cyl(h,'Spoke',[X,5.53,1.104],v,.018,steel)
}
cord(h,'Wheel',wheel,.032,ochre)
for(let side of [-1,1]){
 door('Warning strip',side*.935,5.92,1.223,.116,.062,2.45,tar)
 for(let i=0;i<11;i++){
  let b=door('Diagonal',side*.935,5.882,.084+i*.225,.134,.014,.105,ochre,.002)
  b.rotation_euler[1]=side*.46
 }
}
function text(n,body,pt,size,m){
 let d=D.curves.new(n,'FONT');d.body=body;d.size=size;d.align_x='CENTER';d.align_y='CENTER';d.extrude=.0009
 const o=link(h,n,d,pt,m);o.rotation_euler[0]=pi/2;return o
}
text('Sector','04',[1.608,6.283,1.398],1.03,chalk)
text('Designation','S E C T O R',[1.608,6.282,1.925],.141,ochre)
door('Drain',0,5.36,.003,2.4,.34,.006,tar,.001)
for(let x=-1.16;x<=1.16;x+=.046)door('Louver',x,5.36,.008,.017,.32,.012,steel,.002)
const amber=glow('Sodium',[1,.369,.083],13),fluor=glow('Fluorescent',[.59,.84,1],6)
for(let y of [2.56,4.89]){
 box(g,'Ballast',[0,y,2.709],[.435,1.46,.093],steel,.014)
 for(let x of [-.15,.15])for(let k of [-.54,.54])cyl(g,'Chain',[x,y+k,2.687],[x,y+k,2.972],.008,steel)
 for(let x of [-.09,.09])cyl(g,'Tube',[x,y-.674,2.631],[x,y+.674,2.631],.029,y>3?fluor:tar)
 if(y>3){let l=light(g,'Failing tubes','AREA',[0,y,2.57],[.57,.79,1],72,.49);l.data.shape='RECTANGLE';l.data.size_y=1.28}
}
box(g,'Exit hood',[X,5.969,2.526],[.78,.33,.171],steel,.013)
box(g,'Exit lamp',[X,5.784,2.499],[.61,.053,.067],amber,.019)
light(g,'Exit spill','POINT',[X,5.59,2.402],[1,.39,.127],34,.23)
let l=light(g,'Vent daylight','AREA',[-2.34,1.68,2.18],[.47,.74,1],115,1.15);aim(l,[.1,2.93,0])
let b=light(g,'Return light','AREA',[2.35,3.7,2.34],[.44,.67,.89],44,1.32);aim(b,[1.45,3,0])
return {objects:D.objects.length}
