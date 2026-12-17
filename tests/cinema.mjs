// Public cinema APIs on a scripted game. CPU by default. Pass --browser for
// WebGPU, PCM, damage repair and an independently sampled frame. --webm and
// --mp4 also exercise a local encoder. See docs/cinema.md for the long proof.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {randomUUID,createHash} from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {buildReview} from './cinema-review.mjs'
import {comparePcmExtract} from './cinema-evidence.mjs'

const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..')
const engine=path.resolve(process.env.ENGINE_BIN||path.join(root,'target/release/engine'))
const project=path.resolve(process.env.CINEMA_PROJECT||path.join(root,'examples/periastron'))
const webm=process.argv.includes('--webm'), mp4=process.argv.includes('--mp4')
const preview=webm||mp4||process.argv.includes('--browser')
const uhd=process.argv.includes('--uhd-codec')
const id=randomUUID(), key='cinema/'+id
const digest=bytes=>createHash('sha256').update(bytes).digest('hex')
let counter=0
function invoke(argv,input,fail){
  const p=spawnSync(engine,argv,{cwd:root,input,encoding:'utf8',maxBuffer:24e6})
  if(p.error)throw p.error
  if(!p.stdout)throw Error(p.stderr)
  if(fail){
    assert.notEqual(p.status,0)
    assert.match(p.stdout,fail)
  }else if(p.status)throw Error(argv[0]+' '+p.stdout.slice(0,1500)+' '+p.stderr.slice(0,500))
  return p.stdout
}
const cli=(op,args,err)=>JSON.parse(invoke([op,'-'],JSON.stringify(args),err))
const {session,revision}=cli('session.open',{project,requestKey:key+'/open'})
const call=(op,args={},err)=>cli(op,{session,...args},err)
const write=(op,args={},err)=>call(op,{requestKey:key+'/'+(++counter),...args},err)
function wait(job){
  let r
  do{r=call('job.wait',{job:job.id,timeoutMs:30000})}while(['queued','running'].includes(r.state))
  assert.equal(r.state,'succeeded',JSON.stringify(r.error))
  return r
}
function mcp(source,hash,plan){
  const lines=[
    {id:1,method:'initialize',params:{protocolVersion:'2025-11-25',clientInfo:{name:'cinema-test',version:'1'},capabilities:{}}},
    {method:'notifications/initialized'},
    {id:2,method:'tools/list'},
    {id:3,method:'tools/call',params:{name:'sequence_sample',arguments:{...source,frames:[2,0,2],session}}}
  ]
  if(plan)lines.push({id:4,method:'tools/call',params:{name:'film_compare',arguments:{left:plan,right:plan,frame:1,session}}})
  if(plan)lines.push({id:5,method:'tools/call',params:{name:'film_metrics',arguments:{plan,session,limit:0}}})
  if(plan)lines.push({id:6,method:'tools/call',params:{name:'film_audio',arguments:{plan,session,view:'cues',cue:'chime',limit:1}}})
  const input=lines.map(row=>JSON.stringify({jsonrpc:'2.0',...row})).join('\n')+'\n'
  const responses=invoke(['mcp','--session',session,'--tools','sequence,film'],input).trim().split('\n').map(JSON.parse)
  const result=id=>responses.find(r=>r.id===id).result
  for(const op of ['film_preflight','film_audio','film_replay','film_metrics','film_schedule','film_diff','film_inspect','film_compare','film_preview','film_plan','film_render','film_encode','sequence_sample'])
    assert(result(2).tools.some(t=>t.name===op),'missing MCP tool '+op)
  const sample=result(3).structuredContent
  assert.equal(sample.stateHash,hash)
  assert.deepEqual(sample.rows[0],sample.rows[2])
  if(plan){
    assert(result(4).structuredContent.match)
    const event=result(6).structuredContent.rows[0]
    assert.deepEqual([event.frame,event.id,event.sample,event.inFrame],[2,'cue-0',4004,0])
    assert.equal(result(5).structuredContent.summary.lightChangeStops.samples,2)
  }
}
function cpu(build){
  const command=['--session',session,'script.run','examples/programs/cinema-check.psy',
    '--key',key+'/script','--input',JSON.stringify({build,preview})]
  const proof=JSON.parse(invoke(command,'')).result
  const {source,hash,check}=proof
  assert.deepEqual(check.cuts,[0,2])
  assert.equal(check.samples,8008)
  const sequence='proof-'+id.slice(0,8)
  const created=write('sequence.create',{base:revision,sequence,timeline:source.sequence})
  const edited=write('sequence.patch',{base:created.revision,sequence,shot:'travel',track:'camera.focalMm',
    interpolation:'cubic',keys:[{frame:2,value:30},{frame:4,value:42}]})
  const pinned={...source,revision:created.revision,sequence}
  assert.deepEqual(call('sequence.read',{sequence,revision:created.revision}).timeline,source.sequence)
  const rail=call('sequence.sample',{...pinned,revision:edited.revision,shot:'travel',subjects:['pilot','missing']})
  assert.deepEqual(rail.rows.map(r=>r.views[0].camera.focalMm),[30,36])
  assert.equal(rail.rows[0].views[0].subjects[1].status,'missing')
  assert.equal(rail.stateHash,hash)
  assert.equal(rail.take,check.take)
  const ramp=call('sequence.sample',{...source,frames:[1,0,1]})
  assert.deepEqual(ramp.rows[0],ramp.rows[2])
  const q=60*1001/24000
  const first=ramp.rows[1].views[0].camera,second=ramp.rows[0].views[0].camera
  assert.deepEqual([first.playbackRate,second.playbackRate],[.75,1.25])
  assert(Math.abs(first.takeTick-q*.3125)<1e-10)
  assert(Math.abs(second.takeTick-q*1.3125)<1e-10)
  assert(first.takeInterval[0]===0&&Math.abs(first.takeInterval[1]-q*.75)<1e-10)
  const invalid=structuredClone(source)
  invalid.sequence.shots[0].tracks.speed={keys:[{frame:0,value:1},{frame:2,value:-1}]}
  call('sequence.validate',invalid,/muteEvents/)
  const late=structuredClone(source)
  late.sequence.cues[0].offsetSamples=2002
  call('sequence.validate',late,/offsetSamples/)
  late.sequence.cues[0].offsetSamples=2001
  assert(call('sequence.validate',late).valid)
  invalid.sequence.shots[0].muteEvents=true
  const reverse=call('sequence.sample',{...invalid,frames:[0,1]})
  assert.equal(reverse.rows[0].views[0].camera.takeTick,reverse.rows[1].views[0].camera.takeTick)
  const hold=structuredClone(source)
  Object.assign(hold.sequence.shots[1],{speed:0,muteEvents:true})
  const held=call('sequence.sample',{...hold,frames:[2,3]})
  assert.equal(held.rows[0].views[0].camera.takeTick,held.rows[1].views[0].camera.takeTick)
  const blend=structuredClone(source)
  Object.assign(blend.sequence.shots[0],{range:[0,3]})
  Object.assign(blend.sequence.shots[1],{dissolve:1})
  const transition=call('sequence.sample',{...blend,frame:2})
  assert.deepEqual(transition.rows[0].views.map(v=>v.weight),[.5,.5])
  call('sequence.validate',{...hold,sequence:{...hold.sequence,fps:[25,0]}},/fps/)
  call('sequence.sample',{...source,frame:4},/inside/)
  call('sequence.sample',{...source,frame:2,range:[1,2]},/choose one/)
  call('sequence.sample',{...source,frame:1,width:320,height:182},/aspect/)
  write('film.plan',{...source,temporal:32,spatial:32},/256/)
  write('film.plan',{...source,frames:[0,2],outputs:['png','wav']},/contiguous/)
  return {...proof,pinned}
}
function gpu({preview,pinned,hash,check}){
  assert.deepEqual(preview.tiles.map(t=>t.frame),[3,1,2,3])
  assert.equal(preview.replay.compared,check.ticks+1)
  // Tracking must find the named binding even when cuts reorder the subject list.
  const tracking=call('film.metrics',{plan:preview.plan,subject:'pilot',frames:[3,1,2,3],
    test:{field:'absoluteFocusErrorMeters',op:'lt',value:.0001}})
  assert.equal(tracking.subject,'pilot')
  assert.deepEqual(tracking.rows.map(row=>row.tracking.entity),['flight','flight','flight','flight'])
  assert.deepEqual(tracking.rows.map(row=>row.tracking.shot),['travel','drift','travel','travel'])
  assert.deepEqual(tracking.rows[0],tracking.rows[3])
  assert.equal(tracking.rows[0].values.absoluteFocusErrorMeters,0)
  assert.equal(tracking.rows[0].passes,true)
  assert.equal(tracking.summary.anchorX.samples,3)
  assert(tracking.summary.visibleFraction.samples>=2)
  const subset=call('film.metrics',{plan:preview.plan,subject:'pilot',viewShot:'travel',frames:[1,2]})
  assert.equal(subset.rows[0].tracking.status,'inactiveShot')
  assert.equal(subset.rows[0].values.anchorX,null)
  assert.equal(subset.rows[1].tracking.entity,'flight')
  assert.equal(subset.summary.anchorX.missing,1)
  call('film.metrics',{plan:preview.plan,viewShot:'travel'},/viewShot/)
  call('film.metrics',{plan:preview.plan,subject:'pilot',viewShot:'elsewhere'},/viewShot/)
  call('film.metrics',{plan:preview.plan,fields:['anchorX']},/unknown metric/)
  const reduced=call('film.preflight',{plan:preview.plan,frames:[3,1,3],verify:true})
  assert(reduced.compatible&&!reduced.queueEligible&&reduced.preview)
  assert.equal(reduced.images.frames,2)
  assert.equal(reduced.images.committedFrames,2)
  assert.equal(reduced.images.maskSets.retained,2)
  assert.deepEqual(reduced.images.rows[0],reduced.images.rows[2])
  assert.equal(reduced.audio.required,false)
  call('film.preflight',{plan:preview.plan,limit:129},/128/)
  write('film.render',{plan:preview.plan},/preview/)
  call('film.audio',{plan:preview.plan},/no PCM master/)
  const passes=['direct','indirect','specular','emission','atmosphere','albedo','normal','depth','motion','objectId','materialId']
  const settings={...pinned,width:320,height:180,temporal:2,spatial:2,warmup:2,rays:24,preset:'review',passes}
  const input={...settings,outputs:['png','exr','wav'],graph:{id:'film-v1',stems:['effects']},requestKey:key+'/plan'}
  const planned=write('film.plan',input)
  assert.equal(planned.id,write('film.plan',input).id)
  assert.equal(planned.stateHash,hash)
  const plan=planned.id
  const folder=path.join(project,planned.root)
  const file=name=>path.join(folder,name)
  const sha=name=>digest(fs.readFileSync(file(name)))
  assert(!fs.existsSync(file('manifest.json')),'use a fresh private test session')
  call('film.audio',{plan},/verify the mix/)
  const waiting=call('film.metrics',{plan})
  assert.equal(waiting.committed,0)
  assert.deepEqual(waiting.uncommitted.ranges,[[0,4]])
  assert(waiting.rows.every(row=>row.status==='uncommitted'))
  const initial=call('film.replay',{plan,limit:0})
  assert(initial.matchesPlan&&!initial.valid&&initial.matchesLedger===null)
  assert.equal(initial.compared,0)
  assert.equal(initial.rows.length,0)
  const render=wait(write('film.render',{plan})).result
  assert.deepEqual([render.renderedFrames,render.renderedPasses,render.reusedFrames],[4,48,0])
  assert.equal(render.audio.master.samples,8008)
  assert.equal(render.audio.effects.samples,8008)
  assert(render.audio.master.maxDriftSamples<=1)
  assert.equal(fs.statSync(file('mix.wav')).size,44+4*8008)
  const {events}=JSON.parse(fs.readFileSync(file('mix.json')))
  // A linearly increasing playback rate has a quadratic time map.
  const first=events.filter(e=>e.tick===1)
  const outputFrame=Math.sqrt(1+4/(60*1001/24000))-1
  assert(first.length>0)
  assert(first.every(e=>e.sample===Math.floor(outputFrame*2002)))
  assert.equal(events.find(e=>e.id==='cue-0').sample,4004)
  assert.equal(events.find(e=>e.id==='cue-1').sample,4141)
  const pcm=call('film.audio',{plan,frames:[2,1,0,3,0]})
  assert.deepEqual(pcm.channels,['L','R'])
  assert.equal(pcm.origin,0)
  assert.equal(pcm.rate,48000)
  assert.equal(pcm.selection.pcm.samples,8008)
  assert.equal(pcm.selection.cues,events.length)
  assert.equal(pcm.sha256,sha('mix.wav'))
  assert.equal(pcm.selection.pcm.peak,render.audio.master.peak)
  assert(Math.abs(pcm.selection.pcm.rms-render.audio.master.rms)<1e-12)
  assert.deepEqual(pcm.rows[2],pcm.rows[4])
  assert.deepEqual(pcm.rows.map(row=>row.startSample),[4004,2002,0,6006,0])
  const stem=call('film.audio',{plan,stem:'effects',limit:0})
  assert.equal(stem.selection.pcm.peak,render.audio.effects.peak)
  assert.equal(stem.sha256,sha('stems/effects.wav'))
  assert.equal(stem.rows.length,0)
  assert.equal(stem.next,null)
  const cues=call('film.audio',{plan,view:'cues',limit:1})
  assert.equal(cues.next,1)
  assert.equal(cues.rows[0].sourceTick,1)
  assert.equal(cues.rows[0].sample,first[0].sample)
  assert.equal(cues.rows[0].sample,cues.rows[0].inFrame)
  const chime=JSON.parse(invoke(['--session',session,'script.run','examples/programs/cinema-cues.psy',
    '--key',key+'/cues','--input',JSON.stringify({plan,cue:'chime',shot:'travel',images:true})],'')).result
  assert.equal(chime.onset.id,'cue-0')
  assert.equal(chime.seconds,4004/48000)
  assert.equal(chime.pcm.samples,2002)
  assert.equal(chime.sha256,pcm.sha256)
  assert(fs.existsSync(path.join(project,chime.image.path)))
  call('film.audio',{plan,stem:'missing'},/unknown stem/)
  call('film.audio',{plan,view:'actors'},/frames or cues/)
  call('film.audio',{plan,offset:5},/offset outside/)
  // Damage one PCM channel value in this private fixture, then restore it.
  const audioFile=file('mix.wav'),wav=fs.readFileSync(audioFile)
  try{
    const changed=Buffer.from(wav)
    changed[48]^=1
    fs.writeFileSync(audioFile,changed)
    call('film.audio',{plan},/checksum mismatch/)
  }finally{fs.writeFileSync(audioFile,wav)}
  const manifest=JSON.parse(fs.readFileSync(file('manifest.json')))
  assert.equal(manifest.device.verifiedTicks,check.ticks+1)
  assert.equal(manifest.device.finalState,check.state)
  assert.equal(manifest.events,check.events)
  assert.equal(manifest.profile.readbackBytes,4*12*320*180*16+2*8008*8)
  assert(manifest.profile.browserBatches>=1)
  const headless=call('film.replay',{plan,limit:2})
  assert(headless.valid&&headless.matchesLedger&&headless.matchesPlan)
  assert.equal(headless.compared,check.ticks+1)
  assert.equal(headless.stateHash,hash)
  assert.equal(headless.events,check.events)
  assert.equal(headless.differences,0)
  assert.equal(headless.next,2)
  assert(headless.rows.every(r=>r.match&&r.digest===r.recorded))
  // A damaged state record must be distinguishable from a bad simulation.
  // Use only the UUID-scoped test plan and restore its exact original bytes.
  const states=file('states.json'),savedStates=fs.readFileSync(states)
  try{
    const edit=JSON.parse(savedStates)
    edit.digests[2]='0'.repeat(64)
    fs.writeFileSync(states,JSON.stringify(edit))
    const mismatch=call('film.replay',{plan,offset:2,limit:1})
    assert(!mismatch.valid&&mismatch.matchesPlan&&!mismatch.matchesLedger)
    assert.equal(mismatch.firstMismatch.tick,2)
    assert.equal(mismatch.rows[0].match,false)
    assert.equal(mismatch.differences,1)
  }finally{fs.writeFileSync(states,savedStates)}
  const cut='/sample/views/0/cut',absent='/sample/missing'
  const request={plan,frames:[3,1,2,1,0],fields:[cut,absent,'luminance','lightChangeStops','samples','imageBytes'],
    test:{field:cut,op:'eq',value:1},limit:3}
  const metrics=call('film.metrics',request)
  assert.deepEqual(metrics.rows.map(r=>r.frame),[3,1,2])
  assert.equal(metrics.mediaChecked,false)
  assert.equal(metrics.summary.samples.min.value,4)
  assert.equal(metrics.summary.samples.mean,4)
  assert.equal(metrics.summary.luminance.samples,4)
  assert.equal(metrics.summary.lightChangeStops.samples,2)
  assert.equal(metrics.summary[absent].missing,4)
  assert.equal(metrics.summary[absent].first,null)
  assert.equal(metrics.summary[cut].min.value,0)
  assert.deepEqual(metrics.matches.ranges,[[0,1],[2,3]])
  const last=call('film.metrics',{...request,offset:metrics.next})
  assert.deepEqual(last.rows.map(r=>r.frame),[1,0])
  assert.deepEqual(last.rows[0],metrics.rows[1])
  assert.equal(last.next,null)
  assert.equal(last.rows[1].values.lightChangeStops,null)
  assert(last.rows[0].values.lightChangeStops>=0)
  const sparse=call('film.metrics',{plan,stride:2,limit:0})
  assert.equal(sparse.summary.lightChangeStops.samples,0)
  assert.equal(sparse.rows.length,0)
  call('film.metrics',{plan,fields:['unknown']},/unknown metric/)
  call('film.metrics',{plan,test:{field:'samples',op:'other',value:1}},/use lt/)
  const monitor=JSON.parse(invoke(['--session',session,'script.run','examples/programs/cinema-monitor.psy',
    '--key',key+'/monitor','--input',JSON.stringify({plan,images:true,tileWidth:128,test:{op:'ge',value:0}})],'')).result
  assert.equal(monitor.metric.samples,2)
  assert.deepEqual(monitor.frames,[0,1,2,3])
  assert.deepEqual(monitor.matches.ranges,[[1,2],[3,4]])
  assert(fs.existsSync(path.join(project,monitor.sheet.path)))
  const shutter=call('film.schedule',{plan,frame:2,limit:2})
  assert.equal(shutter.total,4)
  assert.equal(shutter.next,2)
  assert.equal(shutter.matchesReceipt,true)
  assert.equal(shutter.rows[0].shot,'travel')
  assert.equal(shutter.rows[0].reset,true)
  assert.equal(shutter.rows[1].reset,false)
  const end=call('film.schedule',{plan,frame:2,offset:shutter.next})
  assert.equal(end.schedule,shutter.schedule)
  assert.equal(end.next,null)
  assert.equal([...shutter.rows,...end.rows].reduce((n,s)=>n+s.weight,0),1)
  const motion=call('film.schedule',{plan,frame:2,channel:'motion'})
  assert.equal(motion.previous,null)
  assert(motion.matchesReceipt)
  const original=call('sequence.read',{sequence:pinned.sequence,revision:pinned.revision}).timeline
  const variant=structuredClone(original)
  variant.shots[1].tracks.aperture=5.6
  const replacement=write('film.plan',{...input,requestKey:key+'/alt',sequence:variant})
  const delta=call('film.diff',{left:plan,right:replacement.id})
  assert.deepEqual(delta.channels.beauty.ranges,[[2,4]])
  assert(!delta.mix.replace&&delta.replaceMovie)
  const audio=structuredClone(original)
  audio.cues[0].gain=.23
  const louder=write('film.plan',{...input,requestKey:key+'/music',sequence:audio})
  const soundDiff=call('film.diff',{left:plan,right:louder.id})
  assert(soundDiff.mix.replace&&soundDiff.replaceMovie)
  assert.equal(soundDiff.frames.count,0)
  const pose=call('film.compare',{left:preview.plan,right:plan,mode:'pose',frames:[1,2,3],sheet:true,tileWidth:240})
  assert.equal(pose.pairs.length,3)
  assert(pose.match,JSON.stringify(pose.rows))
  const inspection=call('film.inspect',{plan,frames:[1,2],tileWidth:144})
  assert.deepEqual(inspection.channels,['png','beauty',...passes])
  assert(fs.existsSync(path.join(project,inspection.path)))
  for(const {channels:c,frame} of inspection.rows){
    assert.equal(c.beauty.channels.A.min,1)
    assert.equal(c.beauty.channels.A.max,1)
    assert.equal(c.depth.channels.Z.type,'float')
    assert.equal(c.normal.channels.Y.type,'half')
    assert.equal(c.objectId.channels.ID.type,'uint')
    assert(c.objectId.distinctIds>1)
    if(frame===2)assert.equal(c.motion.channels.X.nonzero+c.motion.channels.Y.nonzero,0)
  }
  const intact=()=>['frames/000000.json','mix.json','mix.wav','stems/effects.wav','states.json'].map(sha)
  const earlier=intact()
  const verifyBoth=()=>{
    const previous=process.env.ENGINE_CINEMA_VERIFY_THREADS
    try{
      const reports=[1,4].map(threads=>{
        process.env.ENGINE_CINEMA_VERIFY_THREADS=String(threads)
        const {verificationWorkers,...result}=call('film.verify',{plan})
        assert.equal(verificationWorkers,threads)
        return result
      })
      assert.deepEqual(reports[0],reports[1])
      return reports[1]
    }finally{
      if(previous===undefined)delete process.env.ENGINE_CINEMA_VERIFY_THREADS
      else process.env.ENGINE_CINEMA_VERIFY_THREADS=previous
    }
  }
  // The UUID in this private timeline makes the plan exclusive to this test.
  // Temporarily withhold one pass. Always restore it if the worker fails.
  const missing='passes/indirect/000001.exr', old=file(missing)+'.withheld'
  const before=sha(missing)
  fs.renameSync(file(missing),old)
  try{
    const broken=verifyBoth()
    assert(!broken.valid&&broken.frames===3)
    assert.equal(broken.issues[0].path,missing)
    const repair=wait(write('film.resume',{plan})).result
    assert.deepEqual([repair.reusedFrames,repair.renderedFrames,repair.renderedPasses],[3,1,1])
    assert.equal(repair.reusedAudio,true)
    assert.deepEqual(intact(),earlier)
  }finally{
    if(!fs.existsSync(file(missing)))fs.renameSync(old,file(missing))
    else if(sha(missing)===before)fs.unlinkSync(old)
  }
  const isolate=write('film.plan',{...settings,frame:2,outputs:['png','exr','wav'],tileSize:17})
  wait(write('film.render',{plan:isolate.id}))
  const extract=call('film.audio',{plan:isolate.id,view:'cues'})
  assert.equal(extract.origin,4004)
  assert.equal(extract.samples,2002)
  assert.equal(extract.preRollCues,events.filter(e=>e.sample<4004).length)
  assert(extract.preRollCues>0)
  assert.deepEqual([extract.rows[0].frame,extract.rows[0].sample,extract.rows[0].fileSample],[2,4004,0])
  const echo=extract.rows.find(e=>e.id==='cue-1')
  assert.deepEqual([echo.frame,echo.sample,echo.inFrame,echo.fileSample,echo.caption],[2,4141,137,137,'Echo'])
  const pcmAgreement=comparePcmExtract({project,call,plan:planned,isolated:isolate,frame:2})
  const compare=call('film.compare',{left:plan,right:isolate.id,decode:true,frame:2,sheet:true,tileWidth:240})
  assert.equal(compare.sameReportedDevice,true)
  assert(compare.pairs[0].differenceRect&&fs.existsSync(path.join(project,compare.path)))
  assert(compare.match,JSON.stringify(compare.rows).slice(0,2800))
  const formats=[]
  for(const format of [...(webm?['webm']:[]),...(mp4?['mp4']:[])]){
    const video=write('film.encode',{plan,format})
    assert(video.verified&&video.decoded===4)
    if(video.adapter==='webcodecs'){
      assert.equal(video.pngFrames,4)
      assert.equal(video.pngBytes,[0,1,2,3].reduce((bytes,i)=>bytes+fs.statSync(file('png/'+String(i).padStart(6,'0')+'.png')).size,0))
      assert.deepEqual(video.gridChecks.map(g=>g.frame),[0,1,2,3])
      assert(video.maxGridError8<12)
    }
    assert(Math.abs(video.samples-8008)<=2002)
    assert.equal(video.downsampled,false)
    const reduced=write('film.encode',{plan,format,width:160,height:90})
    assert.equal(reduced.downsampled,true)
    assert.deepEqual(reduced.sourceSize,[320,180])
    assert.equal(reduced.decoded,4)
    assert.equal(reduced.samples,video.samples)
    assert.equal(reduced.path,video.path.replace('delivery.','delivery-160x90.'))
    assert.equal(sha('delivery.'+format),video.media.sha256)
    assert.equal(video.waveform.sampleRate,48000)
    assert.equal(video.waveform.status,'compared')
    assert(video.waveform.anchors.length>0)
    assert(video.waveform.peakOffsetSamples<=video.waveform.toleranceSamples)
    formats.push({format,adapter:video.adapter,samples:video.samples,decoded:video.decoded,path:video.path,
      waveform:video.waveform,maxFrameErrorSeconds:video.maxFrameErrorSeconds,gridChecks:video.gridChecks,colors:video.colors,smaller:reduced.path})
  }
  write('film.encode',{plan,format:'mp4',width:320,height:160},/aspect/)
  write('film.encode',{plan,format:'mp4',width:640,height:360},/upscaling/)
  const previous=process.env.ENGINE_FFPROBE
  try{
    process.env.ENGINE_FFPROBE=file('absent-ffprobe')
    write('film.encode',{plan,format:'mp4',adapter:'ffmpeg'},/unavailable/)
  }finally{
    if(previous===undefined)delete process.env.ENGINE_FFPROBE
    else process.env.ENGINE_FFPROBE=previous
  }
  const valid=verifyBoth()
  assert(valid.valid&&valid.frames===4&&valid.expectedSamples===8008)
  return {plan,verified:valid.checked,samples:valid.expectedSamples,frames:valid.frames,profile:render.profile,
    headless,monitor,pcm,chime,extract,pcmAgreement,channels:inspection.artifact,sheet:inspection.path,isolated:isolate.id,match:compare.match,formats}
}

// Exercise hardware resolution and a small web copy without the cost of
// a long master. This uses four distinct frames from the same sealed game.
function codecProof({pinned,check}){
  const {id:plan}=write('film.plan',{...pinned,preset:'review',width:3840,height:2160,
    temporal:1,spatial:1,warmup:1,rays:16,outputs:['png','wav']})
  const result=wait(write('film.render',{plan})).result
  assert(result.complete&&result.renderedFrames===4)
  const verified=call('film.verify',{plan})
  assert(verified.valid&&verified.frames===4&&verified.expectedSamples===check.samples)
  const full=write('film.encode',{plan,format:'mp4'})
  const copy=write('film.encode',{plan,format:'webm',width:1280,height:720})
  assert.deepEqual([full.width,full.height,full.downsampled],[3840,2160,false])
  assert.deepEqual([copy.width,copy.height,copy.downsampled],[1280,720,true])
  for(const movie of [full,copy]){
    assert(movie.verified)
    assert.equal(movie.decoded,4)
    assert.equal(movie.samples,check.samples)
    assert.deepEqual(movie.sourceSize,[3840,2160])
    assert.equal(movie.waveform.status,'compared')
    assert.equal(movie.waveform.peakOffsetSamples,0)
  }
  return {plan,full,copy}
}

try{
  let build=process.env.CINEMA_BUILD
  if(!build)build=wait(write('build.create')).build
  const proof=cpu(build)
  const film=preview?gpu(proof):null
  const codec=uhd?codecProof(proof):null
  mcp(proof.pinned,proof.hash,film?.plan)
  const report={build,revision,source:proof.pinned,hash:proof.hash,check:proof.check,preview:proof.preview,film,codec}
  if(film||codec){
    report.page=buildReview({project,plan:(film||codec).plan})
    assert.equal(report.page.frames,4)
    assert.equal(report.page.sheets,1)
  }
  if(process.env.CINEMA_REPORT)fs.writeFileSync(process.env.CINEMA_REPORT,JSON.stringify(report,null,2))
  console.log(JSON.stringify(report))
}finally{write('session.close')}
