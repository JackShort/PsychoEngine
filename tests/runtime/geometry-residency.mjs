// Reusable static geometry check. Measurements and camera observations are
// deliberately sequential. A page is never installed mid-presentation.
export async function geometrySweep({page,view,entity,snap,overview,extra=false,content='.'}) {
  const ready=await page.evaluate(async({entity,view,overview})=>{
    if(!r.clusterSnapshot)throw Error('Rebuild the player to run the clustered residency check')
    const hierarchy=[...(meta.prototypeHierarchy??[]),...(meta.visuals?.hierarchy??[])]
    // The nodes' pages, and those of whole levels, which come and go as well.
    const pages=new Set(hierarchy.flatMap(g=>[...g.nodes.map(n=>n.geometry[0]),...(g.apex??[]).map(a=>a.page)]).filter(Boolean))
    const roots=[...new Set(hierarchy.flatMap(g=>g.nodes.slice(0,g.roots).map(n=>n.geometry[0])).filter(Boolean))]
    if(!pages.size)throw Error('No eligible static hierarchy in the current scene')
    const near={...view,debug:0,jitter:false,cut:true,audit:true,seconds:view.seconds??1.5}
    if(!near.eye||!near.target)throw Error('Choose a camera with an eye and target')
    const far={...near,...(overview??{eye:near.eye.map((v,i)=>near.target[i]+9*(v-near.target[i]))})}
    // Keep the conventional geometry in an identical state for every pair.
    for(const p of meta.pages.slice(1))if(!pages.has(p.id))await load(p.id)
    const digest=g.digest()
    const rows=[]
    const tag=Number(Object.entries(meta.labels).find(([key,value])=>entity===key||entity===value)?.[0])
    if(!tag)throw Error('Choose a static entity or tag from view.records labels')
    const sum=(a,key)=>a.reduce((n,d)=>n+d[key],0)
    async function sample(name,camera=near,details=false){
      await draw(camera)
      const s=JSON.parse(await r.clusterSnapshot(0,details?8192:0))
      const frame=JSON.parse(r.report())
      if(s.frame!==frame.frame||!s.valid)throw Error(name+' '+s.errors.join(', '))
      const domains=s.domains
      const row={
        name,camera,frame:s.frame,cutValid:s.valid,digest:g.digest(),proxies:s.proxies,
        nodes:s.count,selected:s.selected,commands:sum(domains,'nonemptyCommands'),indices:sum(domains,'indices'),
        supportIndices:domains.reduce((n,d)=>n+(d.supportIndices??0),0),
        refined:sum(domains,'refined'),substitutions:sum(domains,'substitutions'),frustum:sum(domains,'frustum'),
        occluded:sum(domains,'occluded'),leaves:sum(domains,'leafDraws'),misses:s.pageMisses,
        apexDraws:sum(domains,'apexDraws'),shedDraws:sum(domains,'shedDraws'),demand:sum(domains,'demand'),
        outputLimit:domains.reduce((n,d)=>n+d.gpu.outputLimit,0),errorScale:Math.max(...domains.map(d=>d.gpu.errorScale)),
        levels:[...new Set(domains.flatMap(d=>d.levels))].sort((a,b)=>a-b),
        projectedError:Math.max(0,...domains.map(d=>d.projectedError)),
        missingError:Math.max(0,...domains.map(d=>d.missingError)),
        requests:[...r.requests()].filter(id=>pages.has(id)),
        resident:s.pages.filter(p=>p.resident&&pages.has(p.id)).length,
        residentBytes:s.residentPageBytes,geometryBufferBytes:s.geometryBufferBytes,
        cutBufferBytes:s.cutBufferBytes,rendererBytes:frame.memoryEstimate,wasmBytes:wasm.memory.buffer.byteLength,
        feedback:domains.map(d=>[d.domain,d.gpu.feedbackFrame,d.gpu.failed,d.gpu.skipped]),
        subjects:details?s.clusters.filter(t=>t.tag===tag&&t.selected).length:undefined
      }
      rows.push(row)
      return row
    }
    let parent,mixed
    async function measure(mode){
      await draw({...near,debug:4,clusterError:0,mask:[tag,tag,0,0]})
      const ids=await r.objectIds()
      const [width,height]=JSON.parse(r.report()).internal
      const count=ids.reduce((s,k)=>s+Number(k===tag),0)
      if(mode==='parent'){parent=ids;return count}
      if(mode==='mixed'){mixed=ids;return count}
      // Erode the final subject silhouette by five physical pixels. A
      // coverage gap is a missing subject ID strictly inside that region.
      const radius=5,side=2*radius+1
      const stride=width+1
      const coverage=new Uint32Array(stride*(height+1))
      for(let y=0;y<height;y++){
        let total=0
        for(let x=0;x<width;x++){
          total+=Number(ids[x+y*width]===tag)
          coverage[x+1+(y+1)*stride]=total+coverage[x+1+y*stride]
        }
      }
      let protectedPixels=0,missing=0,mixedMissing=0,silhouetteChanges=0
      for(let i=0;i<ids.length;i++)silhouetteChanges+=Number((ids[i]===tag)!==(parent[i]===tag))
      for(let y=0;y+side<=height;y++)for(let x=0;x+side<=width;x++){
        const i=y*stride+x
        const area=coverage[i]+coverage[i+side*(stride+1)]-coverage[i+side]-coverage[i+side*stride]
        if(area!==side*side)continue
        protectedPixels++
        const j=(y+radius)*width+x+radius
        if(parent[j]!==tag)missing++
        if(mixed[j]!==tag)mixedMissing++
      }
      return {tag,width,height,radius,final:count,protectedPixels,missing,mixedMissing,silhouetteChanges}
    }
    const full={...near,clusterError:0}
    window.cutTest={pages:[...pages].sort((a,b)=>a-b),roots,near,far,full,tag,rows,sample,measure,digest}
    await sample('overview',far)
    await sample('approach',near)
    return {digest,tag,pages:pages.size}
  },{entity,view,overview})
  const first=await page.evaluate(async()=>{
    const t=cutTest
    const pixels=await t.measure('parent')
    const held=await t.sample('parent',t.full,true)
    return {pixels,held}
  })
  await snap('parent')
  const partial=await page.evaluate(async({extra,content})=>{
    const t=cutTest
    const requested=t.rows.at(-1).requests
    let corruptionRejected=null
    const outside=t.pages.find(id=>!requested.includes(id))
    if(extra&&requested.length){
      const file=meta.pages.find(p=>p.id===requested[0])
      const data=new Uint8Array(await (await fetch(content+'/scenery/'+file.name+'.mesh')).arrayBuffer())
      data[data.length-1]^=1
      let message=''
      try{r.page(file.id,data)}catch(e){message=String(e)}
      const live=JSON.parse(r.report()).geometry.resident
      corruptionRejected=Boolean(message)&&!live.includes(file.id)
    }
    if(outside){
      await load(outside)
      await t.sample('out-of-order',t.full)
    }
    // The roots of a large model are pages too, and a whole level stands in
    // until they are there. The page asked for first then opens some of them.
    for(const id of requested.filter(id=>t.roots.includes(id)))await load(id)
    const opens=requested.find(id=>!t.roots.includes(id))
    if(t.pages.length>1&&opens)await load(opens)
    const pixels=await t.measure('mixed')
    const mixed=await t.sample('partial',t.full,true)
    return {mixed,corruptionRejected,outside,pixels}
  },{extra,content})
  await snap('partial')
  const results=await page.evaluate(async()=>{
    const t=cutTest
    const resident=new Set(JSON.parse(r.report()).geometry.resident)
    const pending=t.pages.filter(id=>!resident.has(id))
    // A step of two matches the game's fetch concurrency. Deliver siblings
    // in reverse order, allowing descendants to arrive before their parents.
    pending.reverse()
    for(let i=0;i<pending.length;i+=2)await Promise.all(pending.slice(i,i+2).map(id=>load(id)))
    const coverage=await t.measure('final')
    const fully=await t.sample('leaves',t.full,true)
    return {coverage,fully}
  })
  await snap('refined')
  const post=await page.evaluate(async()=>{
    const t=cutTest
    const [w,h]=JSON.parse(r.report()).internal
    const compare=(before,after,stride,tolerance)=>{
      let changed=0,largest=0,invalid=0
      for(let i=0;i<after.length;i+=stride){
        const d=Math.abs(before[i]-after[i])
        if(!Number.isFinite(d))invalid++
        else{largest=Math.max(largest,d);if(d>tolerance)changed++}
      }
      return {samples:after.length/stride,changed,largest,invalid,tolerance}
    }
    const read=async(name,debug,clusterDepth)=>{
      await t.sample(name,{...t.full,debug,clusterDepth})
      return r.linearPixels(0,0,w,h)
    }
    // Compare linear view-space distances before TAA or post-processing.
    // Texture derivatives may depend on triangle adjacency within a GPU
    // batch. Record their delta separately from actual missing pixels.
    const axial=async(name,enabled)=>{
      const raw=await read(name,11,enabled)
      const {sight}=await r.diagnosticFrame(g,JSON.stringify({passes:['ids','depth','materialIds']}))
      return {raw,words:new Uint32Array(sight.buffer,sight.byteOffset,sight.byteLength/4)}
    }
    const left=await axial('depth-off',false),right=await axial('depth-on',true)
    const depth=compare(left.raw,right.raw,3,0)
    Object.assign(depth,{subjectPixels:0,subjectChanges:0,entityChanges:0,materialChanges:0,outsideOneUlp:0})
    for(let p=0;p<w*h;p++){
      const i=p*4,a=left.words,b=right.words
      const subject=a[i]===t.tag||b[i]===t.tag
      if(subject){
        depth.subjectPixels++
        if(a[i]!==b[i]||a[i+1]!==b[i+1]||a[i+2]!==b[i+2]||a[i+3]!==b[i+3])depth.subjectChanges++
      }
      if(a[i]!==b[i])depth.entityChanges++
      if(a[i+1]!==b[i+1])depth.materialChanges++
      // The realtime axial channel is binary16. Count adjacent-bin
      // differences separately and require exact 32-bit subject records.
      const u=left.raw[p*3],v=right.raw[p*3]
      const step=2**Math.max(-24,Math.floor(Math.log2(Math.max(u,v)))-10)
      if(Math.abs(u-v)>step)depth.outsideOneUlp++
    }
    const first=await read('albedo-off',7,false)
    const second=await read('albedo-on',7,true)
    const albedo=compare(first,second,1,1/255)
    const repeated=compare(second,await read('albedo-repeat',7,true),1,0)
    await t.sample('coarse',{...t.near,clusterError:1e6})
    await t.sample('near',t.near)
    await t.sample('return',t.far)
    return {rows:t.rows,depth,albedo,repeated,digest:g.digest()}
  })
  await snap('return')
  // Bounded residency. Lower the model page ceiling below the resident set,
  // keep the full cut, look away, return and restore the profile budget.
  const eviction=await page.evaluate(async()=>{
    const t=cutTest
    const state=()=>JSON.parse(r.report()).geometry.residency
    const before=state()
    if(!r.geometryBudget||!before||!before.residentPages)return {skipped:'no clustered model pages'}
    const leaves=t.rows.find(v=>v.name==='leaves')
    const mark=t.rows.length
    let limit=r.geometryBudget(Math.floor(before.residentBytes*0.6))
    r.released()
    const trace=[]
    const watch=async(name,camera,count)=>{
      for(let i=0;i<count;i++){
        const row=await t.sample(name,camera)
        const now=state()
        trace.push({name,indices:row.indices,substitutions:row.substitutions,residentBytes:now.residentBytes,
          evictions:now.evictions,protectedPages:now.protectedPages})
      }
      return state()
    }
    // Pages the full cut never opens leave first. The ceiling then drops
    // below what the full cut itself holds. Every page that cut draws from
    // or opens stays, whatever the ceiling.
    await watch('evict-held',t.full,12)
    limit=r.geometryBudget(Math.floor(state().residentBytes*0.6))
    const held=await watch('evict-held',t.full,8)
    const away=await watch('evict-away',t.far,24)
    const released=[...r.released()]
    // Return with the ceiling still low. The cut asks again for what it
    // misses as far as room allows, then settles on parents for the rest.
    const asked=new Set()
    const settle=async name=>{
      let quiet=0
      for(let round=0;round<24&&quiet<3;round++){
        await t.sample(name,t.full)
        const wanted=[...r.requests()].filter(id=>t.pages.includes(id))
        for(const id of r.released())released.push(id)
        quiet=wanted.length?0:quiet+1
        for(const id of wanted){asked.add(id);await load(id)}
      }
    }
    await settle('evict-return')
    const back=await watch('evict-settled',t.full,4)
    // The pages that stayed may all be in use and fill the ceiling, and then
    // nothing can come. A little more room lets the next ones in.
    const wider=r.geometryBudget(limit+Math.ceil(before.residentBytes/10))
    await settle('evict-wider')
    const more=await watch('evict-wider',t.full,4)
    r.geometryBudget()
    // A page that finds only scattered room may push out one that no view needs.
    const missing=()=>{
      const resident=new Set(JSON.parse(r.report()).geometry.resident)
      return t.pages.filter(id=>!resident.has(id))
    }
    for(let round=0;round<8&&missing().length;round++)for(const id of missing())await load(id)
    for(let i=0;i<10;i++)await t.sample('evict-restored',t.full)
    const restored=t.rows.at(-1)
    return {limit,wider,before,held,away,back,more,restored:state(),released,asked:[...asked],trace,
      leaves:{indices:leaves.indices},final:{indices:restored.indices,substitutions:restored.substitutions,misses:restored.misses},
      rows:t.rows.slice(mark),digest:g.digest()}
  })
  // Shared output. Lower every domain's limit to its floors plus its
  // largest cut: the full cut no longer fits, so the farthest placements
  // draw their floor. Without an explicit pixel limit the error scale then
  // widens until the cut fits; restoring the limit brings back the same cut.
  const output=await page.evaluate(async()=>{
    const t=cutTest
    const mark=t.rows.length
    const near=t.rows.findLast(v=>v.name==='near')
    const limits=r.cutBudget(0)
    const shed=await t.sample('budget-shed',t.full)
    const trace=[]
    for(let i=0;i<40;i++){
      const row=await t.sample('budget-adapt',t.near)
      trace.push({indices:row.indices,demand:row.demand,shed:row.shedDraws,scale:row.errorScale,limit:row.outputLimit})
      if(i>=8&&!row.shedDraws&&row.errorScale>1)break
    }
    const adapted=t.rows.at(-1)
    r.cutBudget()
    let relaxed=adapted
    for(let i=0;i<80&&relaxed.errorScale>1;i++)relaxed=await t.sample('budget-relax',t.near)
    await t.sample('budget-reset',{...t.near,clusterError:1e6})
    const back=await t.sample('budget-near',t.near)
    return {limits,shed,adapted,relaxed,back,near,trace,rows:t.rows.slice(mark),digest:g.digest()}
  })
  const outcomes=post.rows
  const peak=field=>Math.max(...outcomes.map(r=>r[field]))
  const total=field=>outcomes.reduce((s,r)=>s+r[field],0)
  const held=first.held,full=results.fully
  const sameProxies=held.proxies.digest===partial.mixed.proxies.digest&&held.proxies.digest===full.proxies.digest
  const coverage={...results.coverage,parent:first.pixels,mixed:partial.pixels}
  const checks=[]
  const check=(name,pass,observed)=>checks.push({assert:name,pass:Boolean(pass),observed})
  check('coverage',coverage.protectedPixels>0&&coverage.missing===0&&coverage.mixedMissing===0,coverage)
  check('partition',outcomes.every(v=>v.cutValid),outcomes.length)
  check('requests',held.misses>0&&held.substitutions>0&&held.requests.length>0,held.requests)
  check('refinement',full.resident===ready.pages&&full.leaves>0&&!full.misses&&!full.substitutions,full.leaves)
  const z=post.depth
  check('depth',z.invalid===0&&z.outsideOneUlp===0&&z.subjectPixels>0&&z.subjectChanges===0,post.depth)
  check('finite.albedo',post.albedo.invalid===0,post.albedo)
  check('proxy.stability',sameProxies,held.proxies)
  check('authoritative',outcomes.every(v=>v.digest===ready.digest)&&post.digest===ready.digest,post.digest)
  if(extra)check('corruption',partial.corruptionRejected,partial.corruptionRejected)
  if(!eviction.skipped){
    const e=eviction,steady=e.trace.filter(v=>v.name==='evict-held')
    check('eviction.held',steady.every(v=>v.indices===e.leaves.indices&&v.substitutions===0),steady)
    check('eviction.bounded',e.away.residentBytes<=e.limit&&e.away.evictions>e.held.evictions,
      {limit:e.limit,away:e.away.residentBytes,evictions:e.away.evictions})
    check('eviction.released',e.away.evictedPages.every(id=>e.released.includes(id)),e.released)
    check('eviction.return',e.asked.length>0&&e.more.returns>0&&e.back.residentBytes<=e.limit&&e.more.residentBytes<=e.wider,
      {asked:e.asked,returns:[e.back.returns,e.more.returns],resident:[e.back.residentBytes,e.more.residentBytes],limits:[e.limit,e.wider]})
    check('eviction.partition',e.rows.every(v=>v.cutValid),e.rows.length)
    check('eviction.authoritative',e.rows.every(v=>v.digest===ready.digest&&v.proxies.digest===held.proxies.digest)&&
      e.digest===ready.digest,e.digest)
    // Restoring after evictions usually compacts the pool first, so this
    // also covers relocated pages and their rebased indices.
    check('eviction.restored',e.final.indices===e.leaves.indices&&!e.final.substitutions&&!e.final.misses,
      {...e.final,compactions:e.restored.compactions,movedBytes:e.restored.movedBytes})
  }
  {
    const o=output
    check('output.shed',o.shed.cutValid&&o.shed.shedDraws>0&&o.shed.demand>o.shed.outputLimit&&o.shed.indices<=o.shed.outputLimit,
      {indices:o.shed.indices,demand:o.shed.demand,limit:o.shed.outputLimit,shed:o.shed.shedDraws})
    check('output.adapt',o.adapted.errorScale>1&&(o.adapted.shedDraws===0||o.adapted.errorScale>=16)&&o.adapted.indices<=o.adapted.outputLimit,o.trace)
    check('output.restored',o.relaxed.errorScale===1&&o.back.shedDraws===0&&o.back.indices===o.near.indices,
      {scale:o.relaxed.errorScale,indices:o.back.indices,near:o.near.indices})
    check('output.partition',o.rows.every(v=>v.cutValid),o.rows.length)
    check('output.authoritative',o.rows.every(v=>v.digest===ready.digest&&v.proxies.digest===held.proxies.digest)&&o.digest===ready.digest,o.digest)
  }
  const summary={
    entity,tag:ready.tag,pages:ready.pages,peakProjectedError:peak('projectedError'),peakMissingError:peak('missingError'),
    pageMisses:total('misses'),peakPageMisses:peak('misses'),substitutions:total('substitutions'),peakSubstitutions:peak('substitutions'),
    peakResidentPageBytes:peak('residentBytes'),peakGeometryBufferBytes:peak('geometryBufferBytes'),
    peakCutBufferBytes:peak('cutBufferBytes'),peakRendererBytes:peak('rendererBytes'),peakWasmBytes:peak('wasmBytes'),
    digest:post.digest,coverage,depth:post.depth,albedo:post.albedo,repeated:post.repeated,
    residency:eviction.skipped?eviction:{limit:eviction.limit,before:eviction.before,held:eviction.held,away:eviction.away,
      settled:eviction.back,wider:eviction.more,restored:eviction.restored,asked:eviction.asked,released:eviction.released,trace:eviction.trace},
    output:{limits:output.limits,shed:output.shed,adapted:output.adapted,trace:output.trace}
  }
  return {checks,geometry:summary,samples:outcomes.concat(eviction.rows??[],output.rows),verdict:checks.every(c=>c.pass)?'pass':'fail'}
}

export async function inspectResidency(ctx){
  const {args,page,report,snap}=ctx
  const view=await ctx.camera()
  const entity=args.entity
  if(!entity)throw Error('Choose an entity for a static geometry sweep')
  const result=await geometrySweep({page,view,entity,snap})
  Object.assign(report,result)
}
