// A real interrupted WebGPU queue on a fresh UUID-scoped Periastron plan.
// SHA and timestamp checks distinguish recovery from a coincidentally identical rerender.
// Optional --archive checks selected frames of Under the Arch without changing its media.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {createHash,randomUUID} from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {setTimeout as pause} from 'node:timers/promises'

const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..')
const engine=path.resolve(process.env.ENGINE_BIN||path.join(root,'target/release/engine'))
const project=path.resolve(process.env.CINEMA_PROJECT||path.join(root,'examples/periastron'))
const key='cinema/recovery/'+randomUUID()
const hash=bytes=>createHash('sha256').update(bytes).digest('hex')
const digest=file=>hash(fs.readFileSync(file))
const stamp=file=>({sha256:digest(file),mtimeNs:String(fs.statSync(file,{bigint:true}).mtimeNs)})
function invoke(argv,input='',environment={}){
  const r=spawnSync(engine,argv,{cwd:root,input,encoding:'utf8',maxBuffer:16e6,env:{...process.env,...environment}})
  if(r.error)throw r.error
  if(r.status)throw Error(argv[0]+' '+r.stdout.slice(0,1000)+' '+r.stderr.slice(0,500))
  return r.stdout
}
const cli=(cmd,args,options)=>JSON.parse(invoke([cmd,'-'],JSON.stringify(args),options))
let n=0
function open(project){
  const {session}=cli('session.open',{project,requestKey:key+'/'+(++n)})
  const call=(cmd,args={},options)=>cli(cmd,{session,...args},options)
  const write=(cmd,args={},options)=>call(cmd,{requestKey:key+'/'+(++n),...args},options)
  return {session,call,write,close:()=>write('session.close')}
}
function mcp(session,plan){
  const requests=[
    {id:1,method:'initialize',params:{protocolVersion:'2025-11-25',clientInfo:{name:'queue-test',version:'1'},capabilities:{}}},
    {method:'notifications/initialized'},
    {id:2,method:'tools/list'},
    {id:3,method:'tools/call',params:{name:'film_preflight',arguments:{session,plan,frames:[1,0,1],verify:true}}}
  ]
  const input=requests.map(v=>JSON.stringify({jsonrpc:'2.0',...v})).join('\n')+'\n'
  const rows=invoke(['mcp','--session',session,'--tools','film'],input).trim().split('\n').map(JSON.parse)
  assert(rows.find(r=>r.id===2).result.tools.some(t=>t.name==='film_preflight'))
  const report=rows.find(r=>r.id===3).result
  assert(!report.isError,JSON.stringify(report.content).slice(0,1000))
  return report.structuredContent
}
function wait(call,job){
  let s
  do{s=call('job.wait',{job:job.id,timeoutMs:30000})}while(['running','queued'].includes(s.state))
  assert.equal(s.state,'succeeded',JSON.stringify(s.error))
  return s
}

async function verifyRecovery(){
  const {session,call,write,close}=open(project)
  let running=null
  try{
    const build=process.env.CINEMA_BUILD||wait(call,write('build.create')).build
    const input=JSON.stringify({build,preview:false})
    const {source,check,hash:states}=JSON.parse(invoke(['--session',session,'script.run',
      'examples/programs/cinema-check.psy','--key',key+'/create','--input',input])).result
    assert.equal(check.samples,8008)
    source.sequence.title='Recovered lights '+randomUUID()
    const settings={...source,width:320,height:180,preset:'review',temporal:2,spatial:2,
      warmup:1,rays:16,shadows:2048,passes:['direct','indirect','specular'],outputs:['png','exr','wav']}
    const planned=write('film.plan',settings)
    const plan=planned.id, file=name=>path.join(project,planned.root,name)
    const pinned=JSON.parse(fs.readFileSync(file('plan.json')))
    const scan=(options,env)=>call('film.preflight',{plan,...options},env)
    const before=scan({probe:true,limit:1})
    assert.deepEqual(before.blockers,[])
    assert(before.compatible&&before.queueEligible&&before.dependencies.rightsEligible)
    assert.equal(before.dependencies.rightsRevision,planned.buildRevision)
    assert.deepEqual(before.queue,{planBusy:false,atCapacity:false})
    assert.equal(before.probe.state,'attested')
    assert.equal(before.device.verifiedTicks,check.ticks+1)
    assert.equal(before.device.width,320)
    assert.equal(before.images.passesToRender,16)
    assert.equal(before.images.next,1)
    assert.equal(before.images.firstIncompleteFrame,0)
    assert(!before.audio.filesVerified&&!before.hasManifest)
    assert(!fs.existsSync(file('manifest.json'))&&!fs.existsSync(file('states.json')))
    assert.equal(before.dependencies.authoritativeStates,check.ticks+1)
    assert.equal(before.audio.samples,8008)
    assert.equal(planned.stateHash,states)
    const interrupted=write('film.render',{plan},{ENGINE_CINEMA_DELAY_MS:'210'})
    running=interrupted.id
    const busy=scan({limit:0})
    assert(busy.compatible&&!busy.queueEligible&&busy.queue.planBusy)
    let progress
    const elapsed=Date.now(),changes=[]
    for(;;){
      const j=call('job.status',{job:running})
      if(!['running','queued'].includes(j.state))throw Error('queue finished before interrupt '+JSON.stringify(j.error||j.state))
      const p=j.progress
      if(p?.phase){
        const phase=[p.phase,p.frame,p.pass,p.passesProcessed].join('/')
        if(phase!==changes.at(-1))changes.push(phase)
        if(p.phase==='render'&&p.frame===0&&p.pass==='indirect'){progress=p;break}
        if(p.completed>0)throw Error('first pass interrupt missed '+JSON.stringify(changes))
      }
      assert(Date.now()-elapsed<90000,'pass timeout '+JSON.stringify(changes))
      await pause(22)
    }
    const cancelled=write('job.cancel',{job:running})
    assert.equal(cancelled.state,'cancelled')
    running=null
    assert.deepEqual([progress.passIndex,progress.passesProcessed,progress.renderedPasses,progress.totalPasses],[2,2,2,16])
    assert.equal(progress.completed,0)
    assert.equal(progress.framePassesProcessed,2)
    assert.equal(progress.samples,4)
    assert(fs.existsSync(file('pending/000000.json')))
    assert(!fs.existsSync(file('frames/000000.json')))
    assert.equal(call('film.metrics',{plan}).committed,0)
    const paused=mcp(session,plan)
    assert(paused.audio.filesVerified&&paused.audio.matchedInputs)
    assert(paused.images.schedulesChecked)
    assert(!paused.hasManifest)
    const images=paused.images
    assert.deepEqual([images.frames,images.selectionCount,images.checkpointFrames,images.committedFrames],[2,3,1,0])
    assert.deepEqual([images.stagedPasses,images.passesToRender],[2,6])
    assert.deepEqual(images.rows[0],images.rows[2])
    assert.deepEqual(images.rows[1].staged,['beauty','direct'])
    const preserved=['png/000000.png','exr/000000.exr','mix.wav']
    const originals=preserved.map(name=>stamp(file(name)))
    // Only this test's private plan. The same byte count fools a fast inventory,
    // but a full scan and the real resume must discard and regenerate this pass.
    const changed=file('passes/direct/000000.exr')
    const original=fs.readFileSync(changed),damaged=Buffer.from(original)
    damaged[damaged.length-2]^=4
    let resumed,detail,script
    try{
      fs.writeFileSync(changed,damaged)
      assert.equal(scan({frame:0}).images.stagedPasses,2)
      const scanBad=scan({frames:[0,2,0],offset:2,limit:1,verify:true})
      detail=scanBad.images
      assert.equal(detail.stagedPasses,1)
      assert.equal(detail.passes.direct.invalid,1)
      assert.equal(detail.passesToRender,7)
      assert.deepEqual(detail.rows[0].invalid,['direct'])
      assert.equal(detail.next,null)
      assert.equal(call('job.status',{job:interrupted.id}).state,'cancelled')
      const decision=`
        const plan=ctx.input.plan
        const ready=await call("film.preflight",{plan,verify:true,limit:0})
        if(!ready.queueEligible || !ready.images.schedulesChecked) throw new Error("dependencies changed")
        if(ready.images.stagedPasses!==1 || ready.images.passesToRender!==15) throw new Error("unexpected pass inventory")
        return await call("film.resume",{plan,requestKey:ctx.task+"/go"})
      `
      script=JSON.parse(invoke(['--session',session,'script.run','-','--key',key+'/repair',
        '--input',JSON.stringify({plan})],decision,{ENGINE_CINEMA_DELAY_MS:'0'}))
      const next=script.result
      running=next.id
      assert.equal(script.calls,2)
      resumed=wait(call,next)
      running=null
      assert.notEqual(digest(changed),hash(damaged))
    }finally{
      if(fs.existsSync(changed)&&digest(changed)===hash(damaged))fs.writeFileSync(changed,original)
    }
    const r=resumed.result
    assert.deepEqual([r.recoveredFrames,r.recoveredPasses,r.reusedPasses,r.renderedPasses],[1,1,1,15])
    assert.deepEqual([r.reusedFrames,r.renderedFrames,r.passesProcessed,r.totalPasses],[0,4,16,16])
    assert.equal(r.reusedAudio,true)
    assert(!fs.existsSync(file('pending/000000.json')))
    assert(fs.existsSync(file('frames/000000.json')))
    assert.deepEqual(preserved.map(name=>stamp(file(name))),originals)
    const verified=call('film.verify',{plan})
    assert(verified.valid)
    assert.equal(verified.frames,4)
    const recovered=scan({verify:true,limit:0})
    assert(recovered.hasManifest&&recovered.audio.matchedInputs)
    assert.equal(recovered.images.committedFrames,4)
    assert.equal(recovered.images.firstIncompleteFrame,null)
    assert.equal(recovered.images.checkpointFrames,0)
    assert.equal(recovered.images.passesToRender,0)
    assert.equal(recovered.images.rows.length,0)
    assert.equal(call('film.metrics',{plan}).committed,4)
    // Pixel agreement has an explicit tolerance even on the same GPU.
    // Independently sample this same frame with a different stripe height.
    const still=write('film.plan',{...settings,frame:0,tileSize:23,passes:['direct'],outputs:['png','exr']})
    const single=write('film.render',{plan:still.plan})
    running=single.id
    wait(call,single)
    running=null
    const pair=call('film.compare',{left:plan,right:still.plan,frame:0,decode:true})
    assert(pair.match&&pair.sameReportedDevice&&pair.sameRenderer&&pair.sameLightingBudget)
    assert(pair.rows[0].samePoseAndTime&&pair.rows[0].channels.direct.sameSchedule)
    const independent={plan:still.id,match:pair.match,sameDevice:pair.sameReportedDevice,
      channels:pair.rows[0].channels}
    // Point only the inspecting process at a deliberately different renderer.
    // It should identify the changed dependency and skip device start entirely.
    const app=path.join(project,'.engine','builds',build,'app-'+build)
    const runtime=pinned.renderer.source==='embedded'?app:path.resolve(process.env.ENGINE_CINEMA_CLIENT||path.join(root,'target/client'))
    const dir=fs.mkdtempSync(path.join(os.tmpdir(),'cinema-probe-'))
    const manifest=stamp(file('manifest.json'))
    let mismatch,failed
    try{
      for(const name of ['player.js','player_bg.wasm'])fs.copyFileSync(path.join(runtime,name),path.join(dir,name))
      fs.appendFileSync(path.join(dir,'player.js'),'\n// Different runtime under inspection\n')
      const report=scan({probe:true,limit:0},{ENGINE_CINEMA_CLIENT:dir})
      mismatch=report.dependencies.runtime
      assert(!report.queueEligible&&!report.compatible)
      assert.deepEqual(report.blockers,['runtimeChanged'])
      assert.equal(report.probe.state,'skipped')
      assert.deepEqual(mismatch.changedFiles.map(r=>r.file),['player.js'])
      assert.equal(report.images.committedFrames,4)
      // A race between preflight and submission still fails in the real
      // worker. Its final progress survives the failed job's error envelope.
      const invalid=write('film.resume',{plan},{ENGINE_CINEMA_CLIENT:dir})
      running=invalid.id
      let job
      do{job=call('job.wait',{job:running,timeoutMs:30000})}while(['running','queued'].includes(job.state))
      assert.equal(job.state,'failed')
      running=null
      assert.equal(job.error.module,'film')
      assert.equal(job.error.lastProgress.phase,'validate')
      assert.equal(job.error.lastProgress.plan,plan)
      failed={state:job.state,module:job.error.module,lastProgress:job.error.lastProgress}
      assert.deepEqual(stamp(file('manifest.json')),manifest)
    }finally{fs.rmSync(dir,{recursive:true})}
    const kept=Object.fromEntries(preserved.map((name,i)=>[name,originals[i].sha256]))
    const repair=Object.fromEntries(['recoveredFrames','recoveredPasses','reusedPasses','renderedPasses','reusedFrames',
      'renderedFrames','reusedAudio','passesProcessed','totalPasses'].map(k=>[k,r[k]]))
    return {project:path.relative(root,project),build,plan,states,
      renderer:pinned.renderer,attestation:{ticks:before.device.verifiedTicks,width:before.device.width,height:before.device.height,
        state:before.probe.state,finalState:before.device.finalState},
      preflight:{compatible:before.compatible,queueEligible:before.queueEligible,totalPasses:before.images.totalPasses},
      interrupted:{queue:busy.queue,state:cancelled.state,progress,phases:changes,checkpoint:images.rows[1],audioSamples:paused.audio.samples},
      sameLengthDamage:{quickScanStaged:2,sha256Scan:detail.rows[0],sameFileHashAfterRepair:digest(changed)===hash(original)},independent,
      resume:repair,psychoscriptCalls:script.calls,retainedWithoutRewriting:kept,verification:{frames:verified.frames,valid:verified.valid,
        manifest:manifest.sha256,passesToRender:recovered.images.passesToRender},mismatch,failed}
  }finally{
    try{if(running)write('job.cancel',{job:running})}finally{close()}
  }
}

function verifyArchive(){
  const {plan}=JSON.parse(fs.readFileSync(path.join(root,'tests/records/g11.json')))
  const folder=path.join(root,'examples/four-banners')
  const manifest=path.join(folder,'.engine/films',plan,'manifest.json')
  const initial=stamp(manifest)
  const {call,close}=open(folder)
  try{
    const report=call('film.preflight',{plan,frames:[364,143,364],verify:true})
    assert.deepEqual(stamp(manifest),initial)
    assert(report.dependencies.build.verified)
    assert(report.dependencies.takeMatches&&report.audio.filesVerified)
    assert.equal(report.dependencies.authoritativeStates,1441)
    assert.equal(report.images.committedFrames,2)
    assert.equal(report.images.passesToRender,0)
    assert.deepEqual(report.images.rows[0],report.images.rows[2])
    assert(!report.queueEligible&&report.blockers.includes('runtimeChanged'))
    return {plan,build:report.build,manifest:initial.sha256,queueEligible:report.queueEligible,
      blockers:report.blockers,changedFiles:report.dependencies.runtime.changedFiles.map(r=>r.file),
      ticks:report.dependencies.authoritativeStates,images:report.images,audio:report.audio}
  }finally{close()}
}

const host=digest(engine)
const archive=process.argv.includes('--archive')?verifyArchive():undefined
const result=await verifyRecovery()
const report={host,...result,archive}
if(process.env.CINEMA_RECOVERY_REPORT)fs.writeFileSync(process.env.CINEMA_RECOVERY_REPORT,JSON.stringify(report,null,2)+'\n')
console.log(JSON.stringify({plan:result.plan,repair:result.resume,archive:archive?.blockers,verified:result.verification}))

