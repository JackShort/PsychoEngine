// Image-space tests on the exact WebGPU renderer. No scene edits or command ports.
const check=(assert,pass,observed)=>({assert,pass,observed})
async function prepare({page,report,camera},loadAll=true){
  const view=await camera()
  const start=await page.evaluate(async({tick,all,view})=>{
    if(all)await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    if(tick)g.advance(tick)
    await follow(null,()=>view,restBefore(tick))
    const tiles=all?await settleTiles(first=>draw({...view,debug:0,cut:first})):null
    await draw({...view,cut:true,clearGi:!!tiles},8)
    return {digest:g.digest(),tick:g.tick(),frame:JSON.parse(r.report()),tiles}
  },{tick:report.tick,all:loadAll,view})
  if(report.tick!==start.tick)throw Error('Requested tick follows the end of the simulation')
  report.frame=start.frame
  report.initialDigest=start.digest
  if(start.tiles)report.virtualTiles=start.tiles
  return view
}

async function fieldStats(page){
  return await page.evaluate(async()=>{
    const frame=JSON.parse(r.report()), field=await r.probeField()
    let active=0,invalid=0,relocated=0,maxAge=0,maxEnergy=0,age=0,samples=0,lit=0
    const levels=[],neighbors=[]
    for(let l=0,offset=0;l<frame.lighting.grids.length;l++){
      const [w,h,d,size]=frame.lighting.grids[l]
      const [x,y,z,step]=frame.grid[l]
      // A probe keeps its slot while the grid moves, so cell 0 can lie anywhere.
      const [sx,sy,sz]=frame.gridShift[l]
      const cell=(slot,shift,n)=>(slot-shift+n)%n
      let ready=0
      for(let k=0;k<size;k++){
        const base=(offset+k)*36
        const [r,g,b]=field.subarray(base,base+3)
        const [px,py,pz,valid]=field.subarray(base+16,base+20)
        const elapsed=field[base+23]
        if(!valid){invalid++;continue}
        if(![px,py,pz,r,g,b,elapsed].every(Number.isFinite))throw Error('Non-finite probe data')
        active++;ready++
        const moved=Math.hypot(px-x-cell(k%w,sx,w)*step,py-y-cell(Math.floor(k/(w*d)),sy,h)*frame.spacingY[l],pz-z-cell(Math.floor(k/w)%d,sz,d)*step)
        if(moved>0.003)relocated++
        if(!elapsed)samples+=field[base+27]
        maxEnergy=Math.max(r,g,b,maxEnergy)
        if(r+g+b>.005)lit++
        maxAge=Math.max(maxAge,elapsed)
        age+=elapsed
        const distance=Math.hypot(px-frame.target[0],py-frame.target[1],pz-frame.target[2])
        if(distance<4.5)neighbors.push({id:offset+k,position:[px,py,pz],level:l,rgb:[r,g,b],distance,age:elapsed,rays:field[base+27]})
      }
      levels.push({size,ready})
      offset+=size
    }
    neighbors.sort((a,b)=>a.distance-b.distance)
    return {active,invalid,lit,relocated,maxAge,meanAge:age/Math.max(1,active),maxEnergy,levels,
       raysAtValidProbes:samples,nearest:neighbors.slice(0,8)}
  })
}
async function inspect(ctx){
  const {page,report,snap}=ctx
  const view=await prepare(ctx)
  await snap('color')
  const probe=await fieldStats(page)
  report.probe=probe
  const checks=[check('radiance.live',probe.lit>0&&probe.raysAtValidProbes>0&&probe.active>=probe.lit&&report.frame.mode===0,probe.lit)]
  for(const [label,debug]of [['direct',1],['indirect',2],['specular',3]]){
    await page.evaluate(async({view,debug})=>draw({...view,debug,jitter:false},2),{view,debug})
    await snap(label,debug)
  }
  report.geometry=await page.evaluate(async()=>JSON.parse(await r.gpuVisibility()))
  checks.push(check('state.unchanged',report.initialDigest===await page.evaluate(()=>g.digest()),report.initialDigest))
  Object.assign(report,{checks,verdict:checks.every(c=>c.pass)?'pass':'fail'})
}
async function visibility(ctx){
  const {page,report,snap,args}=ctx
  const view=await prepare(ctx)
  await snap('color')
  const mask=await page.evaluate(async({view,entity})=>{
    const asEntity=Object.entries(meta.labels).find(([,name])=>name===entity)
    let low
    if(asEntity)low=Number(asEntity[0])
    else if(/^[0-9]+$/.test(entity))low=Number(entity)
    if(!low)throw Error('Unknown object')
    window.inspectView={...view,debug:4,cut:true,jitter:false,mask:[0,0,0,0]}
    window.range=[low,low,0,0]
    await draw(inspectView,1)
    window.sceneTag=await r.objectIds()
    return {low,high:low,cloth:false}
  },{view,entity:args.entity})
  await snap('ids',4)
  const result=await page.evaluate(async()=>{
    await draw({...inspectView,mask:range},1)
    const own=await r.objectIds()
    const [width,height]=JSON.parse(r.report()).internal
    let x=width,y=height,right=-1,bottom=-1,visible=0,projected=0
    const count=new Map()
    const label=id=>meta.labels[id]||(id?'object_'+id:'uncovered')
    for(let i=0;i<own.length;i++)if(own[i]){
       const u=i%width,v=Math.floor(i/width)
       x=Math.min(x,u);y=Math.min(y,v);right=Math.max(right,u);bottom=Math.max(bottom,v)
       projected++
       const id=sceneTag[i]
       if(id===own[i])visible++
       else count.set(id,(count.get(id)||0)+1)
    }
    const occluders=[...count].sort((a,b)=>b[1]-a[1]).map(([tag,n])=>({id:label(tag),tag,pixels:n,coveredFraction:n/projected}))
    return {projected,visible,visibleFraction:projected?visible/projected:0,occluders:occluders.slice(0,32),
       bounds:projected?[x,y,right-x+1,bottom-y+1]:null,screen:[width,height],digest:g.digest()}
  })
  await snap('projected',4)
  const minimum=args.minimum??.8
  if(!(minimum>=0&&minimum<=1))throw Error('Minimum visible fraction must be between 0 and 1')
  const verdict=result.projected&&result.visibleFraction>=minimum&&report.initialDigest===result.digest?'pass':'fail'
  const cause=!result.projected?'outside_view_or_absent':result.visibleFraction<minimum?'occluded':'visible'
  Object.assign(report,result,{mask,minimum,cause,verdict,summary:{entity:args.entity,part:args.part||'model',
     visible:result.visible,projected:result.projected,bounds:result.bounds,minimum}})
}
async function residency(ctx){
  if(ctx.args.entity){
    const {inspectResidency}=await import('./geometry-residency.mjs')
    return inspectResidency(ctx)
  }
  const {page,report,snap,shots}=ctx
  const initial=await page.evaluate(()=>g.digest())
  const samples=[]
  const record=async (shot,view,frames=4,mask=false)=>{
    const data=await page.evaluate(async({view,frames,mask})=>{
      const config={...view,seconds:1.5,jitter:false,cut:true,audit:true}
      await draw(config,frames)
      const frame=JSON.parse(r.report())
      const gpu=JSON.parse(await r.gpuVisibility())
      let covered=null,missing=null,protectedPixels=null,occludedBy={}
      if(mask){
          const tag=Number(Object.entries(meta.labels).find(([,v])=>v==='arch')?.[0])
          if(!tag)throw Error('The valley coverage route needs an arch')
          await draw({...config,debug:4},1)
          const scene=await r.objectIds(),[width,height]=frame.internal
          await draw({...config,debug:4,mask:[tag,tag,0,0]},1)
          const ids=await r.objectIds()
          covered=0
          for(let i=0;i<ids.length;i++)covered+=Number(ids[i]===tag)
          if(window.coarseIds){
             const ring=5
             missing=0;protectedPixels=0
             for(let y=ring;y<height-ring;y++)for(let x=ring;x<width-ring;x++){
               const p=y*width+x
               if(ids[p]!==tag)continue
               let inside=true
               for(let j=-ring;j<=ring&&inside;j++)for(let i=-ring;i<=ring;i++){
                  if(ids[p+i+j*width]!==tag){inside=false;break}
               }
               if(inside){
                 protectedPixels++
                 if(coarseIds[p]!==tag)missing++
                 if(scene[p]===tag&&coarseScene[p]!==tag){
                   const other=meta.labels[coarseScene[p]]||coarseScene[p]
                   occludedBy[other]=(occludedBy[other]||0)+1
                 }
               }
             }
          }
          window.coarseIds=ids;window.coarseScene=scene
      }
      return {geometry:frame.geometry,gpu,covered,missing,occludedBy,protectedPixels,
         digest:g.digest(),memoryEstimate:frame.memoryEstimate}
    },{view,frames,mask})
    samples.push({shot,...data})
    return data
  }
  await record('valley',shots.overview,6)
  await snap('overview')
  const coarse=await record('arch-pending',shots.arch,7,true)
  await snap('coarse-ids',4)
  await record('arch-parent',shots.arch,6)
  await snap('coarse')
  const delayed=await page.evaluate(async()=>{
     const ids=[...r.requests()]
     await Promise.all(meta.pages.slice(1).filter(p=>p.name!=='arcade').map(p=>load(p.id)))
     return ids
  })
  const waiting=await record('arch-waiting',shots.arch,10,true)
  await page.evaluate(async()=>Promise.all(meta.pages.filter(p=>p.name==='arcade').map(p=>load(p.id))))
  const fine=await record('arch-refined',shots.arch,7,true)
  await snap('fine-ids',4)
  await record('arch-final',shots.arch,10)
  await snap('fine')
  const sweep=await page.evaluate(async shots=>{
    const key=[shots.arch,shots.overview,shots.rider,shots.overview]
    let delay=0
    const path=[]
    for(let i=1;i<key.length;i++){
      const a=key[i-1],b=key[i],frames=36
      for(let n=1;n<=frames;n++){
         const f=n/frames,t=f*f*(3-2*f)
         const interp=(a,b)=>a*(1-t)+b*t
         const mix=(a,b)=>a.map((x,k)=>interp(x,b[k]))
         const cam={eye:mix(a.eye,b.eye),target:mix(a.target,b.target),fov:interp(a.fov,b.fov),seconds:2+((i-1)*frames+n)/60,audit:true}
         await draw(cam,1)
         const {geometry}=JSON.parse(r.report())
         if(geometry.parentCandidates)delay++
         if(n%6===0)path.push({eye:cam.eye})
      }
    }
    return {path,delay}
  },{arch:shots.arch,overview:shots.overview,rider:shots.rider})
  await record('saddle',shots.rider,14)
  await snap('saddle')
  const seek=await page.evaluate(async shots=>{
      g.advance(130)
      await draw({...shots.rider,seconds:130/60},4)
      g.seek(0)
      await draw({...shots.overview,seconds:0,cut:true,clearGi:true},1)
      const frame=JSON.parse(r.report())
      return {digest:g.digest(),reset:frame.reset,invalidated:frame.lighting.invalidated,probes:frame.lighting.probes}
  },{overview:shots.overview,rider:shots.rider})
  const cuts=(item)=>item.gpu.refinement?.domains??[]
  const fallback=(item)=>item.geometry.parentCandidates+cuts(item).reduce((n,d)=>n+d.substitutions,0)
  const candidate=samples.flatMap(cuts)
  const checks=[
    check('parent.coverage',coarse.covered>0&&fine.protectedPixels>250&&fine.missing===0,
      {parentPixels:coarse.covered,finePixels:fine.covered,protected:fine.protectedPixels,missing:fine.missing,coarseTags:fine.occludedBy,preloadChanges:waiting.occludedBy}),
    check('detail.delayed',delayed.length>0&&fallback(waiting)>0&&fallback(fine)===0,delayed),
    check('gpu.counters',samples.every(s=>s.gpu.visible>0&&s.gpu.visible+s.gpu.culled===s.geometry.clusters&&s.gpu.indices>0),samples.map(s=>s.gpu.visible)),
    check('sweep.steady',sweep.delay===0,sweep.delay),
    check('replay.reset',seek.reset===1&&seek.invalidated===seek.probes&&seek.digest===initial,seek),
    check('camera.independent',samples.every(s=>s.digest===initial),initial)
  ]
  if(candidate.length){
    checks.push(check('cluster.partition',samples.every(s=>s.gpu.refinement.valid),candidate.map(d=>d.invalidRanges)))
    checks.push(check('cluster.proxies',waiting.gpu.refinement.proxies.digest===fine.gpu.refinement.proxies.digest,fine.gpu.refinement.proxies))
  }
  const compact=({refinement,...gpu})=>({...gpu,domains:refinement?.domains})
  Object.assign(report,{checks,sweep,samples,verdict:checks.every(c=>c.pass)?'pass':'fail',
    geometry:{parent:compact(coarse.gpu),refined:compact(fine.gpu),pages:fine.geometry.resident,protectedPixels:fine.protectedPixels,missing:fine.missing,
      peakProjectedError:Math.max(0,...candidate.map(c=>c.projectedError)),peakMissingError:Math.max(0,...candidate.map(c=>c.missingError)),
      pageMisses:samples.reduce((n,s)=>n+(s.gpu.refinement?.pageMisses??0),0),
      substitutions:candidate.reduce((n,c)=>n+c.substitutions,0),peakRendererBytes:Math.max(...samples.map(s=>s.memoryEstimate)),
      peakResidentPageBytes:Math.max(...samples.map(s=>s.geometry.residentPageBytes))}})
}
export async function measure(ctx){
  switch(ctx.operation){
    case 'gi.inspect':return inspect(ctx)
    case 'gi.measure':{
       const {lightingGate}=await import('./gi.mjs')
       return lightingGate({...ctx,fieldStats})
    }
    case 'view.visibility':return visibility(ctx)
    case 'geometry.residency':return residency(ctx)
    default:throw Error('Unknown inspection')
  }
}
