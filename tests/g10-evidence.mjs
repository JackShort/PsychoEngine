// Offline validation, suitable for checking a second independently launched
// sweep. No browser, network, project or source game assets are opened here.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
const args=process.argv.slice(2),repeat=args.includes('--repeat')
const requireWorker=args.includes('--worker'), requireMotion=args.includes('--motion')
const requireControl=args.includes('--controls'), requireHandoff=args.includes('--handoff')
const folders=args.filter(v=>!v.startsWith('--')).map(root=>fs.realpathSync(root))
assert(folders.length>0&&new Set(folders).size===folders.length,'Supply separate evidence directories')
const hash=value=>createHash('sha256').update(typeof value==='string'?value:JSON.stringify(value)).digest('hex')
const evidence={schema:'g10-interrupt/1',profiles:{},reference:{}}
const matching=(table,key,value)=>{
  table[key]??=value
  assert.deepEqual(value,table[key],'Mismatch in '+key)
}
const sum=(xs,f)=>xs.reduce((acc,v)=>acc+f(v),0)
for(const root of folders){
  const load=name=>JSON.parse(fs.readFileSync(path.join(root,name+'.json')))
  const worker=fs.existsSync(path.join(root,'worker.json'))
  const motion=fs.existsSync(path.join(root,'motion.json'))&&load('motion')
  const handoff=fs.existsSync(path.join(root,'handoff.json'))&&load('handoff')
  const src=handoff?handoff.source:motion?motion.source:load(worker?'worker':'source')
  const {build,manifest,profile}=src
  assert(['standard','compact'].includes(profile))
  assert(/^[0-9a-f]{64}$/.test(manifest))
  matching(evidence.reference,'build',build)
  matching(evidence.reference,'manifest',manifest)
  const bucket=evidence.profiles[profile]??={sweeps:0,regions:0,workers:[],runs:[]}
  if(handoff){
    assert(src.mode==='sweep'&&src.jitter&&!src.force&&!src.experimentalOverlay)
    const {results,candidates,longest,longestStable,streaks,stableStreaks,digest}=handoff
    matching(evidence.reference,'trajectory',handoff.trajectory)
    matching(evidence.reference,'headless',src.headless)
    matching(evidence.reference,'handoffFinal',digest)
    assert.equal(results.length,14)
    assert(results[0].changedIDs>0)
    assert(results.every((r,i)=>r.tick===245+i&&r.controls.length===candidates.length&&
      r.stableAbove<=r.above&&r.above<=src.width*src.height&&r.peakStable<=r.peak&&r.peakInput<=1))
    const after=results.slice(1)
    assert(after.every(r=>!r.changedIDs))
    assert(longest>=longestStable&&longest<=after.length)
    assert.equal(stableStreaks>0,longestStable>=5)
    assert.equal(streaks>0,longest>=5)
    const probes=candidates.map(({x,y,profile,probe,start,tick},i)=>{
      const span=results.filter(r=>r.tick>=start&&r.tick<=tick)
      const pairs=span.map(r=>r.controls[i])
      assert(pairs.length>0&&pairs.every(p=>p.x===x&&p.y===y))
      const offset=v=>Math.hypot(v.previous[0]-x,v.previous[1]-y)
      return {x,y,profile,probe,start,tick,
        agree:pairs.every(p=>p.interrupted.tag===p.resident.tag),
        peakInput:Math.max(...pairs.map(p=>p.inputDelta)),peakOutput:Math.max(...pairs.map(p=>p.outputDelta)),
        minHistoryOffset:Math.min(...pairs.map(p=>offset(p.interrupted))),
        maxHistoryOffset:Math.max(...pairs.map(p=>offset(p.interrupted)))}
    })
    matching(bucket,'handoff',{before:results[0].changedIDs,frames:after.length,
      unchangedIDs:src.width*src.height*after.length,
      above:after.map(v=>v.above),stableAbove:after.map(v=>v.stableAbove),
      peakStable:Math.max(...after.map(r=>r.peakStable)),longest,longestStable,
      streaks,stableStreaks,probes,proof:hash(handoff)})
    continue
  }
  if(motion){
    assert(['pass','residuals'].includes(motion.status))
    assert.equal(motion.links,112)
    assert.equal(motion.windows.length,4)
    assert.equal(sum(motion.windows,v=>v.links),motion.links)
    const tracks={}
    for(const name of ['screen','projected']){
      const merged={}
      for(const kind of ['cast','arcade','other']){
        const set=motion.windows.map(v=>v[name][kind])
        merged[kind]=Object.fromEntries(['departures','highContrast','atFirst','atTwo','atThree','atFive']
          .map(k=>[k,sum(set,v=>v[k])]))
        merged[kind].peak=Math.max(...set.map(v=>v.peak))
      }
      tracks[name]=merged
      assert(motion.windows.every(v=>v[name].samples+v[name].outside===src.width*src.height*v.links))
    }
    assert(motion.windows.every(v=>v.bytes===v.links*src.width*src.height*8))
    matching(evidence.reference,'trajectory',motion.trajectory)
    matching(evidence.reference,'headless',src.headless)
    matching(bucket,'motion',{status:motion.status,links:motion.links,
      historyBytes:sum(motion.windows,v=>v.bytes),tracks,proof:hash(motion)})
    continue
  }
  if(worker){
    assert.equal(src.status,'pass')
    assert.deepEqual(src.requests,['arcade.mesh'])
    assert.deepEqual(src.errors,[])
    assert(src.marks.some(v=>v.frame>src.firstHeldFrame&&v.frame<=src.lastHeldFrame&&v.substitutions&&v.misses&&!v.resident))
    assert(src.marks.some(v=>v.frame>src.lastHeldFrame&&!v.substitutions&&!v.misses&&v.resident))
    assert(src.marks.every(v=>!v.failed&&!v.invalid&&v.profile===profile))
    for(const shot of src.snapshots)assert.deepEqual(shot.hud,shot.headless)
    bucket.workers.push({browser:src.browser,viewport:src.viewport,samples:src.marks.length,
      cuts:src.snapshots.map(v=>({title:v.title,tick:v.hud.tick,frame:v.mark.frame,
        selected:v.mark.selected,substitutions:v.mark.substitutions,resident:v.mark.resident})),
      proof:hash(src)})
    continue
  }
  const s=load('summary'), d=load('measurements'), ticks=load('headless')
  assert(!src.experimentalOverlay&&!s.source.experimentalOverlay,'Candidate results cannot stand for the published app')
  assert.equal(s.core,'pass')
  assert.deepEqual(d.issues,[])
  assert.deepEqual(d.tally,{})
  assert(Object.values(s.checks).every(v=>v===true))
  assert.equal(ticks.length,269)
  assert.equal(new Set(ticks).size,ticks.length)
  assert.equal(hash(ticks),src.headless)
  for(const key of ['width','height','world','player','scenery','orders','headless','representations'])
    matching(evidence.reference,key,src[key])
  matching(evidence.reference,'opening',ticks[0])
  matching(evidence.reference,'closing',ticks.at(-1))
  matching(evidence.reference,'handoffFinal',ticks[258])
  const transfers=load('transfers')
  assert.equal(transfers.length,7)
  assert.equal(d.network.length,transfers.length)
  const pending=new Set(['arcade','canopy','imports','village','outcrops'])
  for(const [i,p] of d.network.entries()){
    const {name,tick,mode}=p,t=transfers[i]
    assert.deepEqual([name,tick,mode],[t.name,t.tick,t.mode])
    assert(pending.has(name)&&p.bytes>0)
    assert.equal(p.digest,ticks[tick])
    if(p.mode==='deliver'){
      assert.equal(p.reason,undefined)
      pending.delete(name)
    }else assert(p.reason&&['truncate','corrupt'].includes(mode))
    assert.equal(p.actual.length,6-pending.size)
  }
  assert.equal(pending.size,0)
  const run={mode:src.mode,browser:s.source.browser,strict:s.strict,proof:hash(d)}
  if(src.mode==='regions'){
    bucket.regions++
    assert.equal(new Set(d.rows.map(r=>r.slot)).size,31)
    assert.equal(new Set(d.rows.filter(r=>r.page).map(r=>r.slot)).size,20)
    assert.equal(d.draws,2*d.rows.length+2*d.rows.filter(r=>r.page).length)
    assert(d.rows.every(r=>r.combined.before&&r.combined.after))
    assert(d.rows.filter(r=>r.page).every(r=>r.direct.before&&r.direct.after))
    matching(bucket,'isolation',{draws:d.draws,placements:s.placements,delayed:s.regions,
      permanent:d.rows.filter(v=>!v.page).length,direct:s.direct,combined:s.combined,
      maskedTrees:s.maskedTrees,otherSlots:s.otherSlots,
      changed:d.rows.filter(v=>v.combined.deep[1].missed||v.direct?.deep?.[1].missed)
        .map(v=>({name:v.name,id:v.tag,index:v.index,direct:v.direct?.deep[1].missed,combined:v.combined.deep[1].missed}))})
    bucket.runs.push(run)
    continue
  }
  assert.equal(src.mode,'sweep')
  assert(!src.force,'Forced refinement is separate from this profile comparison')
  matching(evidence.reference,'cameraPath',hash(d.cameras.map(({jitter,...cam})=>cam)))
  if(!src.jitter){
    const masks=d.temporal.flatMap(v=>Object.values(v.measures))
    const late=masks.flatMap(v=>v.settling.filter(a=>a.phase===16||a.phase===32))
    matching(bucket,'noJitter',{proof:run.proof,isolatedCuts:s.isolatedCuts,
      retainedMaskSamples:sum(masks,v=>v.retained),peak:Math.max(...late.map(v=>v.worst)),
      samePhaseAbove:sum(late,v=>v.above),castPixels:s.castPixels})
    continue
  }
  bucket.sweeps++
  const {temporal,...geometryAndState}=d
  const samePhase=temporal.flatMap(s=>Object.values(s.measures))
    .flatMap(m=>m.settling.filter(h=>h.phase===16||h.phase===32))
  run.samePhaseMax=Math.max(...samePhase.map(h=>h.worst))
  run.samePhaseAbove=sum(samePhase,h=>h.above)
  matching(bucket,'geometryAndState',hash(geometryAndState))
  assert.equal(d.rows.length,413)
  assert.equal(d.anchors.length,33)
  assert.equal(d.coverage.length,d.anchors.length)
  assert.equal(d.cameras.length,269)
  matching(evidence.reference,'trajectory',hash(d.cameras))
  matching(evidence.reference,'cast',hash(d.opening.identity))
  matching(evidence.reference,'contacts',s.actors.peak)
  matching(evidence.reference,'transfers',hash(transfers))
  assert.equal(d.opening.identity.length,272)
  assert.equal(d.opening.regions.length,31)
  const nodes=d.opening.clusterNodes
  assert(nodes>0)
  for(const [i,r] of d.rows.entries()){
    assert(r.cutValid&&r.nodes===nodes&&r.frame===i+1&&r.paired===40&&r.submitted===272)
    assert(r.pageMisses===0||r.substitutions>0)
    if(r.hold)assert.equal(r.tick,d.rows[i-1].tick)
  }
  for(const [i,c] of d.coverage.entries()){
    assert(c.matchingPose&&c.matchingProjection)
    assert.equal(c.tick,d.anchors[i].tick)
    assert.equal(ticks[c.tick],d.anchors[i].digest)
  }
  const waiting=d.anchors.find(v=>v.tick===245),recovered=d.anchors.find(v=>v.tick===246)
  assert.equal(waiting.resident.length,5)
  assert.equal(recovered.resident.length,6)
  for(const key of ['interrupted','resident','skipped','restored'])assert.equal(d.replay[key],ticks.at(-1))
  for(const key of ['restoredOpening','opening'])assert.equal(d.replay[key],ticks[0])
  for(const stop of d.temporal){
    assert(stop.historyBytes>0&&!stop.bytesChanged&&stop.fog>0&&stop.adjusted&&stop.moving)
    for(const m of Object.values(stop.measures))
      for(const h of m.settling.filter(v=>v.phase>=16))assert.equal(h.stableAbove,0)
  }
  assert(d.coverage.every(c=>!c.alternatives.unsupported))
  assert(s.isolatedCuts.views>0&&!s.isolatedCuts.empty)
  assert.equal(d.opening.regions.filter(v=>v.permanent).length,11)
  assert.equal(sum(d.coverage,c=>c.alternatives.changes),s.castPixels.changed)
  const metrics={...s.frames,nodes,cutNodeDecisions:nodes*d.rows.length,actorAllocations:272*d.rows.length,
    isolated:d.occlusion.length,isolatedOccluded:sum(d.occlusion,v=>v.whole-v.visible),
    openingHidden:d.occlusion.filter(v=>v.tick===0).length,closingHidden:d.closingControl.hidden.length,
    handoff:[waiting,recovered].map(v=>({tick:v.tick,rider:v.rider,horse:v.mount,arcade:v.arcade})),
    actors:s.actors,castPixels:s.castPixels,coverage:s.coverage,isolatedCuts:s.isolatedCuts,
    isolatedMisses:d.coverage.flatMap(c=>c.rigidControl.filter(v=>v.deep?.[1].missed).map(v=>({
      tick:c.tick,tag:v.tag,missed:v.deep[1].missed}))) }
  matching(bucket,'sweep',metrics)
  run.temporal=s.temporal
  bucket.runs.push(run)
}
for(const profile of ['standard','compact']){
  const p=evidence.profiles[profile]
  assert(p?.sweeps>=(repeat?2:1)&&p.regions>0,'Missing required '+profile+' runs')
  if(requireWorker)assert(p.workers.length>0)
  if(requireMotion)assert(p.motion?.links===112)
  if(requireControl)assert(p.noJitter)
  if(requireHandoff)assert(p.handoff?.frames===13)
}
console.log(JSON.stringify(evidence,null,2))
