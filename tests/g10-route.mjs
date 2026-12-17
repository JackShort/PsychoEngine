// The camera and upload timetable belong to the test. All poses and cuts
// are observations of the shipping client. There are no script-side actors.
export function installRoute(options) {
  const report=()=>JSON.parse(r.report())
  const poses=()=>JSON.parse(r.diagnosticRoster(g))
  const equal=(a,b)=>JSON.stringify(a)===JSON.stringify(b)
  const mean=(a,b,t)=>a+(b-a)*t
  const vec=(a,b,t)=>a.map((v,k)=>mean(v,b[k],t))
  const add=(p,v)=>p.map((x,i)=>x+v[i])
  const view=(eye,target,fov)=>({eye,target,fov})
  const arc=(a,b,u)=>{
    const t=u*u*(3-2*u)
    return view(vec(a.eye,b.eye,t),vec(a.target,b.target,t),mean(a.fov,b.fov,t))
  }
  const pending=new Map(), resident=new Set([0])
  const issues=[],tally={}
  const check=(value,name,detail)=>{
    if(value)return
    tally[name]=(tally[name]||0)+1
    if(issues.length<48)issues.push({name,tick:g.tick(),frame:r.frame_number(),detail})
  }
  const pages=meta.pages.filter(p=>p.id)
  const names=pages.map(p=>p.name).sort()
  if(!equal(names,['arcade','canopy','imports','outcrops','village']))throw Error('Five Four Banners geometry pages required')
  const page=name=>pages.find(p=>p.name===name)
  const q=window.qa={...options,report,poses,check,require:check,resident,issues,tally,
    order:[],rows:[],anchors:[],seen:new Set(),cast:new Set(),moving:new Set(),
    tags:new Map(),arcade:new Set(),coverage:[],temporal:[],occlusions:[],substitutions:0,
    installed:[],schedule:[],samples:new Map(),firstVisible:{},lastVisible:{},
    movingPairs:0,heldPairs:0,nearMidFar:[0,0,0],crossings:0,
    peak:{drift:0,change:0,stirrup:0,reinGrip:0,reinJoin:0},previous:new Map()}
  const valley=view([11,53,58],[0,0,0],57)
  const river=view([39,4.9,5],[48,-.12,-4],48)
  const bend=view([29,13,0],[22,0,-14],54)
  const ridge=view([3,19,1],[-19,1,-12],54)
  const arch=view([-16.6,4.25,-16.5],[-22.3,2.35,-21.5],48)
  const schedule=new Map([
    [70,['outcrops','deliver']],[93,['village','deliver']],
    [124,['canopy','truncate']],[176,['canopy','deliver']],
    [194,['arcade','corrupt']],[205,['imports','deliver']],[246,['arcade','deliver']]
  ])
  const stops=new Map([[58,'river'],[156,'cloth'],[246,'saddle']])
  const checkpoints=new Set([0,20,40,57,58,66,70,86,93,111,124,141,155,156,164,
    175,176,186,193,194,198,201,204,205,212,222,232,239,245,246,249,260,268])
  function camera(t){
    if(t<=58){
      const toward=arc(valley,river,t/58)
      if(t>50){
        const dx=(58-t)*(t-50)/55
        toward.eye[0]-=dx;toward.target[0]+=.55*dx
      }
      return toward
    }
    if(t<=84)return arc(river,bend,(t-58)/26)
    if(t<=112)return arc(bend,ridge,(t-84)/28)
    const rider=q.previous.get(87)
    if(t<=156){
      const flag=q.previous.get(40000+rider.formation)
      const {center,normal}=flag.cloth
      const side=normal[2]>0?1:-1
      const eye=add(center,normal.map(v=>side*v*4.85))
      eye[1]+=.26
      eye[2]+=(Math.max(144,t)-156)*.06
      const shot=view(eye,center,43)
      if(t===156)q.flag={shot,tag:flag.tag,emblem:flag.cloth.emblem}
      return arc(ridge,shot,(t-112)/44)
    }
    if(t<=201)return arc(q.flag.shot,arch,(t-156)/45)
    // Stay on the meadow side of the arcade. The opposite bearing looks
    // directly into an ivy-covered pillar as the unit rounds the corner.
    const a=.84-(Math.max(t,230)-246)*.0115
    const eye=add(rider.world,[3.92*Math.cos(a),2.16,3.92*Math.sin(a)])
    const saddle=view(eye,add(rider.world,[0,1.45,0]),47)
    return arc(arch,saddle,Math.min(1,(t-201)/29))
  }
  const stage=(v,t=0)=>({...v,seconds:t/60,wind:1.55,fog:1.35,
    jitter:q.jitter,audit:true,alpha:1,cut:t===0,clearGi:t===0,...(q.force?{clusterError:0}:{})})
  function request(name){
    const attempt=q.order.filter(v=>v.name===name).length+1
    const url='./scenery/'+name+'.mesh?delivery='+attempt
    pending.set(name,fetch(url).then(async response=>{
      if(!response.ok)throw Error('Interrupted response '+response.status)
      return new Uint8Array(await response.arrayBuffer())
    }))
  }
  const sorted=s=>[...s].sort((a,b)=>a-b)
  async function deliver(name,mode){
    const file=page(name), tick=g.tick(), digest=g.digest(), saved=g.save()
    if(!pending.has(name))throw Error('No pending request for '+name)
    await window.releaseGeometry({name,tick,mode,frame:r.frame_number()})
    const bytes=await pending.get(name)
    pending.delete(name)
    let reason
    try{r.page(file.id,bytes)}catch(err){reason=String(err)}
    if(mode==='deliver')resident.add(file.id)
    const actual=sorted(report().geometry.resident)
    q.order.push({tick,name,mode,bytes:bytes.length,reason,actual,digest})
    check(mode==='deliver'?!reason:Boolean(reason),'page validation outcome',{name,mode,reason})
    check(equal(actual,sorted(resident)),'non-atomic residency',{expected:sorted(resident),actual})
    check(g.digest()===digest&&g.save()===saved,'page delivery changed game')
    if(mode!=='deliver')request(name)
  }
  function tags(regions) {
    const seen=new Set()
    for(const row of regions){
      check(!seen.has(row.tag),'duplicate static slot',row.tag)
      seen.add(row.tag)
      const group=meta.prototypes.find(p=>p.id===row.tag)
      const ids=row.instanced?[row.sample.tag,...group.instances.map(v=>v.tag)]:[row.tag]
      // Generated scatter and authored placements can share render tags.
      if(group?.scatter&&['pine','tree','rock','coping'].includes(group.role))ids.push(1003)
      for(const tag of ids){
        if(!q.tags.has(tag))q.tags.set(tag,new Set())
        q.tags.get(tag).add(row.page)
        if(row.page===page('arcade').id)q.arcade.add(tag)
      }
    }
    for(const p of pages){
      const onto=regions.filter(c=>c.page===p.id)
      check(onto.length===p.clusterCount,'manifest slot count',{id:p.id,rows:onto.length})
    }
  }
  const identity=x=>x.roster.map(a=>[a.tag,a.owner,a.role,a.entity,a.formation,a.rider,a.mount,a.crew])
  const transforms=x=>JSON.stringify(x.roster.map(a=>[a.tag,a.tier,a.world,a.heading,a.pose,a.cycle,a.cloth,
    a.seat?.socket,a.seat?.pelvis,a.seat?.stirrup,a.seat?.reinGrip]))
  function review(frame,roster,gpu,hold){
    const {geometry,cast}=frame, {summary,regions}=roster, current=new Map(roster.roster.map(a=>[a.tag,a]))
    const cut=gpu.refinement,sub=cut.domains.reduce((n,d)=>n+d.substitutions,0)
    const payload=[...r.requests()]
    if(!q.opening){
      q.opening={identity:identity(roster),summary,batches:roster.batches,regions,proxies:cut.proxies,
        device:frame.device,profile:frame.profile,internal:frame.internal,manifest:meta.pages,clusterNodes:cut.count}
      q.cast=new Set(current.keys())
      tags(regions)
      check(q.cast.size===272&&frame.profile===q.profile,'reference roster or profile')
      for(let owner=0;owner<4;owner++){
        const army=roster.roster.filter(a=>a.owner===owner)
        for(const [role,amount] of Object.entries({infantry:36,cavalry:10,mount:10,crew:4,vehicle:2,banner:6}))
          check(army.filter(a=>a.role===role).length===amount,'army composition',{owner,role})
      }
    }
    check(frame.frame===summary.frame&&frame.tick===summary.tick&&g.tick()===summary.tick,'renderer epoch')
    check(Boolean(frame.reset)===(frame.frame===1),'unexpected camera reset',frame.frame)
    check(equal(q.opening.identity,identity(roster))&&summary.expected===272&&summary.allocated===272&&
      !summary.missing.length&&!summary.duplicates.length&&!summary.unexpected.length,'roster identity',summary)
    check(cast.soldiers===200&&cast.mounts===40&&cast.vehicles===8,'submitted cast')
    check(roster.batches.reduce((s,a)=>s+a.instances,0)===272&&roster.batches.every(a=>a.triangles>0&&a.palettes===a.instances),'empty draw')
    check(equal(sorted(geometry.resident),sorted(resident))&&cut.pages.every(p=>p.resident===resident.has(p.id)),
      'CPU and GPU page agreement')
    check(regions.length===q.opening.regions.length&&regions.every((a,i)=>{
      const b=q.opening.regions[i]
      return a.tag===b.tag&&a.page===b.page&&a.available&&a.parentTriangles>0&&a.parentTriangles===b.parentTriangles&&
        (a.permanent||(a.resident===a.ready&&a.ready===resident.has(a.page)))
    }),'invalid parent or incomplete page')
    check(geometry.clusters===gpu.visible+gpu.culled&&gpu.indices>0&&gpu.indices%3===0,'indirect draw')
    check(cut.valid&&!cut.errors.length&&cut.frame===frame.frame&&cut.count===q.opening.clusterNodes&&
      cut.domains.every(d=>!d.invalidRanges&&!d.gpu.failed),'invalid partition',cut.errors)
    check(equal(cut.proxies,q.opening.proxies),'unstable GI proxy')
    check(cut.pageMisses===0||sub>0,'no selected substitute')
    let paired=0,drift=0
    for(const actor of roster.roster){
      check(actor.allocated,'unallocated member',actor.tag)
      if(actor.kind!=='rider')continue
      const horse=current.get(actor.mount),last=q.previous.get(actor.tag)
      check(horse?.rider===actor.tag&&horse.tier===actor.tier&&horse.allocated===actor.allocated,'orphaned mounted actor',actor.tag)
      check(Boolean(actor.seat),'no submitted seat',actor.tag)
      if(!actor.seat)continue
      paired++
      if(actor.speed>.55)q.moving.add(actor.mount)
      if(last&&last.tier!==actor.tier)q.crossings++
      if(!hold&&g.tick())q.nearMidFar[actor.tier]++
      for(const k of Object.keys(q.peak)){
        const v=actor.seat[k]
        check(Number.isFinite(v)&&v>=0&&v<.001,'detached '+k,{tag:actor.tag,value:v})
        q.peak[k]=Math.max(q.peak[k],v)
      }
      drift=Math.max(drift,actor.seat.drift)
    }
    check(paired===40,'incomplete paired palettes',paired)
    if(hold)q.heldPairs+=paired
    else if(g.tick()){
      q.movingPairs+=paired
      sampleMotion(roster,current,q.previous,g.tick(),false)
    }
    q.previous=current
    q.substitutions+=sub
    q.rows.push({frame:frame.frame,tick:g.tick(),hold,submitted:summary.allocated,paired,drift,
      pages:geometry.resident,pending:geometry.parentCandidates,requests:payload,selected:cut.selected,
      nodes:cut.count,substitutions:sub,pageMisses:cut.pageMisses,cutValid:cut.valid,parents:gpu.parents,
      children:gpu.children,visible:gpu.visible,culled:gpu.culled,occluded:gpu.occluded,indices:gpu.indices})
  }
  async function present(cam,hold=0){
    const tick=g.tick(),expected=q.trace[tick]
    check(g.digest()===expected,'headless digest before draw')
    await draw(cam)
    const scene=report(),roster=poses(),gpu=JSON.parse(await r.gpuVisibility())
    review(scene,roster,gpu,hold)
    check(g.digest()===expected,'draw changed authoritative state')
    if(!hold)q.schedule.push(cam)
    return {scene,roster,gpu}
  }
  // Isolate each visible arcade placement without changing camera,
  // jitter, material coverage, GPU culling decisions or simulation time.
  async function rigid(img,targets){
    const masks={}
    for(const tag of targets??q.arcade){
      if(!targets&&!img.counts[tag])continue
      const current=await q.meters(tag)
      const ids=new Uint8Array(current.ids.length)
      for(let i=0;i<ids.length;i++)if(current.ids[i]===Number(tag))ids[i]=1
      masks[tag]={ids,count:current.counts[tag]||0}
    }
    return masks
  }
  async function mark(where,source) {
    const {scene,roster,gpu}=source,t=g.tick()
    const img=await q.meters()
    const drawn=[...q.cast].filter(id=>img.counts[id])
    for(const id of drawn){
      q.seen.add(id)
      q.firstVisible[id]??=t
      q.lastVisible[id]=t
    }
    const live=sorted(resident)
    const entry={tick:t,frame:scene.frame,digest:g.digest(),resident:live,actorCount:drawn.length,
      bannerCloth:img.banners,rider:img.counts[87]||0,mount:img.counts[10087]||0,
      arcade:[...q.arcade].reduce((n,k)=>n+(img.counts[k]||0),0),typed:gpu.refinement.pages}
    q.anchors.push(entry)
    const rigidMasks=live.includes(page('arcade').id)?{}:await rigid(img)
    q.samples.set(t,{ids:img.ids,depth:img.depth,matrix:scene.matrix,pose:transforms(roster),live,entry,rigidMasks})
    if(t===0){
      for(const tag of q.cast)if(!img.counts[tag])q.occlusions.push({tick:t,shot:'valley',...await q.occlusion(img,tag)})
    }
    if(t===245||t===246)for(const tag of [87,10087])q.occlusions.push({tick:t,...await q.occlusion(img,tag)})
    if(t===156)q.occlusions.push({tick:t,...await q.occlusion(img,q.flag.tag)})
    if(stops.has(t+1))q.before={sight:img,raw:await q.history()}
    if(stops.has(t)){
      let held=0
      const saved=g.save()
      const v=await q.follow(stops.get(t),q.before,img,async k=>{
        while(held<k)await present(q.schedule[t],++held)
      })
      q.temporal.push(v)
      check(held===48&&g.save()===saved,'interrupted hold')
      q.before=null
    }
    check(g.digest()===q.trace[t],'diagnostics changed game')
  }
  async function runThrough(lastTick) {
    if(!q.schedule.length){
      q.openSave=g.save()
      for(const p of [...pages].reverse())request(p.name)
      const initial=await present(stage(valley))
      await mark(0,initial)
    }
    for(let t=g.tick()+1;t<=lastTick;t++){
      check(g.advance(1)===t&&g.digest()===q.trace[t],'headless state before presentation')
      if(schedule.has(t))await deliver(...schedule.get(t))
      const data=await present(stage(camera(t),t))
      if(checkpoints.has(t))await mark(t,data)
    }
    return {frame:r.frame_number(),tick:g.tick(),issues:q.tally,last:q.anchors.at(-1)}
  }
  function summarize(before,after){
    const tags=new Set([...q.tags.keys(),...q.cast])
    const counts=q.compare(before,after,tags)
    const categories={},lostActors=[],rows=[]
    for(const [key,v] of Object.entries(counts)){
      const tag=Number(key), pages=sorted(q.tags.get(tag)||[])
      const actor=q.cast.has(tag)
      const category=actor?'cast':pages.every(p=>!p)?'permanent':pages.some(p=>!before.live.includes(p))?'delayed':'resident'
      const c=categories[category]??={visible:0,covered:0,fine:0,changed:0,deep:v.deep.map(x=>({radius:x.radius,checked:0,missed:0,nearer:0}))}
      c.visible++
      if(v.fine>v.changed)c.covered++
      else if(actor)lostActors.push({tag,pixels:v.fine})
      c.fine+=v.fine;c.changed+=v.changed
      for(let j=0;j<c.deep.length;j++){
        for(const k of ['checked','missed','nearer']) c.deep[j][k]+=v.deep[j][k]
      }
      if(v.deep[1].missed)rows.push({tag,category,pages,...v})
    }
    const alternatives={changes:0,earlier:0,later:0,unsupported:0,occluders:{},examples:[]}
    for(let i=0;i<before.ids.length;i++){
      const a=before.ids[i],b=after.ids[i]
      if(a===b||(!q.cast.has(a)&&!q.cast.has(b)))continue
      alternatives.changes++
      const earlier=q.cast.has(b)
      const blocker=earlier?a:b,covered=earlier?b:a
      const z=(earlier?before:after).depth[i],castZ=(earlier?after:before).depth[i]
      alternatives[earlier?'earlier':'later']++
      alternatives.occluders[blocker]=(alternatives.occluders[blocker]||0)+1
      if(!blocker||z>castZ+.002||q.cast.has(blocker)){
        alternatives.unsupported++
        if(alternatives.examples.length<4)alternatives.examples.push({
          x:i%q.width,y:Math.floor(i/q.width),blocker,covered,z,castZ})
      }
    }
    return {categories,lostActors,alternatives,rows}
  }
  async function replay(){
    const tick=g.tick(),saved=g.save(),digest=g.digest()
    check(!pending.size&&resident.size===meta.pages.length,'unrecovered detail page')
    g.seek(0)
    const opening=g.digest()
    for(let t=0;t<=tick;t++){
      if(t)g.advance(1)
      check(g.digest()===q.trace[t],'resident replay digest')
      const cam=q.schedule[t]
      await draw(cam)
      if(checkpoints.has(t)){
        const before=q.samples.get(t)
        const current=report(),frame=poses(),gpu=JSON.parse(await r.gpuVisibility())
        const matchingProjection=equal(before.matrix,current.matrix)
        const matchingPose=transforms(frame)===before.pose
        check(matchingProjection,'different projection in replay')
        check(matchingPose,'different committed pose in replay')
        check(gpu.refinement.valid&&!gpu.refinement.pageMisses&&
              !gpu.refinement.domains.some(d=>d.substitutions)&&
              gpu.refinement.pages.every(p=>p.resident),'incomplete resident replay')
        check(equal(q.opening.proxies,gpu.refinement.proxies),'replay proxy changed')
        const view=await q.meters()
        const rigidControl=[]
        const reference=await rigid(view,Object.keys(before.rigidMasks).map(Number))
        for(const [tag,prior] of Object.entries(before.rigidMasks)){
          const fine=reference[tag]
          const comparison=q.compare(prior,fine,new Set([1]))[1]
          rigidControl.push({tag:Number(tag),before:prior.count,after:fine.count,...comparison})
        }
        q.coverage.push({tick:t,frame:current.frame,matchingProjection,matchingPose,rigidControl,
           ...summarize(before,view)})
        q.samples.delete(t)
      }
      if(stops.has(t))await draw(cam,48)
      check(g.digest()===q.trace[t],'resident replay changed game')
    }
    const replayed=g.digest()
    g.seek(0);g.advance(tick)
    const skipped=g.digest()
    g.restore(q.openSave)
    const restoredOpening=g.digest()
    g.restore(saved)
    const restored=g.digest()
    check(opening===q.trace[0]&&opening===restoredOpening&&digest===replayed&&digest===skipped&&
      digest===restored&&digest===q.trace[tick],'seek or restore changed digest')
    // The saddle view ends looking across one flank, leaving most of the
    // field outside the frustum. Check those formations from a second full
    // valley projection, only after the uncut sweep and replay are over.
    await draw({...stage(valley,tick),cut:true})
    const closing=await q.meters(),last=poses(),cut=JSON.parse(await r.gpuVisibility()).refinement
    const hidden=[...q.cast].filter(tag=>!closing.counts[tag])
    for(const tag of hidden)q.occlusions.push({tick,shot:'valley',...await q.occlusion(closing,tag)})
    check(g.digest()===restored&&cut.valid&&last.summary.allocated===q.cast.size&&
      equal(identity(last),q.opening.identity),'invalid closing control')
    const requiredRegions=[...q.tags].map(([tag,set])=>({tag,pages:sorted(set)}))
    const data={opening:q.opening,closingControl:{tick,frame:r.frame_number(),hidden},rows:q.rows,anchors:q.anchors,issues:q.issues,tally:q.tally,
      network:q.order,temporal:q.temporal,roster:{seen:sorted(q.seen),missing:[...q.cast].filter(v=>!q.seen.has(v)),
       moving:sorted(q.moving),first:q.firstVisible,last:q.lastVisible},
      pairs:{moving:q.movingPairs,held:q.heldPairs,tiers:q.nearMidFar,peak:q.peak,crossings:q.crossings,
        motion:motionStats()},occlusion:q.occlusions,requiredRegions,
      replay:{tick,opening,restoredOpening,interrupted:digest,resident:replayed,skipped,restored},
      cameras:q.schedule,coverage:q.coverage,flag:q.flag}
    return data
  }
  Object.assign(q,{request,deliver,page,stage,valley,runThrough,replay})
}
