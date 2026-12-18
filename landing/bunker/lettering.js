import {group,mesh,rnd,pick,patina,link} from './studio.js'
import {glyph} from './glyphs.js'
const c=group('05 • Incised lettering')
let limestone=patina('Exposed limestone',[[.28,.266,.232],[.64,.58,.48],[.85,.82,.74]],33,.001,.84)
let shadow=D.materials.get('Pitch')
let v=[],f=[],slivers=[],chips=[]
function stroke(a,b,w){
 let [x,y]=a,dx=b[0]-x,dy=b[1]-y,L=Math.hypot(dx,dy),u=-dy/L,h=dx/L
 const n=Math.max(6,Math.round(L/.011)),i0=v.length
 for(let j=0;j<=n;j++){
  let t=j/n,taper=Math.min(1,t*6,(1-t)*5)
  let r=w*(.055+taper*pick(.65,1.18)),offset=pick(-.15,.15)*r
  let p=(k,z)=>[x+dx*t+u*(offset+k*r),y+dy*t+h*(offset+k*r),z]
  let k=v.length
  v.push(p(-1,.004),p(1,.004),p(0,-.006))
  if(j)for(let m=0;m<3;m++){let q=(m+1)%3;f.push([k-3+m,k+m,k+q],[k-3+m,k+q,k-3+q])}
  if(j&&j<n){
    for(let side of [-1,1]){
     let a=p(pick(.59,.79)*side,.00023),b=p(pick(.75,1.46)*side,.00018)
     let i=slivers.length;slivers.push(a,b,[a[0]+dx/n*pick(.6,2),a[1]+dy/n*pick(.6,2),.0002]);chips.push([i,i+1,i+2])
    }
  }
 }
 let k=v.length-3;f.push([i0,i0+1,i0+2],[k,k+2,k+1])
}
for(let [word,y0,w,h,x0] of [['SCROLL',.115,.212,.448,-1.16],['DOWN',-.401,.281,.443,-1.108]]){
 let x=x0
 for(let ch of word){
  let y=y0+pick(-.024,.02),H=h*pick(.945,1.07),W=ch==='W'?w*1.15:w
  for(let path of glyph[ch]){
    let pts=path.map(([a,b])=>[x+W*.89*a+.047*b,y+H*b+.066*(x+.45)])
    for(let i=1;i<pts.length;i++){
     let a=pts[i-1],b=pts[i],dx=b[0]-a[0],dy=b[1]-a[1],l=Math.hypot(dx,dy)
     let at=(t,s)=>[a[0]+dx*t-dy/l*s,a[1]+dy*t+dx/l*s]
     stroke(at(-.014/l,0),at(1+.02/l,0),pick(.016,.024))
     if(l>.08)for(let j of [-1,1])stroke(at(pick(-.18,.22),pick(.006,.017)*j),at(pick(.72,1.18),pick(.009,.025)*j),pick(.002,.0058))
    }
  }
  x+=W
 }
}
let cut=mesh(c,'Hand lettering • cutter',v,f,limestone)
cut.hide_render=true;cut.display_type='WIRE';cut.hide_set(true)
let slab=D.objects.get('Marked slab');slab.data.materials.append(limestone)
let carve=slab.modifiers.new('SCROLL DOWN • intaglio','BOOLEAN');carve.operation='DIFFERENCE';carve.object=cut;carve.solver='EXACT';carve.use_self=true;carve.material_mode='TRANSFER'
mesh(c,'Burr • broken edges',slivers,chips,limestone)
C.view_layer.update()
return {faces:slab.evaluated_get(C.evaluated_depsgraph_get()).data.polygons.length}
