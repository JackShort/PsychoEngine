import {mesh,pi,sin,cos,pick} from './studio.js'

// Build each linked mesh in a single pass. Slot 3 is the shadow material.
export function geometry(colors){
 let v=[],f=[],ids=[]
 function face(i,m){f.push(i);ids.push(m)}
 function block(x,y,z,w,h,H,m){
  let k=v.length
  for(let dz of [z,z+H])for(let [u,b] of [[-1,-1],[1,-1],[1,1],[-1,1]])v.push([x+u*w/2,y+b*h/2,dz])
  for(let i=0;i<4;i++){let j=(i+1)%4;face([k+i,k+j,k+j+4,k+i+4],m)}
  face([k+4,k+5,k+6,k+7],m);face([k+3,k+2,k+1,k],m)
 }
 function output(c,n){
  let o=mesh(c,n,v,f,colors[0])
  for(let m of colors.slice(1))o.data.materials.append(m)
  o.data.polygons.foreach_set('material_index',new Int32Array(ids));o.data.update()
  v.length=0;f=[];ids=[];return o
 }

 // Closed, tapered cross sections. Arms hang loose, reach for the wall or shield the head.
 function person(x,y,angle,pose){
  const h=pick(.94,1.07),lean=pose===2?.105:pick(-.041,.041)
  function loft(sections){
   const n=10,start=v.length
   for(let [z,cx,cy,w,d] of sections)for(let j=0;j<n;j++){
    const a=j*2*pi/n,u=cx+cos(a)*w+Math.max(0,z-.85)*lean,b=cy+sin(a)*d
    v.push([x+h*(u*cos(angle)-b*sin(angle)),y+h*(b*cos(angle)+u*sin(angle)),z*h-1.48])
   }
   for(let i=1;i<sections.length;i++)for(let j=0;j<n;j++){
    const a=start+n*(i-1)+j,b=start+n*(i-1)+(j+1)%n
    face([a,b,b+n,a+n],3)
   }
   face(Array.from({length:n},(_,i)=>start+n-1-i),3);face(Array.from({length:n},(_,i)=>v.length-n+i),3)
  }
  loft([[.77,0,0,.146,.116],[.92,0,0,.18,.146],[1.07,0,0,.149,.117],[1.32,0,.02,.212,.143],[1.422,0,.03,.227,.116],[1.49,0,.035,.105,.091],[1.55,0,.06,.068,.065]])
  loft([[1.49,0,.098,.06,.076],[1.58,0,.08,.102,.121],[1.69,0,.068,.104,.116],[1.76,0,.058,.073,.08],[1.78,0,.058,.024,.03]])
  for(let s of [-1,1]){
   const step=pose===1?.236:.133
   loft([[0,s*step,.067*s+.06,.065,.148],[.084,s*step,.067*s+.02,.069,.131],[.165,s*step,.067*s,.052,.062],[.36,.123*s,.05*s,.074,.084],[.49,.118*s,.053,.069,.073],[.79,.096*s,0,.093,.111],[.896,.092*s,0,.083,.093]])
   if(s===1&&pose===2)loft([[1.22,.286,.17,.06,.07],[1.3,.297,.158,.077,.084],[1.423,.22,.078,.083,.094],[1.57,.181,.154,.049,.053],[1.704,.098,.18,.055,.049]])
   else if(s===-1&&pose===3)loft([[1.31,-.18,0,.082,.065],[1.46,-.25,.06,.097,.086],[1.61,-.44,.118,.067,.06],[1.86,-.53,.19,.042,.042],[2.01,-.55,.184,.04,.027]])
   else loft([[.709,.284*s,.098,.033,.03],[.8,.283*s,.095,.047,.056],[.91,.275*s,.082,.043,.047],[1.101,.261*s,.024,.062,.068],[1.348,.207*s,.015,.079,.085],[1.428,.182*s,.021,.064,.062]])
  }
 }
 return {v,block,person,output}
}
