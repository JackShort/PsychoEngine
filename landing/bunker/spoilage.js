import {group,link,mesh,box,cyl,cord,patina,surface,light,aim,pi,sin,cos,rnd,pick} from './studio.js'
const c=group('20 • Abandoned meals')
const mat=n=>D.materials.get(n),tin=mat('Tinplate'),tar=mat('Pitch'),steel=mat('Steel • scale'),paper=mat('Stencilled bone white'),rust=mat('Oxidized pipe')
const label=patina('Water-damaged label',[[.036,.023,.014],[.28,.236,.171],[.507,.446,.358]],18,.0005,.74)
const red=surface('Faded print',[.103,.014,.009],.74),green=surface('Bottle ink',[.016,.046,.032],.65)
const rot=patina('Spoiled fruit',[[.014,.006,.003],[.116,.038,.011],[.361,.152,.038]],21,.003,.52)
const mould=patina('Grey-green mould',[[.014,.025,.014],[.105,.174,.111],[.352,.404,.317]],48,.0023,.94)
const fuzz=patina('Mould edge',[[.084,.098,.08],[.434,.466,.39],[.667,.681,.612]],113,.0014,.99)
const crust=patina('Mouldy loaf',[[.029,.021,.007],[.238,.125,.058],[.461,.331,.237]],27,.004,.84)
const foil=patina('Dull foil',[[.032,.037,.035],[.128,.135,.12],[.473,.484,.438]],44,.002,.52,.63)
let front=D.objects.get('Pillaged case'),back=D.objects.get('Field case B'),lid=D.objects.get('Pillaged case • lid')
front.location=[-2.187,-.52,0];front.rotation_euler[2]=.195
lid.parent=null;lid.location=[-2.79,-.485,.02];lid.rotation_euler=[-1.62,0,-pi/2]
D.objects.get('RATIONS.001').data.body='RESERVE'
D.objects.get('FIELD  /  12 MEALS.001').data.body='LOT   071    /    08'
D.objects.get('RATIONS.002').data.body='MEALS'
D.objects.get('RATIONS.003').data.body='R - 04'
function lump(name,p,r,m,parent,rag=.105,N=12){
 let v=[],f=[]
 for(let i=0;i<=7;i++){
  const a=pi*i/7
  for(let j=0;j<N;j++){
   const b=2*pi*j/N,s=1+pick(-rag,rag)
   v.push([r[0]*s*cos(b)*sin(a),r[1]*s*sin(b)*sin(a),r[2]*(i===0||i===7?1:s)*cos(a)])
   if(i>0){let k=i*N+j,l=i*N+(j+1)%N;f.push([k-N,k,l,l-N])}
  }
 }
 let o=mesh(c,name,v,f,m,parent);o.location=p;o.data.shade_smooth();return o
}
function colony(root,x,y,z,r){
 lump('Pale bloom',[x,y,z],[r*1.15,r,.47*r],fuzz,root,.243)
 lump('Mildew',[x,y,z+.29*r],[r*.88,r*.83,r*.36],mould,root,.32)
}
function bread(root,p,a,size=1){
 let o=link(c,'Rotted loaf',null,p,null,root);o.rotation_euler[2]=a;o.scale=[size,size,size]
 lump('Stale crust',[0,0,.064],[.151,.088,.072],crust,o,.135,24)
 for(let i=0;i<21;i++){
  let a=pick(0,2*pi),d=pick(.18,1.5)
  colony(o,.138*cos(a)*sin(d),.081*sin(a)*sin(d),.065+.065*cos(d),pick(.009,.036))
 }
}
function can(parent,p,a,open,lying=false,h=.184){
 let root=link(c,'Ration tin',null,p,null,parent);root.rotation_euler=[lying?pi/2:0,0,a]
 let r=.071
 function barrel(n,z,rad,len,m,w=0){return cyl(c,n,[0,0,z-len/2],[0,0,z+len/2],rad,m,w,root,32)}
 barrel('Steel tin',h*.5,r,h,tin,.002)
 let ink=rnd()>.5?green:red
 barrel('Paper label',h*.53,r+.00075,h*.68,label)
 for(let z of [.23,.31,.783])barrel('Print',h*z,r+.001,z===.23?.018:.004,ink)
 for(let z of [.005,h-.005]){
  barrel('Rolled lip',z,r+.003,.009,tin,.002)
  barrel('Oxide',z+(z<.01?.008:-.008),r+.0007,.003,rust)
 }
 for(let j=0;j<3;j++){
  const text=D.curves.new('Label','FONT');text.body=['BEEF','PEAS','SOUP'][j];text.size=.019;text.extrude=.0002;text.align_x='CENTER';text.align_y='CENTER'
  const b=j*2*pi/3
  let o=link(c,'Tin label',text,[.073*sin(b),-.073*cos(b),h*.56],ink,root);o.rotation_euler=[pi/2,0,b]
 }
 if(!open){barrel('Concentric press',h,.052,.003,steel);barrel('Lid',h+.0015,.047,.003,tin);return}
 barrel('Open mouth',h+.0006,.066,.002,tar)
 let lid=link(c,'Peeled tab',null,[0,.065,h],null,root);lid.rotation_euler[0]=-1.216
 cyl(c,'Bent lid',[0,-.065,0],[0,-.065,.003],.064,tin,0,lid,32)
 cyl(c,'Inner ridge',[0,-.065,.003],[0,-.065,.004],.049,steel,0,lid,32)
 for(let j=0;j<14;j++){
   let t=pick(0,2*pi),d=pick(.001,.052)
   lump('Caked food',[d*cos(t),d*sin(t),h+.003],[.023,.015,pick(.011,.027)],j%4?rot:mould,root,.21,8)
   if(j%4===0)colony(root,d*cos(t),d*sin(t),h+.023,.018)
 }
}
for(let root of [front,back]){
 box(c,'Divider',[0,0,.148],[.874,.55,.149],tar,.005,root)
 for(let i=0;i<4;i++)for(let j=0;j<2;j++){
  if(i===3&&j===0)continue
  can(root,[-.348+.159*i,-.052+.172*j,.225],pick(-.53,.53),i===2&&j===1,false,pick(.172,.201))
 }
 bread(root,[.289,.053,.281],-.609,1.16)
 for(let i=0;i<3;i++)lump('Blackened fruit',[.183+.092*i,-.146,.274],[.051,.054,.056],i===1?mould:rot,root)
}
can(null,[-1.531,-.096,0],.537,true)
can(null,[-1.685,-.77,.074],.452,true,true)
can(null,[-1.314,.321,.074],1.26,false,true)
can(null,[-1.326,1.284,0],-.532,false)
can(null,[-.827,1.721,.074],2.279,false,true)
can(null,[1.31,2.384,.074],-1.01,false,true)
bread(null,[-1.198,-.881,.003],-.27,.96)
bread(null,[-1.397,.106,.004],.21,.75)
for(let i=0;i<5;i++){
 let x=[-1.707,-1.56,-1.035,-1.53,-1.224][i],y=[-.391,-.554,.563,-.943,1.106][i]
 lump('Sunken apple',[x,y,.058],[.072,.065,.059],rot,null,.207)
 for(let j=0;j<6;j++)colony(null,x+pick(-.027,.031),y+pick(-.039,.011),.105,pick(.007,.025))
}
for(let [x,y] of [[-1.54,-.996],[-1.55,-.218],[-1.071,.644],[-1.251,-.914],[-1.38,1.285]]){
 for(let j=0;j<39;j++){
  let a=pick(0,pi*2),d=pick(.012,.186),r=.003+.022*rnd()**2
  lump('Rancid crumbs',[x+cos(a)*d,y+.513*sin(a)*d,.42*r],[r,.82*r,.56*r],j%5===0?mould:j%7===0?crust:rot,null,.33,6)
 }
}
for(let [x,y,a] of [[-1.99,-.998,-.356],[-1.521,.448,.866],[-.831,.916,.385],[-1.61,-.289,-.24],[-1.126,1.391,1.33]]){
 let v=[],f=[],indices=[]
 for(let j=0;j<=14;j++){
  let len=.126+pick(-.018,.011)
  for(let i=0;i<=14;i++){
   let u=(i/7-1)*len,h=(j/7-1)*.079,k=v.length
   v.push([x+u*cos(a)-h*sin(a),y+u*sin(a)+h*cos(a),.002+pick(.001,.014)+.036*sin(i*pi/14)*sin(j*pi/14)])
   if(i*j){f.push([k-16,k-15,k,k-1]);indices.push(i===1||i===14?1:j===4||j===10?2:0)}
  }
 }
 let wrap=mesh(c,'Torn field packet',v,f,label);wrap.data.materials.append(foil);wrap.data.materials.append(green);wrap.data.polygons.foreach_set('material_index',indices)
}
let l=light(c,'Cold reflection • supplies','AREA',[-.984,-1.36,1.476],[.634,.774,.811],13,1.32);aim(l,[-2.2,.071,.364])
return {objects:c.objects.length}
