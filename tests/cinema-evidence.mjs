// Verification of the Under the Arch acceptance media. Keep the fixture's
// expected roster, cuts and test stimuli separate from production code.
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'

export const cuts=[0,144,336,480]
export const focus=364
export const frames=[143,144,335,336,focus,479,480,575]
export const isolatedFrames=[144,focus,480]
export const indirect='passes/indirect/000144.exr'
const shots=['valley','rail','arch','rise']
const focal=[24,50,85,35]
const range=(n,first=0)=>Array.from({length:n},(_,i)=>i+first)
const pad=i=>String(i).padStart(6,'0')
const read=(dir,name)=>JSON.parse(fs.readFileSync(path.join(dir,name),'utf8'))
const sha=(dir,name)=>createHash('sha256').update(fs.readFileSync(path.join(dir,name))).digest('hex')
export const ledgers=dir=>Object.fromEntries(['mix.json','mix.wav','states.json','ids.json','audio.receipt.json'].map(k=>[k,sha(dir,k)]))
export function checkpoint(dir){
  assert(fs.existsSync(path.join(dir,'frames/000351.json')))
  assert(!fs.existsSync(path.join(dir,'frames/000352.json')))
  return {ledgers:ledgers(dir),withheld:sha(dir,indirect),earlier:sha(dir,'frames/000143.json')}
}
export function repaired(dir,before,job){
  assert.deepEqual(ledgers(dir),before.ledgers)
  assert.equal(sha(dir,'frames/000143.json'),before.earlier)
  assert.deepEqual([job.reusedFrames,job.renderedFrames,job.renderedPasses],[351,225,673])
  assert.equal(job.reusedAudio,true)
  return {afterFrame:351,withheld:indirect,original:before.withheld,restored:sha(dir,indirect),
    reusedFrames:job.reusedFrames,reusedAudio:job.reusedAudio,renderedFrames:job.renderedFrames,
    renderedPasses:job.renderedPasses,earlierFrameUnchanged:true,ledgerHashes:before.ledgers}
}
function audio(dir,manifest){
  const mix=read(dir,'mix.json')
  const receipt=read(dir,'audio.receipt.json')
  const body=fs.readFileSync(path.join(dir,'mix.wav'))
  assert.equal(body.toString('utf8',0,4),'RIFF')
  assert.equal(body.readUInt16LE(20),1)
  assert.equal(body.readUInt16LE(22),2)
  assert.equal(body.readUInt32LE(24),48000)
  assert.equal(body.readUInt16LE(34),16)
  assert.equal(body.length,44+4*1152000)
  assert.equal(body.readUInt32LE(40),body.length-44)
  assert.equal(mix.origin,0)
  assert.equal(mix.samples,1152000)
  assert.equal(mix.mix.master.samples,1152000)
  assert.equal(mix.mix.master.clipped,0)
  assert.equal(mix.mix.master.voices,mix.events.length)
  assert.equal(mix.mix.master.channels,2)
  assert(mix.mix.master.maxDriftSamples<=1)
  assert.equal(receipt.files['mix.wav'].sha256,sha(dir,'mix.wav'))
  assert.equal(receipt.files['mix.json'].sha256,sha(dir,'mix.json'))
  assert.deepEqual(receipt.report,mix.mix)
  if(manifest)assert.deepEqual(manifest.audio,mix.mix)
  const ids=new Set()
  let maxDrift=0,last=-1
  for(const event of mix.events){
    assert(!ids.has(event.id))
    ids.add(event.id)
    const at=event.tick===undefined?event.frame*2000:event.tick*800
    maxDrift=Math.max(maxDrift,Math.abs(event.sample-at))
    assert(event.sample>=last&&event.sample<mix.samples)
    last=event.sample
  }
  assert(maxDrift<=1)
  const hoof=mix.events.filter(e=>e.cue==='hoof')
  assert.equal(hoof.length,mix.footfalls.scheduled)
  assert(hoof.some(e=>e.id.startsWith('rail-')))
  return {...mix.mix.master,listenerHash:mix.listenerHash,cues:mix.events.length,footsteps:mix.footfalls,
    scheduledDriftSamples:maxDrift,firstHoofSample:hoof[0].sample,lastHoofSample:hoof.at(-1).sample}
}
export function reviewReceipts({dir,arch,plan,from=0,through=576,manifest}){
  const states=read(dir,'states.json')
  assert.equal(states.tickRate,60)
  assert.equal(states.digests.length,1441)
  assert.equal(states.events,arch.valid.events)
  assert.equal(states.digests.at(-1),arch.valid.state)
  const rows=[],totals={}
  const work={samples:0,draws:0,warmupDraws:0,frameSeconds:0,imageBytes:0}
  let previous
  for(const frame of range(through-from,from)){
    const index=cuts.findLastIndex(i=>i<=frame),shot=shots[index]
    const r=read(dir,'frames/'+pad(frame)+'.json')
    const sample=r.sample
    assert.equal(r.frame,frame)
    assert.equal(r.plan,plan.id)
    assert.equal(sample.take,arch.valid.take)
    assert.deepEqual(sample.samples,[frame*2000,(frame+1)*2000])
    assert.deepEqual(sample.fps,[24,1])
    assert.equal(sample.time.index,frame)
    assert.equal(sample.time.centerSeconds,(frame+.5)/24)
    assert.equal(sample.views.length,1)
    const code=[0,0,Math.floor(frame/24),frame%24].map(n=>String(n).padStart(2,'0')).join(':')
    assert.equal(sample.time.timecode,code)
    assert.equal(r.timecode,code)
    const view=sample.views[0],c=view.camera,b=r.reports.beauty
    assert.equal(view.shot,shot)
    assert.equal(view.cut,cuts.includes(frame))
    assert.equal(view.trajectory.discontinuity,view.cut)
    assert.equal(view.state,states.digests[c.tick])
    assert.equal(c.shutter,180)
    assert.equal(c.focalMm,focal[index])
    assert.equal(c.takeTick,(frame+.5)*2.5)
    const required=['png/'+pad(frame)+'.png','exr/'+pad(frame)+'.exr',
      'passes/direct/'+pad(frame)+'.exr','passes/indirect/'+pad(frame)+'.exr']
    assert.deepEqual(Object.keys(r.files).sort(),required.sort())
    for(const channel of ['beauty','direct','indirect']){
      assert.equal(r.reports[channel].samples,32)
      assert.equal(r.reports[channel].draws,40)
      assert.equal(r.schedule[channel].length,64)
      work.samples+=r.reports[channel].samples
      work.draws+=r.reports[channel].draws
      work.warmupDraws+=r.reports[channel].draws-r.reports[channel].samples
    }
    if(frame===0)assert.deepEqual([b.cast.soldiers,b.cast.mounts,b.cast.vehicles],[200,40,8])
    const rider=view.subjects.find(s=>s.id==='oak-rider')
    if(shot==='rail'||shot==='arch'){
      assert.equal(rider.entity,arch.rider.entity)
      assert.equal(view.focusOn,'oak-rider')
      if(shot==='rail'||frame>=focus)assert(Math.abs(rider.focusErrorMeters)<1e-8)
    }
    if(frame===focus){
      assert.equal(view.focusMix,1)
      assert.deepEqual(rider.position,arch.rider.position)
    }
    const resolved=b.irradiance.resolved
    assert(resolved.valid>0&&resolved.mean>0)
    assert.equal(b.lighting.raysScheduled,b.lighting.probes*96)
    const luminance=c.exposure*b.linear.mean
    const exposureChange=view.cut||!previous?0:Math.abs(Math.log2(c.exposure/previous.exposure))
    const lightChange=view.cut||!previous?0:Math.abs(Math.log2(luminance/previous.luminance))
    const row={frame,shot,timecode:code,seconds:r.seconds,bytes:Object.values(r.files).reduce((n,v)=>n+v.bytes,0),
      exposure:c.exposure,focus:c.focusMeters,luminance,exposureChange,lightChange,indirect:resolved.mean,
      initialIndirect:b.irradiance.initial.mean,clippedFraction:b.clippedFraction,linearPeak:b.linear.peak,
      seatError:b.cast.seatDriftM,penetration:b.cast.penetrationM,rider:rider?.status}
    work.frameSeconds+=row.seconds
    work.imageBytes+=row.bytes
    rows.push(row)
    previous=row
    const stats=totals[shot]??={frames:0,lens:c.focalMm,maxima:{},minima:{},seconds:0,bytes:0}
    stats.frames++
    stats.seconds+=row.seconds
    stats.bytes+=row.bytes
    for(const key of ['luminance','exposure','exposureChange','lightChange','focus','indirect','clippedFraction','linearPeak','seatError','penetration']){
      if(!Number.isFinite(row[key]))continue
      if(!stats.maxima[key]||row[key]>stats.maxima[key].value)stats.maxima[key]={value:row[key],frame}
      if(!stats.minima[key]||row[key]<stats.minima[key].value)stats.minima[key]={value:row[key],frame}
    }
  }
  if(manifest){
    assert.equal(manifest.plan,plan.id)
    assert.equal(manifest.take,arch.valid.take)
    assert.equal(manifest.stateHash,plan.stateHash)
    assert.equal(manifest.events,arch.valid.events)
    assert.equal(manifest.device.verifiedTicks,1441)
    assert.equal(manifest.device.finalState,arch.valid.state)
    assert.equal(manifest.frames,576)
    assert.equal(Object.keys(manifest.receipts).length,576)
    assert.deepEqual(Object.values(totals).map(s=>s.frames),[144,192,144,96])
    for(const [sub,ext] of [['frames','json'],['png','png'],['exr','exr'],['passes/direct','exr'],['passes/indirect','exr']]){
      const names=fs.readdirSync(path.join(dir,sub)).filter(n=>n.endsWith('.'+ext)).sort()
      assert.deepEqual(names,range(576).map(i=>pad(i)+'.'+ext))
    }
  }
  return {rows,shots:totals,work,audio:audio(dir,manifest)}
}
export function scheduleCheck(call,plan,frame,channel='beauty'){
  const packet=call('film.schedule',{plan,frame,channel})
  assert.equal(packet.matchesReceipt,true)
  assert.equal(packet.total,32)
  assert.equal(packet.offset,0)
  assert.equal(packet.next,null)
  assert.equal(packet.rows.length,32)
  assert.equal(packet.weightSum,1)
  assert.equal(packet.warmup,8)
  const shot=shots[cuts.findLastIndex(i=>i<=frame)]
  const takeTicks=[]
  for(const [n,s] of packet.rows.entries()){
    const t=Math.floor(n/4)
    const tick=2.5*(frame+.5+((t+.5)/8-.5)*.5)
    assert.equal(s.takeTick,tick)
    assert.equal(s.tick,Math.ceil(tick))
    assert.equal(s.shot,shot)
    assert.equal(s.weight,1/32)
    assert.equal(s.reset,n===0)
    assert.equal(s.index,n)
    assert.equal(s.sample,n)
    if(n%4===0)takeTicks.push(tick)
  }
  assert.equal(new Set(takeTicks).size,8)
  assert.equal(new Set(packet.rows.map(s=>s.seed)).size,1)
  assert.equal(new Set(packet.rows.map(s=>JSON.stringify(s.camera.filmShift))).size,32)
  return {frame,channel,shot,schedule:packet.schedule,hash:packet.sha256,seed:packet.rows[0].seed,takeTicks,weightSum:1,
    firstReset:true,allSamplesInsideShot:true}
}
// Compare every channel of a single-frame WAV with the original mix. The
// short extract still needs the next gain key and any footstep candidates
// from the rest of its final priority window.
export function comparePcmExtract({project,call,plan,isolated,frame}){
  assert.equal(isolated.take,plan.take)
  assert.equal(isolated.stateHash,plan.stateHash)
  const dir=path.join(project,plan.root)
  const clipDir=path.join(project,isolated.root)
  const reference=call('film.audio',{plan:plan.id,frame})
  const part=call('film.audio',{plan:isolated.id,view:'cues'})
  const window=reference.rows[0]
  assert.equal(window.startSample,part.origin)
  assert.equal(window.pcm.samples,part.samples)
  assert.equal(part.total,window.cues)
  const prior=read(dir,'mix.json').events.filter(e=>e.sample<window.endSample)
  assert.equal(part.preRollCues,prior.filter(e=>e.sample<part.origin).length)
  assert.deepEqual(read(clipDir,'mix.json').events,prior)
  const clip=fs.readFileSync(path.join(clipDir,'mix.wav')).subarray(44)
  const start=44+4*window.fileSample
  const continuous=fs.readFileSync(path.join(dir,'mix.wav')).subarray(start,start+part.samples*4)
  assert.equal(clip.length,continuous.length)
  let largest=0,square=0,differences=0
  for(let i=0;i<clip.length;i+=2){
    const delta=clip.readInt16LE(i)-continuous.readInt16LE(i)
    largest=Math.max(largest,Math.abs(delta))
    square+=delta*delta
    differences+=Number(delta!==0)
  }
  const result={frame,plan:isolated.id,matchedEvents:prior.length,preRoll:part.preRollCues,
    cues:part.total,origin:part.origin,samples:part.samples,largest,rms:Math.sqrt(square/(clip.length/2)),
    components:clip.length/2,differences,unit:'PCM16 codes',sha256:part.sha256}
  assert(largest<=2&&result.rms<.2,JSON.stringify(result))
  return result
}
export function isolationCheck({project,call,plan,frame,isolated}){
  const dir=path.join(project,isolated.root)
  const other=read(dir,'manifest.json')
  assert.equal(other.frames,1)
  assert.deepEqual(other.settings.frames,[frame])
  assert.equal(other.settings.tileSize,53)
  assert.equal(other.device.sampleDelayMs,17)
  assert.equal(other.device.verifiedTicks,1441)
  assert.equal(other.stateHash,plan.stateHash)
  assert.equal(other.take,plan.take)
  const diff=call('film.diff',{left:plan.id,right:isolated.id})
  assert.equal(diff.frames.count,0)
  const match=call('film.compare',{left:plan.id,right:isolated.id,frame,decode:true,sheet:true,tileWidth:480})
  assert(match.match,JSON.stringify(match.rows))
  assert(match.sameTake&&match.sameReportedDevice&&match.sameRenderer&&match.sameLightingBudget)
  assert.equal(match.rows.length,1)
  assert.equal(match.pairs[0].frame,frame)
  assert(fs.existsSync(path.join(project,match.path)))
  const schedules={}
  const channels=match.rows[0].channels
  for(const name of ['png','beauty','direct','indirect']){
    const x=channels[name]
    assert(x.sameSchedule&&x.match)
    assert.equal(x.samples,3840*2160*3)
    if(name==='png'){
      assert(x.meanAbsolute8<=match.profile.displayRgbMeanAbsolute8)
      assert(x.p99Absolute8<=match.profile.displayRgbP99Absolute8)
    }else{
      assert(x.rmse<=match.profile.linearRgbRmse)
      const independent=scheduleCheck(call,isolated.id,frame,name)
      const master=scheduleCheck(call,plan.id,frame,name)
      assert.deepEqual(master,independent)
      schedules[name]=master
    }
  }
  return {frame,isolated:isolated.id,seconds:other.profile.seconds,device:match.rightDevice,comparison:match.profile,
    sameReportedDevice:match.sameReportedDevice,match:match.match,decode:true,schedules,channels,sheet:match.path,artifact:match.artifact}
}
export function masterReview({project,call,arch,sheet,plan,verified}){
  const dir=path.join(project,plan.root)
  const manifest=read(dir,'manifest.json')
  assert.equal(plan.id,verified.plan)
  assert(verified.valid&&verified.frames===576&&verified.expectedSamples===1152000)
  assert.deepEqual([manifest.settings.width,manifest.settings.height,manifest.settings.temporal,manifest.settings.spatial],[3840,2160,8,4])
  assert.equal(manifest.settings.tileSize,128)
  assert.equal(manifest.device.sampleDelayMs,0)
  assert.equal(manifest.revision,arch.source.revision)
  assert.equal(manifest.stateHash,sheet.stateHash)
  assert.equal(manifest.take,sheet.take)
  assert.equal(manifest.mode,'offline')
  assert.equal(manifest.device.shadows,4096)
  assert.equal(manifest.settings.rays,96)
  const headless=call('film.replay',{plan:plan.id,offset:910,limit:4})
  assert(headless.valid&&headless.matchesPlan&&headless.matchesLedger)
  assert.equal(headless.compared,1441)
  assert.equal(headless.stateHash,plan.stateHash)
  assert.equal(headless.events,plan.eventHash)
  assert.equal(headless.take,plan.take)
  assert.equal(headless.differences,0)
  assert.deepEqual(headless.rows.map(row=>row.tick),[910,911,912,913])
  assert(headless.rows.every(r=>r.match))
  const media=reviewReceipts({dir,arch,plan,manifest})
  const mix=call('film.audio',{plan:plan.id,limit:0})
  assert.equal(mix.samples,1152000)
  assert.equal(mix.origin,0)
  assert.deepEqual(mix.channels,['L','R'])
  assert.equal(mix.selection.cues,media.audio.cues)
  assert.equal(mix.selection.pcm.samples,mix.samples)
  assert.equal(mix.selection.pcm.peak,media.audio.peak)
  assert.equal(mix.sha256,sha(dir,'mix.wav'))
  assert(Math.abs(mix.selection.pcm.rms-media.audio.rms)<1e-9)
  const shots=Object.keys(media.shots).map(shot=>{
    const scan=call('film.audio',{plan:plan.id,shot,view:'cues',cue:'hoof',limit:2})
    assert.equal(scan.selection.pcm.samples,media.shots[shot].frames*2000)
    assert(scan.rows.every(c=>c.sample===c.sourceTick*800&&c.sample===c.frame*2000+c.inFrame))
    return {shot,...scan.selection,first:scan.rows[0]}
  })
  assert.equal(shots.reduce((n,s)=>n+s.cues,0),media.audio.footsteps.scheduled)
  media.audio.pcm=mix.selection.pcm
  media.audio.shots=shots
  const metrics=call('film.metrics',{plan:plan.id,limit:0,test:{field:'samples',op:'eq',value:32}})
  assert.equal(metrics.take,arch.valid.take)
  assert.equal(metrics.committed,576)
  assert.equal(metrics.summary.lightChangeStops.samples,572)
  assert.deepEqual(metrics.matches.ranges,[[0,576]])
  for(const [key,field] of Object.entries({exposure:'exposure',indirect:'indirect',lightChange:'lightChangeStops',
    exposureChange:'exposureChangeStops',linearPeak:'linearPeak',clippedFraction:'clippedFraction',luminance:'luminance'})){
    const max=Math.max(...media.rows.map(row=>row[key]))
    assert(Math.abs(max-metrics.summary[field].max.value)<1e-8,field)
  }
  const counters=['cast/seatDriftM','cast/penetrationM','cast/mounts','cast/soldiers','cast/vehicles','cast/banners',
    'lighting/lightOverflow','lighting/raysScheduled','irradiance/resolved/valid','effects/drops','effects/active',
    'visibility/pendingDiameter','draws']
  const signals=call('film.metrics',{plan:plan.id,limit:0,fields:counters.map(name=>'/reports/beauty/'+name)})
  const countersByName=Object.fromEntries(counters.map(field=>[field,signals.summary['/reports/beauty/'+field]]))
  assert.equal(countersByName.draws.samples,576)
  assert.equal(countersByName.draws.min.value,40)
  assert.equal(countersByName.draws.max.value,40)
  assert.equal(media.work.samples,576*3*32)
  assert.equal(media.work.draws,576*3*40)
  assert.equal(media.work.warmupDraws,576*3*8)
  const pose=call('film.compare',{left:sheet.plan,right:plan.id,frames,mode:'pose',sheet:true,tileWidth:480})
  assert(pose.match&&pose.sameTake)
  assert.deepEqual(pose.pairs.map(p=>p.frame),frames)
  const marked=[0,...frames]
  const passes=call('film.inspect',{plan:plan.id,frames:marked,channels:['png','beauty','direct','indirect'],tileWidth:400})
  assert.deepEqual(passes.rows.map(r=>r.frame),marked)
  const schedules=[]
  const levels=passes.rows.map(row=>{
    const c=row.channels
    assert.equal(row.samples,32)
    assert(c.png.displayLuma8>0&&c.beauty.meanLinearLuminance>0&&c.direct.meanLinearLuminance>0&&c.indirect.meanLinearLuminance>0)
    assert.equal(c.beauty.primaries,'sRGB D65')
    assert.equal(c.beauty.channels.A.min,1)
    assert.equal(c.beauty.channels.A.max,1)
    assert(Math.abs(c.beauty.meanLinearLuminance*row.camera.exposure-media.rows[row.frame].luminance)<.0001)
    schedules.push(scheduleCheck(call,plan.id,row.frame))
    return {frame:row.frame,timecode:row.timecode,displayCode:c.png.displayLuma8,direct:c.direct.meanLinearLuminance,
      indirect:c.indirect.meanLinearLuminance,beauty:c.beauty.meanLinearLuminance,peak:c.beauty.peak,aboveOne:c.beauty.componentsAboveOne,
      gi:row.irradiance,lighting:row.lighting,cast:row.cast,compression:c.beauty.compression}
  })
  const bounce=levels.filter(x=>[336,364,479].includes(x.frame)).map(x=>x.indirect)
  assert(new Set(bounce).size===3)
  // Largest adjacent luminance step in each shot. Include both source
  // images so a passing foreground object is distinguishable from a flash.
  const changes=Object.entries(media.shots).map(([shot,data],i)=>{
    const {frame,value}=data.maxima.lightChange
    assert(frame>cuts[i]&&frame<(cuts[i+1]??576))
    return {shot,frame,lightChangeStops:value,exposureChangeStops:media.rows[frame].exposureChange}
  })
  const changeSheet=call('film.inspect',{plan:plan.id,frames:changes.flatMap(m=>[m.frame-1,m.frame]),channels:['png'],tileWidth:480})
  const rack=call('film.inspect',{plan:plan.id,frames:[336,348,354,359,364],channels:['png'],tileWidth:560})
  const focusSteps=rack.rows.map(r=>({frame:r.frame,meters:r.camera.focusMeters}))
  assert(focusSteps.every((v,i)=>i===0||v.meters<focusSteps[i-1].meters))
  const tracking=['rail','arch'].map(shot=>{
    const scan=call('film.metrics',{plan:plan.id,subject:'oak-rider',shot,limit:0,
      fields:['anchorX','anchorY','motionPxPerSecond','absoluteFocusErrorMeters','depthMeters'],
      test:{field:'absoluteFocusErrorMeters',op:'lt',value:.000001}})
    assert.equal(scan.committed,shot==='rail'?192:144)
    assert.equal(scan.summary.absoluteFocusErrorMeters.samples,scan.committed)
    assert.deepEqual(scan.matches.ranges,shot==='rail'?[[144,336]]:[[364,480]])
    return scan
  })
  const receipt=read(dir,'frames/000364.json')
  const subject=receipt.sample.views[0].subjects.find(s=>s.id==='oak-rider')
  const paired={path:pose.path,artifact:pose.artifact,frames:pose.pairs,match:pose.match}
  return {plan:plan.id,build:manifest.build,revision:manifest.revision,manifest:plan.manifest,contact:plan.root+'/contact.png',
    checked:verified.checked,frames:576,bytes:verified.bytes,settings:manifest.settings,device:manifest.device,profile:manifest.profile,
    ticks:manifest.ticks,events:manifest.events,states:manifest.stateHash,take:manifest.take,shots:media.shots,audio:media.audio,
    focus:{frame:focus,subject:subject.entity,position:subject.position,focusErrorMeters:subject.focusErrorMeters,
      steps:focusSteps,path:rack.path,artifact:rack.artifact,tracking},
    changes:{rows:changes,path:changeSheet.path,artifact:changeSheet.artifact},
    headless,metrics,counters:countersByName,work:media.work,paired,passes:{path:passes.path,artifact:passes.artifact,levels},schedules,rows:media.rows}
}
export function deliveryCheck(project,dir,report){
  assert(report.verified&&report.decoded===576)
  assert.equal(report.width,3840)
  assert.equal(report.height,2160)
  assert.equal(report.sampleRate,48000)
  assert.equal(report.channels,2)
  assert.equal(report.seconds,24)
  assert(Math.abs(report.samples-1152000)<=2000)
  assert.equal(report.waveform.status,'compared')
  assert.equal(report.waveform.sampleRate,48000)
  assert(report.waveform.anchors.length>=3)
  assert(report.waveform.peakOffsetSamples<=2000)
  assert(report.waveform.minimumCorrelation>=.8)
  assert.equal(report.media.sha256,sha(project,report.path))
  assert.equal(path.dirname(path.join(project,report.path)),dir)
  return {format:report.format,video:report.video,audio:report.audio,adapter:report.adapter,decoded:report.decoded,seconds:report.seconds,
    sampleRate:report.sampleRate,samples:report.samples,driftSamples:report.samples-1152000,delayCompensation:report.delayCompensation,
    maxFrameErrorSeconds:report.maxFrameErrorSeconds,maxGridError8:report.maxGridError8,gridChecks:report.gridChecks,colors:report.colors,media:report.media,
    waveform:report.waveform,path:report.path}
}
