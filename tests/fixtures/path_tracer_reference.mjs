// What the light in three rows of path-tracer.venom must be, worked out apart
// from the engine: rays go evenly over the hemisphere from every surface and
// find the lamp by chance, so nothing here shares the path tracer's shortcuts.
// The surface is a Lambert base under a rough GGX highlight of 3.9 %, with the
// light that the highlight loses between its facets given back.
// Usage: node tests/fixtures/path_tracer_reference.mjs [million paths a point]
const paths=1e6*(+process.argv[2]||1)
const F0=.039,PI=Math.PI
const random=Math.random
// The renderer squares an authored colour to get its linear value.
const colour=hex=>[1,3,5].map(i=>(parseInt(hex.slice(i,i+2),16)/255)**2)
// GGX of width 1 over 4 cos cos, times the light's cosine.
function lobe(nv,nl,vh,nh){
  const lambda=c=>.5*(Math.sqrt(1+(1-c*c)/(c*c))-1)
  return 1/(PI*4*nv*(1+lambda(nv)+lambda(nl)))*(nh>0?1:0)
}
// Per view cosine: the lobe's reflectance for a perfect mirror's facets, and
// the part of it that Fresnel adds at the edge.
const table=Array.from({length:65},(_,i)=>{
  const nv=Math.max(i/64,.004),n=400
  let all=0,edge=0
  for(let a=0;a<n;a++)for(let b=0;b<n;b++){
    const nl=(a+.5)/n,phi=PI*(b+.5)/n
    const s=Math.sqrt(1-nl*nl)*Math.sqrt(1-nv*nv)*Math.cos(phi)
    const vl=s+nl*nv,vh=Math.sqrt((1+vl)/2)
    const g=lobe(nv,nl,vh,1)*2*PI/(n*n)
    all+=g;edge+=g*(1-vh)**5
  }
  return [all,edge]
})
const energy=nv=>{const x=nv*64,i=Math.min(63,x|0),t=x-i;return [0,1].map(k=>table[i][k]*(1-t)+table[i+1][k]*t)}
function response(base,n,v,l){
  const dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
  const nv=Math.max(dot(n,v),1e-4),nl=dot(n,l)
  if(nl<=0)return [0,0,0]
  const [e,edge]=energy(nv),gain=1+F0*(1-e)/e
  const kept=1-Math.min(1,(F0*(e-edge)+edge)*gain)
  const vh=Math.sqrt(Math.max(0,(1+dot(v,l))/2))
  const shine=(F0+(1-F0)*(1-vh)**5)*gain*lobe(nv,nl,vh,1)
  return base.map(c=>c*kept*nl/PI+shine)
}
// Boxes seen from inside or out, as slabs; a lamp facing down.
function first(boxes,o,d){
  let best=null
  for(const b of boxes){
    let near=-1e9,far=1e9,axis=0,exit=0
    for(let k=0;k<3;k++){
      if(Math.abs(d[k])<1e-12){if(o[k]<b.min[k]||o[k]>b.max[k]){near=1e9}continue}
      let a=(b.min[k]-o[k])/d[k],c=(b.max[k]-o[k])/d[k]
      if(a>c)[a,c]=[c,a]
      if(a>near){near=a;axis=k}
      if(c<far){far=c;exit=k}
    }
    const t=b.inside?far:near,k=b.inside?exit:axis
    if(near<=far&&t>1e-6&&(!best||t<best.t)){
      const n=[0,0,0];n[k]=d[k]>0?-1:1
      best={t,n,base:b.faces?b.faces[k*2+(d[k]>0?1:0)]:b.base}
    }
  }
  return best
}
function radiance(scene,eye,spot,bounces,count){
  const {boxes,lamp}=scene,sum=[0,0,0]
  const sub=(a,b)=>a.map((v,i)=>v-b[i]),unit=a=>{const n=Math.hypot(...a);return a.map(v=>v/n)}
  const seen=unit(sub(spot,eye)),start=first(boxes,eye,seen)
  for(let i=0;i<count;i++){
    let o=eye,d=seen,hit=start,w=[1,1,1]
    for(let depth=0;depth<=bounces;depth++){
      const p=o.map((v,k)=>v+d[k]*hit.t+hit.n[k]*1e-5),n=hit.n
      const z=random(),r=Math.sqrt(1-z*z),phi=2*PI*random()
      const k=n.findIndex(v=>v),l=[0,0,0]
      l[k]=n[k]*z;l[(k+1)%3]=r*Math.cos(phi);l[(k+2)%3]=r*Math.sin(phi)
      const f=response(hit.base,n,d.map(v=>-v),l)
      w=w.map((v,k)=>v*f[k]*2*PI)
      const next=first(boxes,p,l)
      if(l[1]>0){
        const t=(lamp.at[1]-p[1])/l[1],x=p[0]+l[0]*t-lamp.at[0],zed=p[2]+l[2]*t-lamp.at[2]
        if(t>0&&Math.abs(x)<lamp.half&&Math.abs(zed)<lamp.half&&!(next&&next.t<t)){
          const fade=(1-t*t/lamp.range**2)**2
          for(let k=0;k<3;k++)sum[k]+=w[k]*fade
        }
      }
      if(!next)break
      o=p;d=l;hit=next
    }
  }
  return sum.map(v=>v/count)
}
const grey=colour('#808080')
const room={boxes:[{min:[-2,0,898],max:[2,4,902],inside:true,
  // west, east, down, up, north, south, each as a ray leaves through it
  faces:[colour('#b02018'),colour('#209020'),colour('#c0c0c0'),colour('#c0c0c0'),colour('#c0c0c0'),colour('#c0c0c0')]},
  {min:[.3,0,899],max:[1.1,1.6,899.8],base:colour('#c0c0c0')}],lamp:{at:[0,3.99,900],half:.5,range:100}}
const panel={boxes:[{min:[-8,-.2,192],max:[8,0,208],base:grey},{min:[-.5,.98,199.5],max:[.5,1.02,200.5],base:grey}],lamp:{at:[0,3,200],half:.5,range:30}}
export const views={
  room:{eye:[0,2,901.8],target:[0,1.9,898],fov:80,bounces:8,spots:{middle:[-.5,0,898.8],byRed:[-1.8,0,898.6],byGreen:[1.8,0,898.9],
    north:[-.6,2,898],northRed:[-1.8,1.2,898],northGreen:[1.8,2.4,898],red:[-2,1.5,899.5],green:[2,2.5,899.5],roof:[-1.5,4,899],shade:[1.4,0,898.4],block:[.7,.8,899.8]}},
  panel:{eye:[0,1.6,206],target:[0,.4,200],fov:50,bounces:0,spots:{half:[.75,0,200],lit:[1.15,0,200]}}}
if(process.argv[1]===import.meta.filename){
  const out={}
  for(const [name,scene] of Object.entries({room,panel})){
    const v=views[name]
    out[name]=Object.fromEntries(Object.entries(v.spots).map(([k,p])=>[k,radiance(scene,v.eye,p,v.bounces,paths).map(c=>+c.toPrecision(4))]))
  }
  console.log(JSON.stringify(out,null,1))
}
