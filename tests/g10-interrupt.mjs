// Test the exact exported bytes. The empty wrapper document hosts the real
// Game and Renderer and allows deterministic camera and page scheduling.
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
import {fixture} from './harness.mjs'
import {motionQuality} from './motion-quality.mjs'
import {installRoute} from './g10-route.mjs'
import {installRaster} from './g10-raster.mjs'
import {measureRegions} from './g10-regions.mjs'

const args=Object.fromEntries(process.argv.slice(2).map(v=>v.replace(/^--/,'').split('=')))
const profile=args.profile, mode=args.case||'sweep'
assert(['standard','compact'].includes(profile),'Pass --profile=standard or --profile=compact')
assert(['sweep','regions'].includes(mode),'Pass --case=sweep or --case=regions')
const root=fs.realpathSync(args.build),out=path.resolve(args.out)
assert(!out.startsWith(root+path.sep)&&out!==root&&!fs.existsSync(out),'Supply a fresh evidence directory outside the app')
fs.mkdirSync(out,{recursive:true})
const put=(name,v)=>fs.writeFileSync(path.join(out,name+'.json'),JSON.stringify(v,null,2)+'\n')
const source=n=>fs.readFileSync(path.join(root,n))
const sha=bytes=>createHash('sha256').update(bytes).digest('hex')
const manifest=JSON.parse(source('manifest.json'))
assert.equal(manifest.renderer,'spatial')
assert.equal(manifest.counts.soldiers,200)
assert.equal(manifest.counts.horses,40)
let representations=0
function verify(){
  representations=0
  for(const [name,v] of Object.entries(manifest.files)){
    assert(!path.isAbsolute(name)&&!name.split('/').includes('..'))
    for(const [extension,digest] of [['',v.sha256],['.gz',v.gzipSha256],['.br',v.brotli?.sha256]]){
      if(!digest)continue
      assert.equal(sha(source(name+extension)),digest,name+extension)
      representations++
    }
  }
  return {build:manifest.build,wire:manifest.wire,version:manifest.version,manifest:sha(source('manifest.json')),
    representations,player:manifest.files['player_bg.wasm'].sha256,
    world:manifest.files['world.json'].sha256,orders:manifest.files['orders.psbc'].sha256,
    scenery:manifest.files['scenery.json'].sha256,counts:manifest.counts}
}
const sealed=verify()
const trace=[]
{
  const {Game,initSync}=await import(pathToFileURL(path.join(root,'player.js')).href)
  initSync({module:source('player_bg.wasm')})
  const witness=new Game(source('world.json').toString(),source('orders.psbc'))
  trace.push(witness.digest())
  for(let n=1;n<=268;n++){
    assert.equal(witness.advance(1),n)
    trace.push(witness.digest())
  }
  const saved=witness.save()
  witness.seek(0);assert.equal(witness.digest(),trace[0])
  witness.advance(268);assert.equal(witness.digest(),trace.at(-1))
  witness.restore(saved);assert.equal(witness.digest(),trace.at(-1))
  witness.free()
}
const options={profile,width:512,height:320,force:args.force==='1',jitter:args.jitter!=='0'}
const provenance={...sealed,...options,mode,headless:sha(JSON.stringify(trace))}
put('source',provenance)
put('headless',trace)

// A real browser HTTP request waits for each release. Only an ephemeral
// response body is damaged, never a source file, saved state or page cache.
async function network(page){
  const gates=new Map(),counter=new Map(),receipt=[]
  function gate(name,n){
    const id=name+'/'+n
    if(!gates.has(id)){
      const {promise:ready,resolve:arrive}=Promise.withResolvers()
      const {promise:mode,resolve:publish}=Promise.withResolvers()
      gates.set(id,{ready,arrive,mode,publish})
    }
    return gates.get(id)
  }
  await page.route(/\/scenery\/[a-z]+\.mesh\?delivery=\d+$/,async route=>{
    const url=new URL(route.request().url())
    const name=path.basename(url.pathname,'.mesh'), attempt=Number(url.searchParams.get('delivery'))
    const slot=gate(name,attempt)
    slot.arrive()
    const change=await slot.mode
    if(change==='deliver'){await route.continue();return}
    if(change==='cancel'){await route.abort();return}
    const raw=source('scenery/'+name+'.mesh')
    const replacement=change==='corrupt'?raw:raw.subarray(0,Math.floor(raw.length/2))
    if(change==='corrupt')replacement[replacement.length-1]^=1
    await route.fulfill({status:200,contentType:'application/octet-stream',body:replacement})
  })
  await page.exposeFunction('releaseGeometry',async event=>{
    const name=event.name
    const attempt=(counter.get(name)||0)+1
    counter.set(name,attempt)
    const entry=gate(name,attempt)
    let timer
    try{
      await Promise.race([entry.ready,new Promise((_,bad)=>{
        timer=setTimeout(()=>bad(Error('Request not observed: '+name)),10000)
      })])
    }finally{clearTimeout(timer)}
    receipt.push({...event,attempt})
    entry.publish(event.mode)
    return true
  })
  return {receipt,close:()=>{for(const s of gates.values())s.publish('cancel')}}
}
const checks={},strict={}
const sum=(xs,fn)=>xs.reduce((n,a)=>n+fn(a),0)
function summarize(data){
  const transfer=data.network.filter(v=>v.mode==='deliver')
  checks.fivePages=transfer.length===5&&new Set(transfer.map(v=>v.name)).size===5&&transfer.every(v=>!v.reason)
  checks.twoRejected=data.network.filter(v=>v.mode!=='deliver'&&v.reason).length===2
  checks.sameProfile=(data.profile??data.opening.profile)===profile
  checks.noAuditIssues=Object.keys(data.tally).length===0
  const summary={source:provenance,checks,strict,tally:data.tally}
  const cover=(groups,field)=>[2,5,9].map((radius,i)=>{
    const views=groups.map(field).filter(v=>v?.deep)
    return {radius,checked:sum(views,v=>v.deep[i].checked),missed:sum(views,v=>v.deep[i].missed),
      nearer:sum(views,v=>v.deep[i].nearer)}
  })
  if(mode==='regions'){
    const valid=data.rows.filter(v=>v.page)
    summary.placements=valid.length
    summary.regions=data.delayed
    summary.draws=data.draws
    summary.direct=cover(valid,v=>v.direct)
    summary.combined=cover(valid,v=>v.combined)
    summary.representatives=cover(valid.filter(v=>v.index===0),v=>v.combined)
    const leaves=valid.filter(v=>v.foliage)
    const centers=leaves.flatMap(v=>Object.values(v.foliage.mixed))
    summary.maskedTrees={views:leaves.length,combined:cover(leaves,v=>v.combined),
      opaque:cover(leaves,v=>v.foliage.opaque),
      centralCutout5:sum(centers,v=>v.cutout?v.missed:0),centralOpaque5:sum(centers,v=>v.cutout?0:v.missed)}
    summary.otherSlots=cover(valid.filter(v=>!v.foliage),v=>v.combined)
    checks.placed=data.delayed===20&&data.placed===data.delayed
    checks.nonempty=valid.every(r=>r.direct?.before&&r.direct?.after&&r.combined.before&&r.combined.after)
    checks.permanent=data.rows.filter(r=>!r.page).every(r=>r.combined.changed===0&&r.combined.more===0)
    checks.coverageMeasured=summary.direct[1].checked>0&&summary.combined[1].checked>0
    strict.solidInterior=summary.maskedTrees.opaque[1].missed===0&&summary.otherSlots[1].missed===0
    strict.singlePageFivePixels=summary.direct[1].missed===0
    strict.simultaneousFivePixels=summary.combined[1].missed===0
  }else{
    const {rows,temporal,pairs,replay,roster,coverage,occlusion}=data
    const moving=rows.filter(v=>!v.hold&&v.tick>0)
    checks.allTicks=rows.length===413&&moving.length===268&&moving.every((v,i)=>v.tick===i+1)
    checks.allRoster=rows.every(v=>v.submitted===272&&v.paired===40)
    checks.contacts=pairs.moving===10720&&pairs.held===5760&&pairs.tiers.every(n=>n>0)&&pairs.crossings>0&&
      pairs.motion.missingAttachments===0&&Object.values(pairs.peak).every(v=>v<.001)
    checks.identities=roster.moving.length===40&&roster.missing.every(tag=>occlusion.some(v=>
      v.tag===tag&&v.whole>0&&!v.disjoint&&!v.exposed&&!v.visible))
    checks.changedActorsExplained=coverage.every(v=>v.alternatives.unsupported===0)
    checks.occlusion=occlusion.every(v=>!v.exposed&&!v.disjoint&&v.whole>0)
    checks.riderVisible=[245,246].every(t=>[87,10087].every(tag=>occlusion.some(v=>v.tick===t&&v.tag===tag&&v.visible>=500)))
    checks.delayedCuts=moving.some(v=>v.substitutions&&v.pageMisses)&&moving.some(v=>v.pending)&&
      [58,156,245].every(t=>data.anchors.find(a=>a.tick===t)?.resident.length<6)
    checks.handoff=moving.filter(v=>v.tick>=246).every(v=>!v.substitutions&&!v.pageMisses&&v.pages.length===6)
    checks.matchedPose=coverage.every(c=>c.matchingProjection&&c.matchingPose)
    checks.sameDigest=replay.interrupted===trace[268]&&replay.resident===trace[268]&&replay.restored===trace[268]&&
      replay.skipped===trace[268]&&replay.opening===trace[0]&&replay.restoredOpening===trace[0]
    const stop=name=>temporal.find(v=>v.name===name)?.measures
    checks.activeHistory=temporal.length===3&&temporal.every(a=>a.adjusted>0&&a.moving>0&&!a.bytesChanged&&a.fog>0)
    checks.subjects=stop('river').river.pixels>1000&&stop('cloth').cloth.pixels>500&&stop('saddle').castExit.pixels>500
    checks.interruptionVisible=stop('saddle').arcade.pixels>0&&stop('saddle').pageExit.pixels>0
    const groups=temporal.flatMap(v=>Object.values(v.measures)).filter(v=>v.pixels>0)
    const at=(v,n)=>v.settling.find(t=>t.phase===n)
    checks.noStableTrail=groups.every(v=>at(v,16).stableAbove===0&&at(v,32).stableAbove===0)
    summary.frames={moving:moving.length,held:rows.length-moving.length-1,schemas:rows.length,
      substitutions:sum(rows,r=>r.substitutions),blockedFrames:moving.filter(v=>v.substitutions||v.pending).length,
      firstSubstitution:moving.find(v=>v.substitutions)?.tick,lastSubstitution:moving.findLast(v=>v.substitutions)?.tick,
      projectionMatches:coverage.filter(v=>v.matchingPose&&v.matchingProjection).length}
    summary.temporal=temporal.map(v=>({name:v.name,tick:v.tick,historyBytes:v.historyBytes,
      masks:Object.fromEntries(Object.entries(v.measures).filter(([,m])=>m.pixels).map(([k,m])=>[k,
        {pixels:m.pixels,retained:m.retained,largest:m.retainedComponent,above16:at(m,16).above,
          stable16:at(m,16).stableAbove,unstableInput:at(m,16).unstable,peak16:at(m,16).worst,above32:at(m,32).above}]))}))
    summary.coverage=Object.fromEntries(['delayed','cast','permanent','resident'].map(k=>[k,cover(coverage,v=>v.categories[k])]))
    const rigid=coverage.flatMap(v=>v.rigidControl)
    summary.isolatedCuts={views:rigid.length,empty:rigid.filter(v=>!v.before||!v.after).length,
      deep:cover(rigid,v=>v)}
    strict.isolatedCuts=summary.isolatedCuts.deep[1].missed===0
    summary.castPixels={changed:sum(coverage,c=>c.alternatives.changes),
      coveredWhileDelayed:sum(coverage,c=>c.alternatives.earlier),
      coveredWhenResident:sum(coverage,c=>c.alternatives.later),
      unsupported:sum(coverage,c=>c.alternatives.unsupported)}
    summary.actors={seen:roster.seen.length,notFrontmost:roster.missing,movingMounts:roster.moving.length,
      paired:pairs.moving,held:pairs.held,tiers:pairs.tiers,crossings:pairs.crossings,peak:pairs.peak}
    summary.replay=replay
    checks.sampledSupport=summary.coverage.delayed[1].checked>0
    strict.noInputResidual=temporal.every(v=>!v.measures.castExit.retained)
    strict.noSamePhaseChange=groups.every(v=>!at(v,16).above)
    strict.sceneInterior=summary.coverage.delayed[1].missed===0
    strict.castInterior=summary.coverage.cast[1].missed===0
    strict.identicalFrontmost=coverage.every(c=>!c.lostActors.length)
  }
  summary.core=Object.values(checks).every(Boolean)?'pass':'fail'
  summary.stress=Object.values(strict).every(Boolean)?'pass':'residuals'
  return summary
}
await fixture(async page=>{
  const {receipt,close}=await network(page)
  try{
    provenance.browser=page.context().browser().version()
    await page.evaluate(installRoute,{...options,trace})
    await page.evaluate(installRaster)
    await page.evaluate(motionQuality)
    let data
    if(mode==='regions') data=await page.evaluate(measureRegions)
    else{
      for(const [to,title] of [[0,'valley'],[58,'river'],[156,'cloth'],[194,'arcade-rejected'],[245,'saddle-awaiting'],[246,'saddle-recovered'],[268,'tracking']]){
        const stage=await page.evaluate(n=>qa.runThrough(n),to)
        console.log(title,stage.tick,stage.frame,JSON.stringify(stage.issues))
        await page.screenshot({path:path.join(out,title+'.png')})
      }
      data=await page.evaluate(()=>qa.replay())
    }
    put('transfers',receipt)
    put('measurements',data)
    assert.deepEqual(verify(),sealed,'Export changed during the run')
    const summary=summarize(data)
    put('summary',summary)
    console.log('Interrupted geometry',profile,mode,summary.core,summary.stress)
    console.log('Failed checks',Object.keys(checks).filter(key=>!checks[key]))
    console.log('Residuals',Object.keys(strict).filter(key=>!strict[key]))
    assert.equal(summary.core,'pass')
    if(args.strict==='1')assert.equal(summary.stress,'pass')
  }catch(err){
    put('failure',{message:String(err),trace:err.stack,receipt})
    try{put('audit',await page.evaluate(()=>({issues:qa.issues,tally:qa.tally,rows:qa.rows,network:qa.order})))}catch{}
    throw err
  }finally{close()}
},{root,client:'.',content:'.',width:options.width,height:options.height,compact:profile==='compact'})
