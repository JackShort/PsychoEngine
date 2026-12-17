// Read-only audit of the published G11 record. The default check only needs
// this file and docs/evidence. With --project, verify linked movies, manifests,
// frame receipts and file sizes. Use film.verify to rehash all image bytes.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {fileURLToPath} from 'node:url'

const engine=fs.realpathSync(fileURLToPath(new URL('../',import.meta.url)))
const resolve=name=>{
  const file=path.resolve(engine,name)
  assert(file.startsWith(engine+path.sep)&&file===fs.realpathSync(file),'Expected a local archive file')
  return file
}
const read=file=>JSON.parse(fs.readFileSync(resolve(file),'utf8'))
const a=read('docs/evidence/g11.json')
const {master:m,review:q,repair:r,links,inventory}=a
const buffer=Buffer.alloc(256*1024)
let hashed=0,bytes=0
function check(row,base=''){
  const file=resolve(path.join(base,row.path))
  const fd=fs.openSync(file,'r')
  try{
    assert.equal(fs.fstatSync(fd).size,row.bytes,row.path)
    const hash=createHash('sha256')
    for(;;){
      const n=fs.readSync(fd,buffer,0,buffer.length,null)
      if(!n)break
      hash.update(buffer.subarray(0,n))
    }
    assert.equal(hash.digest('hex'),row.sha256,row.path)
    hashed++
    bytes+=row.bytes
  }finally{fs.closeSync(fd)}
}
assert.equal(a.plan,m.plan)
assert.equal(m.states,m.headless.stateHash)
assert.equal(m.take,m.headless.take)
assert.equal(m.take,q.replay)
assert.equal(m.states,q.states)
assert.equal(q.queuedMasters,0)
assert.deepEqual(q.tiles,[143,144,335,336,364,479,480,575])
assert.deepEqual(q.repeated,[364,143,364])
assert(a.mcp.sameIntent&&a.mcp.samePose&&a.mcp.job===a.initial)
assert.equal(q.frames,192)
assert.equal(q.affected,q.frames)
assert.equal(q.pairedMasks,400)
assert(q.margin>=.05-1e-8&&q.visibleMargin>=.05&&q.isolatedMargin>=.05)
assert.equal(q.cameraCollision.blocker,'arch')
assert(q.cameraCollision.collision&&q.cameraCollision.nearPlane.penetrating)
assert.deepEqual(q.obstructionIntervals.find(x=>x.occluder===q.blocker).range,q.obstruction)
const occluded=q.occluders.filter(v=>v.pixels>0).map(v=>v.frame)
assert.deepEqual(occluded,Array.from({length:q.obstruction[1]-q.obstruction[0]},(_,i)=>i+q.obstruction[0]))
assert.deepEqual([m.headless.compared,m.headless.differences,m.ticks],[1441,0,1440])
assert.deepEqual([m.frames,m.settings.width,m.settings.height],[576,3840,2160])
assert.deepEqual(m.settings.frames,Array.from({length:576},(_,i)=>i))
assert.deepEqual(m.settings.passes,['direct','indirect'])
assert.deepEqual(Object.values(m.shots).map(s=>[s.frames,s.lens]),[[144,24],[192,50],[144,85],[96,35]])
assert.equal(m.focus.frame,364)
assert.equal(m.focus.focusErrorMeters,0)
assert.equal(m.schedules.length,9)
assert(m.schedules.every(s=>s.allSamplesInsideShot&&s.firstReset))
assert.equal(m.work.samples,m.frames*3*32)
assert.equal(m.audio.samples,1152000)
assert.equal(m.audio.channels,2)
assert.equal(m.audio.rate,48000)
assert(m.audio.scheduledDriftSamples<=1)
assert.equal(a.seekAudio.differences,0)
assert.deepEqual([r.afterFrame,r.reusedFrames,r.renderedFrames,r.renderedPasses],[351,351,225,673])
assert(r.reusedAudio&&r.earlierFrameUnchanged&&r.pixels.match&&r.pixels.rmse<=r.pixels.tolerance)
assert.equal(r.ledgerHashes['mix.wav'],links.mix.sha256)
assert.equal(r.ledgerHashes['states.json'],links.states.sha256)
assert.deepEqual(a.comparisons.map(v=>v.frame),[144,364,480])
for(const row of a.comparisons){
  assert(row.sameReportedDevice&&row.match)
  const t=a.pinnedRuntime.comparison
  assert.equal(t.linearRgbRmse,.0025)
  assert(row.channels.png.meanAbsolute8<=t.displayRgbMeanAbsolute8)
  assert(row.channels.png.p99Absolute8<=t.displayRgbP99Absolute8)
  for(const c of ['beauty','direct','indirect'])assert(row.channels[c].sameSchedule&&row.channels[c].rmse<=t.linearRgbRmse)
}
assert(a.missingEncoder.verified)
assert.equal(a.browserReview.views[0].played.length,2)
assert.equal(a.proxy.pngFrames,m.frames)
for(const [i,movie] of [a.delivery,a.proxy].entries()){
  assert.equal(movie.decoded,576)
  assert.equal(movie.seconds,24)
  assert.equal(movie.samples,m.audio.samples)
  assert.equal(movie.gridChecks.length,12)
  assert(movie.waveform.peakOffsetSamples<=m.audio.rate/24)
  assert.equal(movie.media.sha256,links.deliveries[i].sha256)
}
assert.equal(a.exhibits.length,4)
for(const asset of a.exhibits)check(asset)
const project=process.argv.includes('--project')
let measured=0
if(project){
  for(const key of ['manifest','plan','mix','cueSheet','states','roster','credits','paired','passes','focus','exposure'])check(links[key])
  for(const item of links.isolated)check(item)
  for(const item of links.deliveries){check(item);check(item.receiptDigest)}
  const manifest=read(links.manifest.path)
  assert.equal(manifest.plan,m.plan)
  assert.equal(manifest.build,m.build)
  assert.deepEqual(manifest.renderer,a.pinnedRuntime.renderer)
  assert.deepEqual(manifest.settings.frames,m.settings.frames)
  const dir=links.film
  let sum=0,sourceBytes=0
  for(const entry of Object.values(manifest.files)){check(entry,dir);sum+=entry.bytes}
  for(const i of m.settings.frames){
    const receipt=manifest.receipts[i],n=String(i).padStart(6,'0')
    assert.equal(receipt.path,'frames/'+n+'.json')
    check(receipt,dir)
    const row=read(path.join(dir,receipt.path))
    assert.equal(row.plan,m.plan)
    assert.equal(row.frame,i)
    assert.deepEqual(row.sample.samples,[2000*i,2000*(i+1)])
    sum+=receipt.bytes
    for(const key of ['png/'+n+'.png','exr/'+n+'.exr','passes/direct/'+n+'.exr','passes/indirect/'+n+'.exr']){
      const entry=row.files[key]
      assert.equal(entry.path,key)
      assert.equal(fs.statSync(resolve(path.join(dir,key))).size,entry.bytes,key)
      sum+=entry.bytes
      measured++
      if(key.startsWith('png/'))sourceBytes+=entry.bytes
    }
  }
  assert.equal(sum,inventory.bytes)
  assert.equal(sourceBytes,a.proxy.pngBytes)
  assert.equal(inventory.manifestReceipts+measured+Object.keys(manifest.files).length,m.checked)
}
// The later release inspected two production frames without starting another
// GPU worker, then exercised pass cancellation on a separate project.
const recovery=read('docs/evidence/cinema-recovery.json')
const {archive,interrupted,independent,failed,resume,sameLengthDamage}=recovery
const {releaseRecheck,plans,shortTest,jobs}=read('docs/evidence/g11-reaudit.json')
assert.equal(releaseRecheck.host,recovery.host)
assert.equal(releaseRecheck.shortTest.build,recovery.build)
assert.equal(releaseRecheck.shortTest.verified,66)
assert(releaseRecheck.shortTest.isolatedMatch&&releaseRecheck.allPlansAndJobsMatch)
assert.deepEqual(releaseRecheck.shortTest.formats,shortTest.formats)
assert.deepEqual(jobs.map(job=>job.completed),[91,111,352,576])
assert.equal(releaseRecheck.files,Object.values(plans).reduce((n,row)=>n+row.checked,0))
assert.equal(releaseRecheck.bytes,Object.values(plans).reduce((n,row)=>n+row.bytes,0))
assert(Object.values(plans).every(row=>row.states===1441&&!row.differences&&!row.failures))
assert.equal(archive.manifest,links.manifest.sha256)
assert.equal(archive.plan,a.plan)
assert.equal(archive.ticks,m.ticks+1)
assert(archive.audio.filesVerified&&archive.audio.matchedInputs)
assert.equal(archive.audio.samples,m.audio.samples)
assert.equal(archive.images.committedFrames,2)
assert.equal(archive.images.passesToRender,0)
assert.deepEqual(archive.images.rows.map(row=>row.frame),q.repeated)
assert(!archive.queueEligible&&archive.blockers.includes('runtimeChanged'))
assert.equal(recovery.attestation.state,'attested')
assert.equal(recovery.psychoscriptCalls,2)
assert.equal(interrupted.state,'cancelled')
assert.equal(interrupted.progress.completed,0)
assert.equal(interrupted.progress.pass,'indirect')
assert(interrupted.queue.planBusy&&!interrupted.checkpoint.committed)
assert.deepEqual(interrupted.checkpoint.staged,['beauty','direct'])
assert.deepEqual(sameLengthDamage.sha256Scan.invalid,['direct'])
assert.equal(resume.recoveredPasses,1)
assert.equal(resume.renderedPasses,15)
assert.equal(resume.totalPasses,resume.reusedPasses+resume.renderedPasses)
assert.equal(resume.passesProcessed,resume.totalPasses)
assert(resume.reusedAudio&&independent.match&&independent.sameDevice)
assert(independent.channels.direct.sameSchedule)
assert(independent.channels.direct.rmse<=recovery.renderer.comparison.linearRgbRmse)
assert.equal(failed.lastProgress.phase,'validate')
assert.equal(failed.lastProgress.plan,recovery.plan)
assert(recovery.verification.valid&&recovery.verification.passesToRender===0)
const fixture=process.argv.includes('--recovery')
if(fixture){
  const dir=path.join(recovery.project,'.engine/films',recovery.plan)
  const file=path.join(dir,'manifest.json')
  check({path:file,sha256:recovery.verification.manifest,bytes:fs.statSync(resolve(file)).size})
  const manifest=read(file)
  assert.equal(manifest.stateHash,recovery.states)
  assert.equal(manifest.frames,4)
  assert.equal(manifest.audio.master.samples,8008)
  for(const row of Object.values(manifest.files))check(row,dir)
  for(const receipt of Object.values(manifest.receipts)){
    check(receipt,dir)
    const row=read(path.join(dir,receipt.path))
    for(const image of Object.values(row.files))check(image,dir)
  }
  for(const [asset,sha] of Object.entries(recovery.retainedWithoutRewriting)){
    assert.equal(createHash('sha256').update(fs.readFileSync(resolve(path.join(dir,asset)))).digest('hex'),sha)
  }
}

console.log(JSON.stringify({record:'G11',project,fixture,plan:a.plan,exhibits:a.exhibits.length,hashChecks:hashed,hashedBytes:bytes,imageSizes:measured}))
