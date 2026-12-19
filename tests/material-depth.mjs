// Material depth: relief maps (occlusion and parallax), anisotropy and the
// eye family, each drawn on and with that one feature off, in the shading
// fixture's detail row. Readings come from linear debug views. Run by
// tests/shading.mjs after its stages.
import {strict as check} from 'node:assert'
import {fixture} from './harness.mjs'

const aspect=960/540
// Where a world point lands in the frame, as fractions from the top left.
export function project(camera,point){
  const sub=(a,b)=>a.map((v,i)=>v-b[i]),dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
  const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
  const unit=a=>a.map(v=>v/Math.hypot(...a))
  const dir=unit(sub(camera.target,camera.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
  const v=sub(point,camera.eye),z=dot(v,dir),t=Math.tan(camera.fov*Math.PI/360)
  return [.5+dot(v,right)/(2*z*t*aspect),.5-dot(v,up)/(2*z*t)]
}
// Draws each variant and returns the linear pixels of a box of the frame,
// given as fractions [x0,y0,x1,y1], with the renderer's shading report.
async function grab(page,camera,variants,box,frames=16){
  return page.evaluate(async({camera,variants,box,frames})=>{
    const out={pixels:{},report:{}}
    for(const [name,extra] of Object.entries(variants)){
      const c={...camera,jitter:false,effects:false,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,frames)
      const report=JSON.parse(r.report())
      const [w,h]=report.internal.slice(2)
      const [x0,y0,x1,y1]=[Math.floor(box[0]*w),Math.floor(box[1]*h),Math.ceil(box[2]*w),Math.ceil(box[3]*h)]
      const px=await r.linearPixels(x0,y0,x1-x0,y1-y0)
      Object.assign(out,{w:x1-x0,h:y1-y0})
      out.pixels[name]=Array.from(px)
      out.report[name]=report.shading
    }
    return out
  },{camera,variants,box,frames})
}
const luma=(px,i)=>(px[3*i]+px[3*i+1]+px[3*i+2])/3
// Mean of f over the pixels a mask keeps.
function mean(shot,name,f,keep=()=>true){
  let sum=0,count=0
  for(let i=0;i<shot.w*shot.h;i++)if(keep(i)){sum+=f(shot.pixels[name],i);count++}
  return sum/Math.max(1,count)
}
// Width over height of the brightest part of a highlight: the pixels at
// least half as bright as the peak, by their second moments.
function spread(shot,name,keep=()=>true){
  const px=shot.pixels[name]
  let peak=0
  for(let i=0;i<shot.w*shot.h;i++)if(keep(i))peak=Math.max(peak,luma(px,i))
  let n=0,top=0,sx=0,sy=0,sxx=0,syy=0
  for(let i=0;i<shot.w*shot.h;i++){
    if(!keep(i)||luma(px,i)<.5*peak)continue
    const x=i%shot.w,y=Math.floor(i/shot.w)
    n++;sx+=x;sy+=y;sxx+=x*x;syy+=y*y;top+=Number(luma(px,i)>=.9*peak)
  }
  const vx=sxx/n-(sx/n)**2,vy=syy/n-(sy/n)**2
  // `crisp` is the share of that part within 10% of the peak: near 1 for
  // the sun's disc in a mirror, low for a lobe that falls off smoothly.
  return {ratio:Math.sqrt(vx/Math.max(vy,1e-6)),peak,area:n,crisp:top/n,centre:[sx/n,sy/n]}
}
// A disc of the frame: the image of a sphere, as a pixel mask of a shot.
function disc(shot,box,camera,centre,radius,shrink=.92){
  const [cx,cy]=project(camera,centre),[ex]=project(camera,[centre[0]+radius,centre[1],centre[2]])
  return circle(shot,box,cx,cy,Math.abs(ex-cx)*shrink)
}
// A circle of the frame, centre and radius in fractions of its width.
function circle(shot,box,cx,cy,r){
  return i=>{
    const x=box[0]+((i%shot.w)+.5)/shot.w*(box[2]-box[0]),y=box[1]+(Math.floor(i/shot.w)+.5)/shot.h*(box[3]-box[1])
    return Math.hypot((x-cx)*aspect,y-cy)<r*aspect
  }
}
export async function material(root,content,compact){
  const out={}
  await fixture(async(page)=>{
    await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id);g.advance(10)})
    // Relief: a brick tile seen at a slant under a low sun.
    const tile={eye:[60,1.25,1.7],target:[60,.3,-.1],fov:40,sun:[.85,.2,-.48]}
    const box=[.3,.25,.7,.75]
    const both=v=>({on:{...tile,...v},parallaxOff:{...tile,...v,shading:{parallax:false}},occlusionOff:{...tile,...v,shading:{occlusionMaps:false}}})
    const base=await grab(page,{},both({debug:7}),box)
    const shade=await grab(page,{},both({debug:6}),box)
    const gi=await grab(page,{},both({debug:2}),box)
    const direct=await grab(page,{},both({debug:1}),box)
    const moved=mean(base,'on',(px,i)=>Math.abs(luma(px,i)-luma(base.pixels.parallaxOff,i)))/mean(base,'parallaxOff',luma)
    out.relief={
      moved,
      shade:{on:mean(shade,'on',luma),parallaxOff:mean(shade,'parallaxOff',luma)},
      gi:{on:mean(gi,'on',luma),occlusionOff:mean(gi,'occlusionOff',luma)},
      direct:{on:mean(direct,'on',luma),occlusionOff:mean(direct,'occlusionOff',luma)},
      report:{on:base.report.on.parallax,off:base.report.parallaxOff.parallax,occlusion:base.report.on.occlusionMaps,occlusionOff:base.report.occlusionOff.occlusionMaps},
    }
    // Anisotropy: brushed metal under the sun, under a lamp with the sun
    // out, and reflecting its surroundings with the sun behind it.
    const sphere=(x,extra)=>({eye:[x,1,2.6],target:[x,1,0],fov:35,debug:3,...extra})
    const sb=[.25,.1,.75,.9]
    const sunView=sphere(66,{sun:[0,.45,1]})
    const sunShot=await grab(page,{},{on:sunView,off:{...sunView,shading:{anisotropy:false}}},sb)
    const lampView=sphere(72,{strength:0})
    const lampShot=await grab(page,{},{on:lampView,off:{...lampView,shading:{anisotropy:false}}},sb)
    const envView=sphere(66,{sun:[0,.3,-1]})
    const envShot=await grab(page,{},{on:envView,off:{...envView,shading:{anisotropy:false}}},sb)
    const ball=(shot,view,x)=>disc(shot,sb,view,[x,1,0],.6)
    const lower=(shot,view,x)=>{const d=ball(shot,view,x);return i=>d(i)&&Math.floor(i/shot.w)>.55*shot.h}
    const diff=(shot,keep)=>mean(shot,'on',(px,i)=>Math.abs(luma(px,i)-luma(shot.pixels.off,i)),keep)/mean(shot,'off',luma,keep)
    out.anisotropy={
      sun:{on:spread(sunShot,'on',ball(sunShot,sunView,66)),off:spread(sunShot,'off',ball(sunShot,sunView,66))},
      lamp:{on:spread(lampShot,'on',ball(lampShot,lampView,72)),off:spread(lampShot,'off',ball(lampShot,lampView,72))},
      environment:diff(envShot,lower(envShot,envView,66)),
      report:{on:sunShot.report.on.anisotropy,off:sunShot.report.off.anisotropy},
    }
    // Eye: the iris through the cornea, and the cornea's own highlight.
    const eyeView={eye:[80.5,1.1,1.6],target:[80,1,0],fov:30,sun:[-.3,.17,.94]}
    const eb=[.3,.15,.7,.85]
    const eyeBase=await grab(page,{},{on:{...eyeView,debug:7},off:{...eyeView,debug:7,shading:{eyes:false}}},eb)
    const eyeSpec=await grab(page,{},{on:{...eyeView,debug:3},off:{...eyeView,debug:3,shading:{eyes:false}}},eb)
    const eye=disc(eyeBase,eb,eyeView,[80,1,0],.5)
    const pupil=n=>mean(eyeBase,n,(px,i)=>Number(luma(px,i)<.004),eye)
    const iris=n=>mean(eyeBase,n,(px,i)=>Number(px[3*i+1]>1.6*px[3*i]&&luma(px,i)>.004),eye)
    const irisTone=n=>mean(eyeBase,n,luma,i=>eye(i)&&eyeBase.pixels[n][3*i+1]>1.6*eyeBase.pixels[n][3*i])
    // The iris faces +Z with a radius of 0.16 m; keep inside 0.13 m of it,
    // clear of the bright rim where the cornea meets the sclera.
    const [ix,iy]=project(eyeView,[80,1,.5]),[jx]=project(eyeView,[80.13,1,.5])
    const inner=circle(eyeSpec,eb,ix,iy,Math.abs(jx-ix))
    const glint={on:spread(eyeSpec,'on',inner),off:spread(eyeSpec,'off',inner)}
    const dull=n=>mean(eyeSpec,n,luma,i=>inner(i)&&luma(eyeSpec.pixels[n],i)<.5*glint[n].peak)
    const toIris=([x,y])=>{const fx=eb[0]+(x+.5)/eyeSpec.w*(eb[2]-eb[0]),fy=eb[1]+(y+.5)/eyeSpec.h*(eb[3]-eb[1]);return Math.hypot((fx-ix)*aspect,fy-iy)/(Math.abs(jx-ix)*aspect)}
    out.eye={
      pupil:{on:pupil('on'),off:pupil('off')},iris:{on:iris('on'),off:iris('off')},tone:{on:irisTone('on'),off:irisTone('off')},
      glint,glintFromIris:toIris(glint.on.centre),irisSpecular:{on:dull('on'),off:dull('off')},
      report:{on:eyeBase.report.on.eyes,off:eyeBase.report.off.eyes},
    }
    verify(out,compact)
  },{root,client:content,content,width:960,height:540,compact})
  return out
}
function verify({relief,anisotropy,eye},compact){
  const ratio=(a,b)=>a/b
  console.log(compact?'compact':'standard','material depth',JSON.stringify({relief:{...relief,report:undefined},
    anisotropy:{...anisotropy,report:undefined},eye:{...eye,report:undefined}},(k,v)=>typeof v==='number'?+v.toFixed(4):v))
  check.equal(relief.report.on.method,compact?'offset':'occlusion')
  check.equal(relief.report.off.method,'off')
  check.equal(relief.report.occlusion.enabled,true)
  check.equal(relief.report.occlusionOff.enabled,false)
  check(relief.moved>(compact?.03:.07),'Parallax must move the bricks\' texture against a draw without it')
  if(compact)check(Math.abs(relief.shade.on-relief.shade.parallaxOff)<.002,'The compact offset casts no shadow of its own')
  else check(relief.shade.on<.96*relief.shade.parallaxOff,'Relief must shadow itself from a low sun')
  check(ratio(relief.gi.on,relief.gi.occlusionOff)<.85,'The occlusion map must darken indirect light')
  check(Math.abs(ratio(relief.direct.on,relief.direct.occlusionOff)-1)<.005,'The occlusion map must leave direct light alone')
  check.deepEqual(anisotropy.report.on.lights,['sun','local','environment'])
  check.equal(anisotropy.report.off.enabled,false)
  for(const light of ['sun','lamp']){
    check(anisotropy[light].on.ratio>3,'An anisotropic highlight must stretch along the brushing under the '+light)
    check(anisotropy[light].off.ratio>.7&&anisotropy[light].off.ratio<1.4,'Without anisotropy the '+light+'\'s highlight must be round')
  }
  check(anisotropy.environment>.08,'Anisotropy must change what the surface reflects of its surroundings')
  check.equal(eye.report.on.enabled,true)
  check.equal(eye.report.off.enabled,false)
  check(ratio(eye.pupil.on,eye.pupil.off)>1.02,'The cornea must magnify the iris and its pupil')
  check(ratio(eye.tone.on,eye.tone.off)<.95,'The limbus must darken the rim of the iris')
  check(eye.glint.on.crisp>.4&&eye.glint.off.crisp<.3,'The cornea\'s highlight must be sharp')
  check(eye.glintFromIris<1,'The cornea\'s highlight must lie over the iris')
  check(eye.irisSpecular.on<.7*eye.irisSpecular.off,'The iris under the cornea must not repeat the sclera\'s highlight')
}
