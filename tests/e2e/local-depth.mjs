// Measure local light depth against a draw of the same frame with one
// feature switched off: the shadow atlas with more mapped lights than the
// earlier twelve views, soft shadows from a spot's source, and rectangle and
// tube lights over a smooth and a rough floor. Readings are linear HDR from
// the diagnostic views, so indirect light does not enter them. GPU times
// come from separate ordinary draws, since diagnostic views skip the clock.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [folder]=process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const aspect=960/540
const round=v=>typeof v==='number'?+v.toFixed(4):v
const tidy=o=>JSON.parse(JSON.stringify(o,(k,v)=>round(v)))
const sub=(a,b)=>a.map((v,i)=>v-b[i]),dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
const unit=a=>a.map(v=>v/Math.hypot(...a))
const median=v=>{const s=[...v].sort((a,b)=>a-b);return s.length?s[s.length>>1]:null}

// Where a world point lands in the frame, as fractions from the top left.
function project(camera,point){
  const dir=unit(sub(camera.target,camera.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
  const v=sub(point,camera.eye),z=dot(v,dir),t=Math.tan(camera.fov*Math.PI/360)
  return [.5+dot(v,right)/(2*z*t*aspect),.5-dot(v,up)/(2*z*t)]
}
// Draws `variants` of one camera in a diagnostic view. `tracks` are named
// lists of frame positions, each read as a 3 x 3 pixel mean; `windows` are
// named frame regions returned whole.
async function compare(page,camera,variants,{frames=40,tracks={},windows={}}={}){
  return page.evaluate(async({camera,variants,frames,tracks,windows})=>{
    const before=g.digest()
    const out={tracks:{},windows:{},report:{},shadows:{}}
    for(const [name,extra] of Object.entries(variants)){
      const c={...camera,jitter:false,effects:false,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,frames)
      const report=JSON.parse(r.report())
      const [w,h]=report.internal.slice(2)
      const px=await r.linearPixels(0,0,w,h)
      const lum=(x,y)=>{const i=3*(y*w+x);return (px[i]+px[i+1]+px[i+2])/3}
      for(const [track,points] of Object.entries(tracks)){
        (out.tracks[track]??={})[name]=points.map(([u,v])=>{
          let sum=0
          for(let dy=-1;dy<=1;dy++)for(let dx=-1;dx<=1;dx++){
            const x=Math.min(w-1,Math.max(0,Math.round(u*w-.5)+dx)),y=Math.min(h-1,Math.max(0,Math.round(v*h-.5)+dy))
            sum+=lum(x,y)/9
          }
          return sum
        })
      }
      for(const [win,[u0,v0,u1,v1]] of Object.entries(windows)){
        const x0=Math.floor(u0*w),y0=Math.floor(v0*h),x1=Math.ceil(u1*w),y1=Math.ceil(v1*h)
        const values=[]
        for(let y=y0;y<y1;y++)for(let x=x0;x<x1;x++)values.push(lum(x,y))
        ;(out.windows[win]??={})[name]={width:x1-x0,height:y1-y0,values}
      }
      out.report[name]=report.shading
      out.shadows[name]=report.localShadows
    }
    if(g.digest()!==before)throw Error('Lighting changed the authoritative game')
    return out
  },{camera,variants,frames,tracks,windows})
}
// Forward pass time of each variant over ordinary draws. The clock
// resolves 32 frames at a time and this GPU changes its clock under load,
// so variants alternate in blocks and each block's median is paired with
// the first variant's in the same block. Every resolved frame counts.
async function timing(page,camera,variants,blocks=3,frames=64){
  const runs=await page.evaluate(async({camera,variants,blocks,frames})=>{
    const out={}
    for(let block=0;block<blocks;block++)for(const [name,extra] of Object.entries(variants)){
      const c={...camera,jitter:false,effects:false,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,40)
      r.timings()
      const ms=[]
      for(let i=0;i<frames;i++){
        await draw(c,1)
        const t=r.timings()
        for(let k=0;k+12<=t.length;k+=12)if(t[k+6]>0)ms.push(t[k+6])
      }
      ms.sort((a,b)=>a-b)
      ;(out[name]??=[]).push(ms.length?ms[ms.length>>1]:null)
    }
    return out
  },{camera,variants,blocks,frames})
  const [first]=Object.keys(variants)
  return Object.fromEntries(Object.entries(runs).map(([name,v])=>[name,{forwardMs:median(v),blocks:v,
    deltaMs:median(v.map((x,i)=>x-runs[first][i]))}]))
}
// Metres of an edge between 10% and 90% of its light along a track.
const edge=(line,step)=>{const lo=Math.min(...line),hi=Math.max(...line);return step*line.filter(v=>v>lo+.1*(hi-lo)&&v<lo+.9*(hi-lo)).length}
// Whether the segment from p to q passes through an axis-aligned box.
function hits(p,q,[lo,hi]){
  let t0=0,t1=1
  for(let k=0;k<3;k++){
    const d=q[k]-p[k]
    if(Math.abs(d)<1e-12){if(p[k]<lo[k]||p[k]>hi[k])return false;continue}
    let a=(lo[k]-p[k])/d,b=(hi[k]-p[k])/d
    if(a>b)[a,b]=[b,a]
    t0=Math.max(t0,a);t1=Math.min(t1,b)
    if(t0>t1)return false
  }
  return true
}
// Share of a sphere source that p sees past a box: the disk the sphere
// shows, sampled uniformly on a Vogel spiral.
function seen(p,centre,radius,box,samples=2048){
  const d=unit(sub(centre,p)),a=unit(cross(d,Math.abs(d[1])<.9?[0,1,0]:[1,0,0])),b=cross(d,a)
  let open=0
  for(let i=0;i<samples;i++){
    const r=radius*Math.sqrt((i+.5)/samples),t=i*2.399963229728653
    const q=centre.map((c,k)=>c+r*(Math.cos(t)*a[k]+Math.sin(t)*b[k]))
    if(!hits(p,q,box))open++
  }
  return open/samples
}
// Irradiance on an upward floor per unit intensity, at offset (dx, dz) from
// the point below a source at height h, by midpoint quadrature. A one-sided
// Lambertian rectangle of half sides hx and hz facing down has radiance
// I/(hx hz); an isotropic line of half length `half` along x carries I/(2
// half) per metre; a point is the control.
function rectIrradiance(hx,hz,h,dx,dz,n=400){
  let sum=0
  const ax=2*hx/n,az=2*hz/n
  for(let i=0;i<n;i++)for(let j=0;j<n;j++){
    const x=-hx+(i+.5)*ax-dx,z=-hz+(j+.5)*az-dz,r2=x*x+z*z+h*h
    sum+=h*h/(r2*r2)*ax*az
  }
  return sum/(hx*hz)
}
function lineIrradiance(half,h,dx,dz,n=4000){
  let sum=0
  const a=2*half/n
  for(let i=0;i<n;i++){
    const x=-half+(i+.5)*a-dx,r2=x*x+dz*dz+h*h
    sum+=h/Math.pow(r2,1.5)*a
  }
  return sum/(2*half)
}
const pointIrradiance=(h,dx,dz)=>h/Math.pow(dx*dx+dz*dz+h*h,1.5)
// The specular term of main.wgsl for a dielectric floor, light included.
function specular(n,v,l,rough,f0=.04){
  const hv=unit(v.map((c,k)=>c+l[k])),nh=Math.max(0,dot(n,hv)),nv=Math.max(0,dot(n,v)),nl=Math.max(0,dot(n,l))
  const a=Math.max(.034,rough*rough),k=(rough+1)**2*.125
  const distribution=a*a/Math.max(1e-4,Math.PI*(nh*nh*(a*a-1)+1)**2)
  const geom=.25/Math.max(.001,(nv*(1-k)+k)*(nl*(1-k)+k))
  return Math.min(4,(f0+(1-f0)*(1-Math.max(0,dot(v,hv)))**5)*distribution*geom*nl)
}
// Specular light of unit intensity from a source above a floor patch,
// summed over every `stride`th pixel of a frame region: quadrature over the
// source with the engine's lobe at each sample, or the point at its centre.
function glossReference(view,[u0,v0,u1,v1],centre,shape,rough,stride=3){
  const w=960,h=540,t=Math.tan(view.fov*Math.PI/360)
  const dir=unit(sub(view.target,view.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
  const samples=shape==='rect'?Array.from({length:128},(_,i)=>[-.8+(i%32+.5)*.05,0,-.1+((i/32|0)+.5)*.05,.0025/.08]):
    shape==='tube'?Array.from({length:64},(_,i)=>[-.8+(i+.5)*.025,0,0,.025/1.6]):[[0,0,0,1]]
  let total=0
  for(let y=Math.floor(v0*h);y<Math.ceil(v1*h);y+=stride)for(let x=Math.floor(u0*w);x<Math.ceil(u1*w);x+=stride){
    const ray=unit(dir.map((d,k)=>d+right[k]*(2*(x+.5)/w-1)*t*aspect-up[k]*(2*(y+.5)/h-1)*t))
    if(ray[1]>=0)continue
    const p=view.eye.map((e,k)=>e+ray[k]*(.04-view.eye[1])/ray[1])
    if(Math.abs(p[0]-centre[0])>2||p[2]<77||p[2]>83)continue
    const v=ray.map(c=>-c),c=sub(centre,p),window=Math.max(0,1-dot(c,c)/25)**2
    for(const [dx,dy,dz,weight] of samples){
      const q=sub([centre[0]+dx,centre[1]+dy,centre[2]+dz],p),r2=dot(q,q),l=q.map(c=>c/Math.sqrt(r2))
      // A panel facing down sends its radiance at the cosine it shows p.
      total+=window*weight*(shape==='rect'?l[1]:1)*specular([0,1,0],v,l,rough)/r2
    }
  }
  return total
}
// The region of a highlight: pixels of at least half the peak joined to the
// peak, with its bounding box in pixels and its total.
function highlight({width,height,values}){
  let peak=0,at=0
  values.forEach((v,i)=>{if(v>peak){peak=v;at=i}})
  const inside=new Uint8Array(values.length),stack=[at]
  inside[at]=1
  let x0=width,x1=0,y0=height,y1=0,count=0
  while(stack.length){
    const i=stack.pop(),x=i%width,y=(i/width)|0
    count++;x0=Math.min(x0,x);x1=Math.max(x1,x);y0=Math.min(y0,y);y1=Math.max(y1,y)
    for(const [nx,ny] of [[x+1,y],[x-1,y],[x,y+1],[x,y-1]]){
      if(nx<0||ny<0||nx>=width||ny>=height)continue
      const j=ny*width+nx
      if(!inside[j]&&values[j]>=.5*peak){inside[j]=1;stack.push(j)}
    }
  }
  const w=x1-x0+1,h=y1-y0+1
  return {peak,widthPx:w,heightPx:h,aspect:w/h,pixels:count,total:values.reduce((a,v)=>a+v,0)}
}

const results={}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  const output=join(folder,'local-depth-'+profile)
  await mkdir(output,{recursive:true})
  const row=results[profile]={}
  await fixture(async(page,errors)=>{
    await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id);g.advance(10)})
    const clock=await page.evaluate(()=>JSON.parse(r.report()).device.timestampsAvailable)

    // Many mapped lights. Loading the pages emptied the atlas, so the first
    // draws fill it at the profile's update budget. Each of 24 points has a
    // post beside it that only its own depth map can shadow; the proxy
    // control cannot, since the posts have gi:false.
    const manyView={eye:[0,20,41],target:[0,0,40],fov:55}
    const fill=await page.evaluate(async camera=>{
      const c={...camera,jitter:false,effects:false,seconds:g.tick()/60}
      const frames=[],stages=new Map()
      r.timings()
      for(let i=0;i<90;i++){
        await draw(c,1)
        const m=JSON.parse(r.report()).localShadows
        frames.push({views:m.views,requests:m.requests,updated:m.updated})
        for(const s of m.timings??[])stages.set(s.frame+'/'+s.stage,s)
      }
      return {frames,stages:[...stages.values()]}
    },manyView)
    const filled=fill.frames.findIndex(f=>f.views===f.requests&&f.requests>0)+1
    // Each post's shadow falls toward x = 0. The open point mirrors it.
    const lights=Array.from({length:24},(_,i)=>[(i%6)*4-10,.04,34+Math.floor(i/6)*4])
    const inward=x=>x<0?1.1:-1.1
    const many=await compare(page,{...manyView,debug:1},{maps:{},proxy:{shading:{localShadowMaps:false}}},{frames:compact?80:44,tracks:{
      shadow:lights.map(([x,y,z])=>project(manyView,[x+inward(x),y,z])),
      open:lights.map(([x,y,z])=>project(manyView,[x-inward(x),y,z]))}})
    await page.screenshot({path:join(output,'many-lights.png')})
    const kept=name=>many.tracks.shadow[name].map((v,i)=>v/many.tracks.open[name][i])
    const shadowed=name=>kept(name).filter(v=>v<.5).length
    const atlas=many.shadows.maps
    const manyTime=await timing(page,manyView,{maps:{},proxy:{shading:{localShadowMaps:false}}})
    const staticMs=median(fill.stages.filter(s=>s.stage==='static').map(s=>s.gpu))
    row.many={filledAfterFrames:filled,staticBatchMs:staticMs,staticBatchSamples:fill.stages.filter(s=>s.stage==='static').length,staticBatchFaces:atlas.updateBudget,
      shadowed:{maps:shadowed('maps'),proxy:shadowed('proxy')},kept:{maps:kept('maps'),proxy:kept('proxy')},
      atlas:{edge:atlas.atlas,wanted:atlas.wantedAtlas,wantedTexels:atlas.wantedTexels,resizes:atlas.resizes,requests:atlas.requests,views:atlas.views,culled:atlas.culled,fallback:atlas.fallback,
        cached:atlas.cached,usedTexels:atlas.usedTexels,freeTexels:atlas.freeTexels,bytes:atlas.bytes,depthBytes:atlas.depthBytes,
        staticBytes:atlas.staticBytes,pluginBytes:atlas.pluginBytes,bookBytes:atlas.bookBytes,budgetBytes:atlas.budgetBytes,
        tiles:[...new Set(atlas.assignments.map(a=>a.texels))]},
      timing:manyTime}
    console.log(profile,'many lights',tidy(row.many))
    // The spot of the penumbra row adds one face, culled from this view.
    check.equal(atlas.requests+atlas.culled,145)
    check.equal(atlas.assignments.filter(a=>a.source.startsWith('many_')&&a.state!=='parked').length,144,'24 points request six faces each')
    check(atlas.views>12,'The atlas must hold more views than the earlier twelve')
    check.equal(atlas.views,atlas.requests,'Every requested face must hold a tile')
    check.equal(atlas.fallback,0)
    check(filled>0&&filled<=Math.ceil(atlas.requests/atlas.updateBudget)+2,'The atlas must fill at its update budget: '+filled)
    check.equal(atlas.updateBudget,compact?2:4)
    // The atlas holds what this view wants, not the project's every face.
    check.equal(atlas.atlas,atlas.wantedAtlas)
    check(atlas.atlas<(compact?2048:4096),'A view of small tiles must not take the largest atlas: '+atlas.atlas)
    check.equal(atlas.depthBytes,atlas.atlas**2*4)
    check(atlas.bytes<=atlas.budgetBytes)
    check.equal(atlas.pluginLayers,0)
    check.equal(shadowed('maps'),24,'Every post must cast its own shadow: '+kept('maps').map(round))
    check.equal(shadowed('proxy'),0,'The proxy control cannot see a post')
    check.equal(many.report.proxy.localShadowMaps.enabled,false)
    check.equal(many.shadows.proxy.views,0)
    if(clock)check(staticMs>0,'No measured static depth batch')

    // Resizing. Close to the lights the same faces want larger tiles: the
    // atlas grows on the next frame. Back at the far view it keeps that
    // size for SHRINK_FRAMES frames, then shrinks, carrying every tile so
    // no face falls back to proxies. The posts stay shadowed after it.
    const closeView={eye:[-8,3.5,45],target:[-6,0,38],fov:55}
    const resize=await page.evaluate(async([near,far])=>{
      const step=async(camera,n)=>{
        const out=[]
        for(let i=0;i<n;i++){
          await draw({...camera,jitter:false,effects:false,seconds:g.tick()/60},1)
          const m=JSON.parse(r.report()).localShadows
          out.push({atlas:m.atlas,wanted:m.wantedAtlas,shrink:m.shrinkAtlas,resizes:m.resizes,views:m.views,requests:m.requests,fallback:m.fallback,
            updated:m.updated,cached:m.cached,bytes:m.depthBytes,shrinkFrames:m.shrinkFrames})
        }
        return out
      }
      const shrink=JSON.parse(r.report()).localShadows.shrinkFrames
      return {near:await step(near,90),far:await step(far,shrink+20)}
    },[closeView,manyView])
    const grewAt=resize.near.findIndex(f=>f.atlas>atlas.atlas)
    const settled=resize.near.at(-1)
    const shrankAt=resize.far.findIndex(f=>f.atlas<settled.atlas)
    const around=resize.far.slice(Math.max(0,shrankAt-1),shrankAt+2)
    row.resize={far:atlas.atlas,near:settled.atlas,grewAtFrame:grewAt+1,nearWanted:settled.wanted,nearFilled:resize.near.findIndex(f=>f.views===f.requests&&f.atlas===settled.atlas)+1,
      shrankAtFrame:shrankAt+1,shrinkFrames:settled.shrinkFrames,afterShrink:resize.far.at(-1),aroundShrink:around,nearBytes:settled.bytes,farBytes:resize.far.at(-1).bytes}
    console.log(profile,'resize',tidy(row.resize))
    check(grewAt>=0&&grewAt<=1,'The atlas must grow on the frame after the view wants more: '+grewAt)
    check(settled.atlas>atlas.atlas&&settled.atlas===settled.wanted)
    check.equal(settled.views,settled.requests,'Every close face must hold a tile')
    check(shrankAt+1>=settled.shrinkFrames&&shrankAt+1<=settled.shrinkFrames+4,'The atlas must shrink after its delay: '+(shrankAt+1))
    // Back to what the far view wants: a tile one level larger than its
    // face wants halves as it moves.
    check.equal(resize.far.at(-1).atlas,atlas.atlas)
    for(const f of around)check.equal(f.fallback,0,'A shrink must carry the far tiles: '+JSON.stringify(around))
    const again=await compare(page,{...manyView,debug:1},{maps:{}},{frames:4,tracks:{
      shadow:lights.map(([x,y,z])=>project(manyView,[x+inward(x),y,z])),
      open:lights.map(([x,y,z])=>project(manyView,[x-inward(x),y,z]))}})
    const keptAgain=again.tracks.shadow.maps.map((v,i)=>v/again.tracks.open.maps[i])
    check.equal(keptAgain.filter(v=>v<.5).length,24,'The posts must stay shadowed through a resize: '+keptAgain.map(round))

    // Soft shadows. A spot with a 12 cm sphere source lights a fin 2.5 m
    // tall. Lines across the fin's shadow edge at 0.3, 1.2 and 2.4 m from
    // the fin meet the edge where it comes from the fin's side at 0.56, 1.5
    // and 2.2 m above the floor. The reference casts rays from each point to
    // the source past the fin.
    const softView={eye:[1.5,6,3],target:[1.5,0,0],fov:45}
    const key=[-2,4,0],fin=[[-.05,0,-1],[.05,2.5,1]]
    const distances=[.3,1.2,2.4],span=.3,step=2*span/80
    const lines=Object.fromEntries(distances.map(x=>{
      const z=-(x+2)/2
      return [x,Array.from({length:81},(_,k)=>[x,.04,z-span+k*step])]
    }))
    const soft=await compare(page,{...softView,debug:1},{soft:{},hard:{shading:{localSoftShadows:false}}},{
      tracks:Object.fromEntries(Object.entries(lines).map(([x,points])=>[x,points.map(p=>project(softView,p))]))})
    await page.screenshot({path:join(output,'penumbra.png')})
    const edges=Object.fromEntries(distances.map(x=>[x,{
      soft:edge(soft.tracks[x].soft,step),hard:edge(soft.tracks[x].hard,step),
      reference:edge(lines[x].map(p=>seen(p,key,.12,fin)),step)}]))
    const softTime=await timing(page,softView,{soft:{},hard:{shading:{localSoftShadows:false}}})
    const keyTile=soft.shadows.soft.assignments.find(a=>a.source==='soft_key')
    row.penumbra={edges,settings:soft.report.soft.localSoftShadows,keyTexels:keyTile?.texels,
      timing:softTime}
    console.log(profile,'penumbra',tidy(row.penumbra))
    check.equal(soft.report.soft.localSoftShadows.enabled,!compact)
    check.equal(soft.report.hard.localSoftShadows.blockerTaps,0)
    check.equal(soft.report.hard.localSoftShadows.comparisonTaps,compact?1:4)
    for(const x of distances)check(edges[x].hard<(compact?.1:.07),'The fixed comparison must keep a narrow edge at '+x+' m')
    const [near,mid,far]=distances.map(x=>edges[x])
    if(!compact){
      check(near.soft<.08,'A shadow must stay sharp beside its caster')
      check(far.soft>2.5*near.soft&&mid.soft>near.soft&&far.soft>mid.soft,'A shadow must widen away from its caster')
      // The hard edge is the width the map and the pixel mean add alone.
      for(const e of [mid,far])check(Math.abs(e.soft-e.reference)<.35*e.reference+e.hard,
        'A soft edge must match the source: '+JSON.stringify(tidy(e)))
    }else{
      for(const x of distances)check(Math.abs(edges[x].soft-edges[x].hard)<=step,'The compact profile keeps the fixed comparison')
    }

    // Area lights. A 1.6 m by 0.2 m rectangle hangs 1.16 m above a smooth
    // and a rough floor, and a 1.6 m tube above a third. The control draws
    // each as a point at its centre with the same intensity. Diffuse light
    // is compared with quadrature of each shape; highlights are compared by
    // their shape in the specular view.
    const h=1.16,floors={rect_smooth:-3,rect_rough:1.5,tube_rough:6}
    const probes={below:[0,0],along:[.6,0],end:[1.2,0],across:[0,.4]}
    const area={diffuse:{},highlights:{}}
    for(const [name,x0] of Object.entries(floors)){
      const view={eye:[x0,4,82],target:[x0,0,80],fov:50}
      const lit=await compare(page,{...view,debug:1},{area:{},point:{shading:{areaLights:false}}},{frames:12,tracks:
        Object.fromEntries(Object.entries(probes).map(([k,[dx,dz]])=>[k,[project(view,[x0+dx,.04,80+dz])]]))})
      const shape=name.startsWith('rect')?(dx,dz)=>rectIrradiance(.8,.1,h,dx,dz):(dx,dz)=>lineIrradiance(.8,h,dx,dz)
      area.diffuse[name]=Object.fromEntries(Object.entries(probes).map(([k,[dx,dz]])=>[k,{
        measured:lit.tracks[k].area[0]/lit.tracks[k].point[0],expected:shape(dx,dz)/pointIrradiance(h,dx,dz)}]))
      if(name==='rect_rough')await page.screenshot({path:join(output,'area-diffuse.png')})
      // A camera 1 m above the floor and 3 m back sees the source's mirror
      // image at the frame's centre.
      const mirror=80+3*h/(h+1)
      const glossView={eye:[x0,1.04,83],target:[x0,.04,mirror],fov:40}
      const gloss=await compare(page,{...glossView,debug:3},{area:{},point:{shading:{areaLights:false}}},{frames:12,
        windows:{spot:[.1,.25,.9,.8]}})
      await page.screenshot({path:join(output,'highlight-'+name+'.png')})
      const ends=[-.8,.8].map(dx=>project(glossView,[x0+dx,.04-h,80])[0])
      const rough=name.endsWith('smooth')?.08:.6,centre=[x0,1.2,80],region=[.1,.25,.9,.8]
      area.highlights[name]={area:highlight(gloss.windows.spot.area),point:highlight(gloss.windows.spot.point),
        imageWidthPx:(ends[1]-ends[0])*960,
        expectedTotal:glossReference(glossView,region,centre,name.split('_')[0],rough)/glossReference(glossView,region,centre,'point',rough)}
      area.settings=lit.report.area.areaLights
      area.control=lit.report.point.areaLights
    }
    const areaTime=await timing(page,{eye:[1.5,5,86],target:[1.5,0,80],fov:60},{area:{},point:{shading:{areaLights:false}}})
    area.timing=areaTime
    row.area=area
    console.log(profile,'area diffuse',tidy(area.diffuse))
    console.log(profile,'area highlights',tidy(Object.fromEntries(Object.entries(area.highlights).map(([k,v])=>
      [k,{area:{...v.area},point:{...v.point},imageWidthPx:v.imageWidthPx,totalRatio:v.area.total/v.point.total,expectedTotal:v.expectedTotal}]))))
    console.log(profile,'forward ms',tidy({many:row.many.timing,penumbra:row.penumbra.timing,area:area.timing}))
    check.equal(area.settings.enabled,true)
    check.equal(area.control.enabled,false)
    for(const [name,probe] of Object.entries(area.diffuse))for(const [k,{measured,expected}] of Object.entries(probe))
      check(Math.abs(measured/expected-1)<.05,`${name} ${k}: diffuse ${measured} against ${expected}`)
    const {rect_smooth:smooth,rect_rough:rough,tube_rough:tube}=area.highlights
    // On a smooth floor the rectangle widens the point's highlight along
    // its length and leaves its height about as it was.
    check(smooth.area.widthPx>4*smooth.point.widthPx&&smooth.area.heightPx<1.5*smooth.point.heightPx,'A rectangle must draw a long highlight on a smooth floor')
    check(smooth.area.aspect>3*smooth.point.aspect)
    check(Math.abs(smooth.area.widthPx/smooth.imageWidthPx-1)<.3,'A smooth highlight must span the rectangle\'s mirror image')
    check(rough.area.aspect>1.5*rough.point.aspect,'A rectangle must stretch the highlight on a rough floor')
    check(rough.area.widthPx>smooth.area.widthPx,'A rough floor must widen the highlight')
    check(tube.area.aspect>1.5*tube.point.aspect,'A tube must stretch its highlight')
    // Highlights integrate the engine's lobe over the source, so each total
    // follows quadrature of that lobe, the smooth floor's capped peak too.
    for(const [name,v] of Object.entries({rect_smooth:smooth,rect_rough:rough,tube_rough:tube})){
      const ratio=v.area.total/v.point.total
      check(Math.abs(ratio/v.expectedTotal-1)<.1,`${name}: highlight energy ${ratio} against ${v.expectedTotal}`)
    }
    if(clock)for(const t of [manyTime,softTime,areaTime])for(const v of Object.values(t))check(v.forwardMs>0,'No forward pass timing')
    check.deepEqual(errors,[])
  },{root:game.export,client:content,content,width:960,height:540,compact})
}
const strip=o=>JSON.parse(JSON.stringify(o,(k,v)=>k==='kept'?undefined:v))
await writeFile(join(folder,'local-depth.json'),JSON.stringify({build:game.build,results:strip(results)},null,2))
console.log('Local depth test passed',game.build)
