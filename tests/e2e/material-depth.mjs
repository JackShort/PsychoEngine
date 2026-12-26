// Material depth: relief maps (occlusion and parallax), anisotropy and the
// eye family, a second layer, skin maps and vertex tangents, each drawn on
// and with that one feature off, in the shading fixture's detail row, and
// with the features they meet: virtual tiles, area lights and traced
// reflections. Readings come from linear debug views. Run by
// tests/e2e/shading.mjs after its stages.
import {strict as check} from 'node:assert'
import {fixture} from '../runtime/harness.mjs'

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
// Installed once per page: hands the renderer the virtual tiles it asks
// for, prepared as the decoder worker prepares them, and draws until it
// asks for nothing more. See tests/e2e/virtual-texturing.mjs.
function install(content){
  let prepare
  window.feed=async(limit=8)=>{
    prepare??=(await import('./'+content+'/player.js')).prepare_virtual_page
    const wanted=r.virtualRequests()
    let n=0
    for(let i=0;i+4<wanted.length&&n<limit;i+=5){
      const [slot,level,x,y,mask]=wanted.subarray(i,i+5)
      const name=content+'/materials/'+slot+'-v'+level+'-'+x+'-'+y+'.mat'
      const res=await fetch(name)
      if(!res.ok)throw Error('missing '+name)
      r.virtualTiles(slot,prepare(new Uint8Array(await res.arrayBuffer()),mask,r.virtualFormat()));n++
    }
    return n
  }
  window.settle=async(c,max=600)=>{
    let calm=0,frames=0
    while(frames<max&&calm<12){
      await draw(c);frames++
      const served=await feed()
      const v=JSON.parse(r.report()).virtualTexture
      calm=served===0&&(!v||v.staged===0&&v.missingTiles===0)?calm+1:0
    }
    return frames
  }
}
// Draws each variant and returns the linear pixels of a box of the frame,
// given as fractions [x0,y0,x1,y1], with the renderer's shading and virtual
// texture reports. `stream` feeds virtual tiles until none are missing.
async function grab(page,camera,variants,box,frames=16,stream=false){
  return page.evaluate(async({camera,variants,box,frames,stream})=>{
    const out={pixels:{},report:{},virtual:{}}
    for(const [name,extra] of Object.entries(variants)){
      const c={...camera,jitter:false,effects:false,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      if(stream)await settle(c)
      await draw(c,frames)
      const report=JSON.parse(r.report())
      const [w,h]=report.internal.slice(2)
      const [x0,y0,x1,y1]=[Math.floor(box[0]*w),Math.floor(box[1]*h),Math.ceil(box[2]*w),Math.ceil(box[3]*h)]
      const px=await r.linearPixels(x0,y0,x1-x0,y1-y0)
      Object.assign(out,{w:x1-x0,h:y1-y0})
      out.pixels[name]=Array.from(px)
      out.report[name]=report.shading
      out.virtual[name]=report.virtualTexture
    }
    return out
  },{camera,variants,box,frames,stream})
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
// Pixels the mask keeps that stand alone: brighter than 0.3 and more than
// four times the median of their eight neighbours, none of them black, so a
// silhouette does not count. A single ray that catches a small bright
// source lights one pixel and not the next.
function lone(shot,name,keep){
  const px=shot.pixels[name],out=[]
  for(let y=1;y<shot.h-1;y++)for(let x=1;x<shot.w-1;x++){
    const i=y*shot.w+x
    if(!keep(i))continue
    const c=luma(px,i)
    if(c<=.3)continue
    const around=[]
    for(let dy=-1;dy<=1;dy++)for(let dx=-1;dx<=1;dx++)if(dx||dy)around.push(luma(px,i+dy*shot.w+dx))
    around.sort((a,b)=>a-b)
    if(around[0]>.001&&c>4*around[4])out.push([x,y])
  }
  return out.length
}
// Mean absolute step between neighbouring pixels over the mean: the fine
// detail a texture shows, which a coarser level or a smeared lookup lowers.
function detail(shot,name,keep=()=>true){
  const px=shot.pixels[name]
  let step=0,sum=0
  for(let i=0;i<shot.w*shot.h;i++){
    if(!keep(i)||i%shot.w===shot.w-1)continue
    step+=Math.abs(luma(px,i+1)-luma(px,i));sum+=luma(px,i)
  }
  return step/sum
}
// The part of a positive difference of two variants, as a shot of its own.
function difference(shot,a,b){
  return {w:shot.w,h:shot.h,pixels:{d:shot.pixels[a].map((v,i)=>Math.max(0,v-shot.pixels[b][i]))}}
}
// The pixel of a shot where a world point lands, or -1 outside it.
function pixel(shot,box,camera,point){
  const [fx,fy]=project(camera,point)
  const x=Math.floor((fx-box[0])/(box[2]-box[0])*shot.w),y=Math.floor((fy-box[1])/(box[3]-box[1])*shot.h)
  return x>=0&&y>=0&&x<shot.w&&y<shot.h?y*shot.w+x:-1
}
// Pixels of a flat tile `size` metres wide centred at `centre` whose
// texture's u runs from u0 to u1, across most of v.
function band(shot,box,camera,centre,u0,u1,size=1.6){
  const out=new Set()
  for(let i=0;i<=40;i++)for(let j=0;j<=40;j++){
    const k=pixel(shot,box,camera,[centre[0]+size*(u0-.5+(u1-u0)*i/40),centre[1],centre[2]+size*(.4375*j/20-.4375)])
    if(k>=0)out.add(k)
  }
  return i=>out.has(i)
}
// A disc of the frame: the image of a sphere, as a pixel mask of a shot.
function disc(shot,box,camera,centre,radius,shrink=.92){
  const [cx,cy]=project(camera,centre),[ex]=project(camera,[centre[0]+radius,centre[1],centre[2]])
  return circle(shot,box,cx,cy,Math.abs(ex-cx)*shrink)
}
// Mean absolute step to the right and downward neighbours, over the mean,
// for pixels whose neighbours the mask also keeps: how much a picture
// changes from pixel to pixel, which edges between flat-shaded faces raise.
function steps(shot,name,keep){
  const px=shot.pixels[name]
  let step=0,sum=0
  for(let i=0;i<shot.w*shot.h;i++){
    if(!keep(i)||i%shot.w===shot.w-1||!keep(i+1)||!keep(i+shot.w))continue
    step+=Math.abs(luma(px,i+1)-luma(px,i))+Math.abs(luma(px,i+shot.w)-luma(px,i));sum+=2*luma(px,i)
  }
  return step/sum
}
// Where the ray through a pixel of a shot meets a sphere, as the unit
// normal there, or null if it misses.
function sphereNormal(shot,box,camera,centre,radius,i){
  const sub=(a,b)=>a.map((v,k)=>v-b[k]),dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
  const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
  const unit=a=>a.map(v=>v/Math.hypot(...a))
  const dir=unit(sub(camera.target,camera.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
  const t=Math.tan(camera.fov*Math.PI/360)
  const fx=box[0]+((i%shot.w)+.5)/shot.w*(box[2]-box[0]),fy=box[1]+(Math.floor(i/shot.w)+.5)/shot.h*(box[3]-box[1])
  const ray=unit(dir.map((d,k)=>d+right[k]*(fx-.5)*2*t*aspect+up[k]*(.5-fy)*2*t))
  const o=sub(camera.eye,centre),b=dot(o,ray),c=dot(o,o)-radius*radius
  if(b*b-c<0)return null
  const hit=-b-Math.sqrt(b*b-c)
  return unit(o.map((v,k)=>v+ray[k]*hit))
}
// Angles in degrees between the shading normal a debug view 5 shot holds
// and `expect(normal)` of the true sphere under each pixel the mask keeps:
// their mean and the 95th percentile.
function normalError(shot,name,box,camera,centre,keep,expect){
  const px=shot.pixels[name],angles=[]
  for(let i=0;i<shot.w*shot.h;i++){
    if(!keep(i))continue
    const n=sphereNormal(shot,box,camera,centre,.6,i)
    if(!n)continue
    const m=[0,1,2].map(k=>2*px[3*i+k]-1),e=expect(n)
    const c=(m[0]*e[0]+m[1]*e[1]+m[2]*e[2])/(Math.hypot(...m)*Math.hypot(...e))
    angles.push(Math.acos(Math.max(-1,Math.min(1,c)))*180/Math.PI)
  }
  angles.sort((a,b)=>a-b)
  return {mean:angles.reduce((a,b)=>a+b,0)/angles.length,p95:angles[Math.floor(.95*(angles.length-1))]}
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
    await page.evaluate(install,content)
    // Parallax on the bricks streamed as virtual tiles, on the standard
    // profile; the compact profile draws the same material from its array.
    // First with no tile served, then with every tile the view asks for.
    {
      const tile={eye:[63,.85,.75],target:[63,.3,-.05],fov:40,sun:[.85,.2,-.48],debug:7}
      const box=[.3,.25,.7,.75]
      const held=await grab(page,{},{on:tile},box)
      const shot=await grab(page,{},{on:tile,off:{...tile,shading:{parallax:false}}},box,16,!compact)
      const v=shot.virtual.on
      out.virtual={
        moved:mean(shot,'on',(px,i)=>Math.abs(luma(px,i)-luma(shot.pixels.off,i)))/mean(shot,'off',luma),
        detail:{held:detail(held,'on'),on:detail(shot,'on'),off:detail(shot,'off')},
        tiles:v&&{enabled:v.enabled,resident:v.residentTiles,missing:v.missingTiles,
          layers:v.layers.map(l=>({edge:l.edge,resident:l.resident}))},
        method:shot.report.on.parallax.method,
      }
    }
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
    // A second layer: clear on the left third of the bricks, full on the
    // right third, reaching into the mortar first in between.
    {
      const view={eye:[76,1.25,1.7],target:[76,.3,-.1],fov:40,sun:[.3,.8,.5]}
      const box=[.3,.25,.7,.75]
      const both=v=>({on:{...view,...v},off:{...view,...v,shading:{layerBlend:false}}})
      const color=await grab(page,{},both({debug:7}),box)
      const response=await grab(page,{},both({debug:15}),box)
      // The plain relief tile from the same place: the same height map.
      const shifted={...view,eye:[60,1.25,1.7],target:[60,.3,-.1],debug:7}
      const plain=await grab(page,{},{on:shifted},box)
      const centre=[76,.3,0]
      const [left,middle,right]=[[.05,.25],[.45,.55],[.75,.95]].map(([a,b])=>band(color,box,view,centre,a,b))
      const green=(px,i)=>Number(px[3*i+1]>1.5*Math.max(px[3*i],px[3*i+2]))
      // Mortar is grey and brick red, as the draw without the layer shows.
      const mortar=i=>middle(i)&&color.pixels.off[3*i+2]>.75*color.pixels.off[3*i]
      const brick=i=>middle(i)&&color.pixels.off[3*i+2]<.5*color.pixels.off[3*i]
      out.layer={
        left:{on:mean(color,'on',green,left),off:mean(color,'off',green,left),
          change:mean(color,'on',(px,i)=>Math.abs(luma(px,i)-luma(color.pixels.off,i)),left)/mean(color,'off',luma,left)},
        right:{on:mean(color,'on',green,right),off:mean(color,'off',green,right)},
        mortar:mean(color,'on',green,mortar),brick:mean(color,'on',green,brick),
        // Share of mortar-grey pixels without the layer and on the plain tile.
        grey:{off:mean(color,'off',(px,i)=>Number(px[3*i+2]>.75*px[3*i])),plain:mean(plain,'on',(px,i)=>Number(px[3*i+2]>.75*px[3*i]))},
        roughness:{on:mean(response,'on',(px,i)=>px[3*i],right),off:mean(response,'off',(px,i)=>px[3*i],right)},
        report:{on:color.report.on.layerBlend,off:color.report.off.layerBlend},
      }
    }
    // Skin's own maps: the left half scatters a seventh as far as the right
    // and keeps four times its highlight.
    {
      const view={eye:[92,.8,.45],target:[92,.3,0],fov:30,sun:[0,.74,-.67]}
      const box=[.25,.2,.75,.8]
      const both=v=>({on:{...view,...v},off:{...view,...v,shading:{skinMaps:false}}})
      const reach=await grab(page,{},both({debug:19}),box)
      const spec=await grab(page,{},both({debug:3}),box)
      const [left,right]=[[.06,.4],[.6,.94]].map(([a,b])=>band(reach,box,view,[92,.3,0],a,b,.5))
      const blue=(px,i)=>px[3*i+2]
      const ratio=(shot,name,f)=>mean(shot,name,f,left)/mean(shot,name,f,right)
      out.skin={
        reach:{on:ratio(reach,'on',blue),off:ratio(reach,'off',blue),right:mean(reach,'on',blue,right)},
        highlight:{on:ratio(spec,'on',luma),off:ratio(spec,'off',luma),left:mean(spec,'on',luma,left)},
        report:{on:reach.report.on.skinMaps,off:reach.report.off.skinMaps},
      }
    }
    // Wrinkle maps: the left half's region stretched in full, the right's
    // compressed by half, read as where the shading normal leans.
    {
      const view={eye:[101,.8,.45],target:[101,.3,0],fov:30,sun:[0,.74,-.67]}
      const box=[.25,.2,.75,.8]
      const shot=await grab(page,{},{on:{...view,debug:5},off:{...view,debug:5,shading:{wrinkles:false}}},box)
      const [left,right]=[[.06,.4],[.6,.94]].map(([a,b])=>band(shot,box,view,[101,.3,0],a,b,.5))
      const axis=c=>(px,i)=>2*px[3*i+c]-1
      const lean=(name,keep)=>({x:mean(shot,name,axis(0),keep),z:mean(shot,name,axis(2),keep)})
      out.wrinkles={left:{on:lean('on',left),off:lean('off',left)},right:{on:lean('on',right),off:lean('off',right)},
        report:{on:shot.report.on.wrinkles,off:shot.report.off.wrinkles}}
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
    // A square panel light over a third sphere. The highlight's whole
    // energy must stay as it is without anisotropy, as under the lamp.
    const areaView=sphere(89,{strength:0})
    const areaShot=await grab(page,{},{on:areaView,off:{...areaView,shading:{anisotropy:false}}},sb)
    const energy=(shot,view,x)=>mean(shot,'on',luma,ball(shot,view,x))/mean(shot,'off',luma,ball(shot,view,x))
    // The lamp alone as a point and as a 20 cm sphere, in place of the
    // scene's lamps. A sphere widens the lobe by its size along both axes;
    // along the stretch the lobe is already wide, so the highlight there
    // must keep its energy, as it does under the point.
    const key=[72.9,1.9,1.3,3],warm=[1,.888,.745,900*.0159]
    const pointView=sphere(72,{strength:0,lights:[{pos_radius:key,color_watts:warm}]})
    const ballView=sphere(72,{strength:0,lights:[{pos_radius:key,color_watts:warm,cone:[0,0,24,.2]}]})
    const pointShot=await grab(page,{},{on:pointView,off:{...pointView,shading:{anisotropy:false}}},sb)
    const ballShot=await grab(page,{},{on:ballView,off:{...ballView,shading:{anisotropy:false}}},sb)
    out.anisotropy={
      sun:{on:spread(sunShot,'on',ball(sunShot,sunView,66)),off:spread(sunShot,'off',ball(sunShot,sunView,66))},
      lamp:{on:spread(lampShot,'on',ball(lampShot,lampView,72)),off:spread(lampShot,'off',ball(lampShot,lampView,72)),energy:energy(lampShot,lampView,72)},
      area:{on:spread(areaShot,'on',ball(areaShot,areaView,89)),off:spread(areaShot,'off',ball(areaShot,areaView,89)),energy:energy(areaShot,areaView,89)},
      point:{on:spread(pointShot,'on',ball(pointShot,pointView,72)),off:spread(pointShot,'off',ball(pointShot,pointView,72)),energy:energy(pointShot,pointView,72)},
      sphere:{on:spread(ballShot,'on',ball(ballShot,ballView,72)),off:spread(ballShot,'off',ball(ballShot,ballView,72)),energy:energy(ballShot,ballView,72)},
      lone:{lamp:{on:lone(lampShot,'on',ball(lampShot,lampView,72)),off:lone(lampShot,'off',ball(lampShot,lampView,72))},
        sun:{on:lone(sunShot,'on',ball(sunShot,sunView,66)),off:lone(sunShot,'off',ball(sunShot,sunView,66))}},
      environment:diff(envShot,lower(envShot,envView,66)),
      report:{on:sunShot.report.on.anisotropy,off:sunShot.report.off.anisotropy,area:areaShot.report.on.areaLights},
    }
    // Vertex tangents, on spheres of 8 rings and 16 spokes. Screen gradients
    // give each triangle a frame of its own, which steps at its edges. The
    // brushed one is compared with the dense sphere in the same view, and
    // the tilted ones with where the true sphere's normal would tilt.
    {
      const flat={shading:{vertexTangents:false}}
      const coarseView=sphere(69,{sun:[0,.45,1]})
      const coarse=await grab(page,{},{on:coarseView,off:{...coarseView,...flat}},sb)
      const inner=disc(coarse,sb,coarseView,[69,1,0],.6,.85)
      const dense=sunShot.pixels.on,scale=mean(sunShot,'on',luma,inner)
      const fromDense=name=>mean(coarse,name,(px,i)=>Math.abs(luma(px,i)-luma(dense,i)),inner)/scale
      const tiltView=x=>({eye:[x,1,2.6],target:[x,1,0],fov:35,debug:5})
      const [uView,vView]=[tiltView(95),tiltView(98)]
      const u=await grab(page,{},{on:uView,off:{...uView,...flat}},sb)
      const v=await grab(page,{},{on:vView,off:{...vView,...flat}},sb)
      const d=(Math.round(128+127*.35)-128)/127,lift=Math.sqrt(1-d*d)
      const tilt=(n,a)=>{const l=Math.hypot(...a);return n.map((x,k)=>x*lift+a[k]/l*d)}
      // The sphere's +U runs east around +Y, and its +V south from the pole.
      // A map's green tilts up the image, north, as glTF has it.
      const east=n=>tilt(n,[n[2],0,-n[0]]),south=n=>tilt(n,[n[0]*n[1],n[1]*n[1]-1,n[2]*n[1]])
      const north=n=>tilt(n,[-n[0]*n[1],1-n[1]*n[1],-n[2]*n[1]])
      const uBall=disc(u,sb,uView,[95,1,0],.6,.85),vBall=disc(v,sb,vView,[98,1,0],.6,.85)
      out.tangents={
        brushed:{fromDense:{on:fromDense('on'),off:fromDense('off')},
          steps:{on:steps(coarse,'on',inner),off:steps(coarse,'off',inner),dense:steps(sunShot,'on',inner)}},
        tilt:{on:normalError(u,'on',sb,uView,[95,1,0],uBall,east),off:normalError(u,'off',sb,uView,[95,1,0],uBall,east)},
        green:{south:{on:normalError(v,'on',sb,vView,[98,1,0],vBall,south).mean,off:normalError(v,'off',sb,vView,[98,1,0],vBall,south).mean},
          north:{on:normalError(v,'on',sb,vView,[98,1,0],vBall,north).mean,off:normalError(v,'off',sb,vView,[98,1,0],vBall,north).mean}},
        report:{on:coarse.report.on.vertexTangents,off:coarse.report.off.vertexTangents},
      }
    }
    // Eye: the iris through the cornea, and the cornea's own highlight.
    const eyeView={eye:[80.5,1.1,1.6],target:[80,1,0],fov:30,sun:[-.3,.17,.94]}
    const eb=[.3,.15,.7,.85]
    const eyeBase=await grab(page,{},{on:{...eyeView,debug:7},off:{...eyeView,debug:7,shading:{eyes:false}}},eb)
    // The cornea mirrors the sky as well, and a low sun's glow would blur the
    // edge of its disc. So this one stands higher, seen from further down.
    const glintView={...eyeView,eye:[80.5,.5,1.55],sun:[-.3,.5,.81],debug:3}
    const eyeSpec=await grab(page,{},{on:glintView,off:{...glintView,shading:{eyes:false}}},eb)
    const eye=disc(eyeBase,eb,eyeView,[80,1,0],.5)
    const pupil=n=>mean(eyeBase,n,(px,i)=>Number(luma(px,i)<.004),eye)
    const iris=n=>mean(eyeBase,n,(px,i)=>Number(px[3*i+1]>1.6*px[3*i]&&luma(px,i)>.004),eye)
    const irisTone=n=>mean(eyeBase,n,luma,i=>eye(i)&&eyeBase.pixels[n][3*i+1]>1.6*eyeBase.pixels[n][3*i])
    // The iris faces +Z with a radius of 0.16 m; keep inside 0.13 m of it,
    // clear of the bright rim where the cornea meets the sclera.
    const [ix,iy]=project(glintView,[80,1,.5]),[jx]=project(glintView,[80.13,1,.5])
    const inner=circle(eyeSpec,eb,ix,iy,Math.abs(jx-ix))
    const glint={on:spread(eyeSpec,'on',inner),off:spread(eyeSpec,'off',inner)}
    const dull=n=>mean(eyeSpec,n,luma,i=>inner(i)&&luma(eyeSpec.pixels[n],i)<.5*glint[n].peak)
    const toIris=([x,y])=>{const fx=eb[0]+(x+.5)/eyeSpec.w*(eb[2]-eb[0]),fy=eb[1]+(y+.5)/eyeSpec.h*(eb[3]-eb[1]);return Math.hypot((fx-ix)*aspect,fy-iy)/(Math.abs(jx-ix)*aspect)}
    out.eye={
      pupil:{on:pupil('on'),off:pupil('off')},iris:{on:iris('on'),off:iris('off')},tone:{on:irisTone('on'),off:irisTone('off')},
      glint,glintFromIris:toIris(glint.on.centre),irisSpecular:{on:dull('on'),off:dull('off')},
      report:{on:eyeBase.report.on.eyes,off:eyeBase.report.off.eyes},
    }
    // A second eye mirrors a glowing card behind the camera. With traced
    // reflections the cornea shows it as one sharp catchlight over the iris;
    // the iris beneath must not add a second. Without rays the sky would stand
    // in the card's place, so it is night.
    {
      const view={eye:[84.5,1.1,1.6],target:[84,1,0],fov:30,sun:[-.3,.17,.94],strength:0,debug:3}
      const shot=await grab(page,{},{on:view,off:{...view,shading:{meshTracing:false}}},eb)
      const d=difference(shot,'on','off')
      const ball=disc(d,eb,view,[84,1,0],.5)
      const [cx,cy]=project(view,[84,1,.5]),[kx]=project(view,[84.16,1,.5])
      const spot=spread(d,'d',ball)
      const inSpot=i=>ball(i)&&luma(d.pixels.d,i)>=.5*spot.peak
      const centre=([x,y])=>{const fx=eb[0]+(x+.5)/d.w*(eb[2]-eb[0]),fy=eb[1]+(y+.5)/d.h*(eb[3]-eb[1]);return Math.hypot((fx-cx)*aspect,fy-cy)/(Math.abs(kx-cx)*aspect)}
      const sum=keep=>{let s=0;for(let i=0;i<d.w*d.h;i++)if(keep(i))s+=luma(d.pixels.d,i);return s}
      out.eye.traced={peak:spot.peak,crisp:spot.crisp,fromIris:centre(spot.centre),share:sum(inSpot)/Math.max(1e-9,sum(ball)),
        report:{on:shot.report.on.meshTracing.enabled,off:shot.report.off.meshTracing.enabled}}
    }
    verify(out,compact)
  },{root,client:content,content,width:960,height:540,compact})
  return out
}
function verify({virtual,relief,layer,skin,wrinkles,anisotropy,tangents,eye},compact){
  const ratio=(a,b)=>a/b
  console.log(compact?'compact':'standard','material depth',JSON.stringify({virtual,relief:{...relief,report:undefined},layer:{...layer,report:undefined},skin:{...skin,report:undefined},
    wrinkles:{...wrinkles,report:undefined},
    anisotropy:{...anisotropy,report:undefined},tangents:{...tangents,report:undefined},eye:{...eye,report:undefined,traced:{...eye.traced,report:undefined}}},(k,v)=>typeof v==='number'?+v.toFixed(4):v))
  check(virtual.moved>(compact?.03:.07),'Parallax must move a streamed material\'s texture')
  check.equal(virtual.method,compact?'offset':'occlusion')
  if(!compact){
    check(virtual.tiles?.enabled&&virtual.tiles.layers.some(l=>l.edge===1024&&l.resident>0),'The fine bricks must stream as virtual tiles')
    check.equal(virtual.tiles.missing,0)
    check(virtual.detail.on>1.1*virtual.detail.held,'Streamed tiles must sharpen the parallax-shifted texture beyond its array')
    check(Math.abs(ratio(virtual.detail.on,virtual.detail.off)-1)<.1,'Parallax must not blur streamed tiles')
  }
  check.equal(relief.report.on.method,compact?'offset':'occlusion')
  check.equal(relief.report.off.method,'off')
  check.equal(relief.report.occlusion.enabled,true)
  check.equal(relief.report.occlusionOff.enabled,false)
  check(relief.moved>(compact?.03:.07),'Parallax must move the bricks\' texture against a draw without it')
  if(compact)check(Math.abs(relief.shade.on-relief.shade.parallaxOff)<.002,'The compact offset casts no shadow of its own')
  else check(relief.shade.on<.96*relief.shade.parallaxOff,'Relief must shadow itself from a low sun')
  check(ratio(relief.gi.on,relief.gi.occlusionOff)<.85,'The occlusion map must darken indirect light')
  check(Math.abs(ratio(relief.direct.on,relief.direct.occlusionOff)-1)<.005,'The occlusion map must leave direct light alone')
  check.equal(layer.report.on.enabled,true)
  check.equal(layer.report.off.enabled,false)
  check(Math.abs(layer.grey.off-layer.grey.plain)<.03,'A second layer must leave the relief it lies on as it was')
  check(layer.left.on<.02&&layer.left.change<.02,'Where its mask is clear the second layer must leave the bricks alone')
  check(layer.right.on>.9&&layer.right.off<.02,'Where its mask is full the second layer must cover the bricks')
  check(layer.mortar>layer.brick+.3,'The second layer must reach into the mortar before the brick tops')
  check(layer.roughness.on<.4&&layer.roughness.off>.7,'The second layer must bring its own roughness')
  check.equal(skin.report.on.enabled,true)
  check.equal(skin.report.off.enabled,false)
  check(skin.reach.right>.05&&Math.abs(skin.reach.on-1/7)<.04&&Math.abs(skin.reach.off-1)<.05,'Skin must scatter as far as its scattering map says')
  check(skin.highlight.left>.01&&Math.abs(skin.highlight.on-4)<.6&&Math.abs(skin.highlight.off-1)<.1,'Skin must keep as much highlight as its cavity map says')
  check.equal(wrinkles.report.on.enabled,true)
  check.equal(wrinkles.report.off.enabled,false)
  // The stretched map leans .57 along +U, here +X; the compressed .57 up
  // the image, here -Z, at half weight.
  check(Math.abs(wrinkles.left.on.x-.57)<.1&&Math.abs(wrinkles.left.on.z)<.06,'A stretched region must take its wrinkle map in full')
  check(Math.abs(wrinkles.right.on.z+.28)<.07&&Math.abs(wrinkles.right.on.x)<.06,'A region compressed by half must lean half way to its wrinkle map')
  for(const side of ['left','right'])check(Math.abs(wrinkles[side].off.x)<.05&&Math.abs(wrinkles[side].off.z)<.05,
    'Without wrinkle maps the '+side+' half must keep its flat normal map')
  check.deepEqual(anisotropy.report.on.lights,['sun','local','environment'])
  check.equal(anisotropy.report.off.enabled,false)
  for(const light of ['sun','lamp']){
    check(anisotropy[light].on.ratio>3,'An anisotropic highlight must stretch along the brushing under the '+light)
    check(anisotropy[light].off.ratio>.7&&anisotropy[light].off.ratio<1.4,'Without anisotropy the '+light+'\'s highlight must be round')
  }
  check(anisotropy.environment>.08,'Anisotropy must change what the surface reflects of its surroundings')
  check.equal(anisotropy.report.area.enabled,true)
  check(anisotropy.area.on.ratio>1.5*anisotropy.area.off.ratio,'An anisotropic highlight must stretch under a panel light')
  for(const light of ['lamp','area'])check(anisotropy[light].energy>.8&&anisotropy[light].energy<1.25,
    'Anisotropy must keep the energy of the '+light+'\'s highlight')
  // A 20 cm sphere widens the lobe across its stretch more than along it.
  // Treated as round, the stretched highlight kept 54% of its energy.
  check(anisotropy.sphere.on.ratio>3,'An anisotropic highlight must stretch under a sphere lamp')
  check(Math.abs(anisotropy.sphere.energy/anisotropy.point.energy-1)<.15,
    'Under a sphere lamp anisotropy must keep the energy it keeps under a point')
  // One traced ray per pixel caught a small bright card in scattered
  // pixels down the brushed sphere: 38 under the lamp where the round lobe
  // shows the card in 5.
  for(const light of ['lamp','sun'])check(anisotropy.lone[light].on<=anisotropy.lone[light].off+1,
    'Anisotropy must not scatter lone bright pixels over the sphere under the '+light)
  check.equal(tangents.report.on.enabled,true)
  check.equal(tangents.report.off.enabled,false)
  check.equal(tangents.report.on.bytesPerVertex,44)
  check(tangents.tilt.on.mean<3&&tangents.tilt.on.p95<5,'A normal map must turn in the vertex tangent frame, smooth across faces')
  check(tangents.tilt.on.mean<.5*tangents.tilt.off.mean,'The vertex frame must follow a coarse sphere closer than screen gradients')
  check(tangents.green.north.on<3&&tangents.green.north.off<3,'A normal map\'s green must tilt up the image in either frame')
  check(tangents.brushed.fromDense.on<.7*tangents.brushed.fromDense.off,'A coarse brushed sphere must look more like a dense one with vertex tangents')
  check(tangents.brushed.steps.on<tangents.brushed.steps.off,'Vertex tangents must smooth the steps between a coarse sphere\'s faces')
  check.equal(eye.report.on.enabled,true)
  check.equal(eye.report.off.enabled,false)
  check(ratio(eye.pupil.on,eye.pupil.off)>1.02,'The cornea must magnify the iris and its pupil')
  check(ratio(eye.tone.on,eye.tone.off)<.95,'The limbus must darken the rim of the iris')
  check(eye.glint.on.crisp>.4&&eye.glint.off.crisp<.3,'The cornea\'s highlight must be sharp')
  check(eye.glintFromIris<1,'The cornea\'s highlight must lie over the iris')
  check(eye.irisSpecular.on<.7*eye.irisSpecular.off,'The iris under the cornea must not repeat the sclera\'s highlight')
  if(compact)check.equal(eye.traced.report.on,false)
  else{
    check.equal(eye.traced.report.on,true)
    check.equal(eye.traced.report.off,false)
    check(eye.traced.peak>.05,'Traced reflections must reach the cornea')
    check(eye.traced.crisp>.6&&eye.traced.fromIris<1,'The cornea must mirror the card as a sharp catchlight over the iris')
    check(eye.traced.share>.8,'Only the cornea may mirror the card, once')
  }
}
