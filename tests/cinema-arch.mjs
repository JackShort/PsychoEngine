// End-to-end acceptance workflow for the existing Four Banners reference.
// Default is CPU planning only. --preview draws all required review frames.
// --master additionally writes the complete 24-second UHD image sequences,
// interrupts and resumes a new private plan, then tests local movie delivery.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {setTimeout as wait} from 'node:timers/promises'
import {reviewCheck} from './cinema-check.mjs'
import {mcpProof} from './cinema-mcp.mjs'
import {buildReview} from './cinema-review.mjs'
import {checkpoint,comparePcmExtract,deliveryCheck,focus,indirect,isolatedFrames,isolationCheck,masterReview,repaired} from './cinema-evidence.mjs'

const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..')
const engine=path.resolve(process.env.ENGINE_BIN||path.join(root,'target/release/engine'))
const project=path.resolve(process.env.CINEMA_PROJECT||path.join(root,'examples/four-banners'))
const master=process.argv.includes('--master'), preview=master||process.argv.includes('--preview')
const format=process.argv.includes('--webm')||process.platform!=='darwin'&&!process.argv.includes('--mp4')?'webm':'mp4'
const token=randomUUID(), key='cinema/arch/'+token
const output=path.join(root,'target','cinema-arch',token)
fs.mkdirSync(output,{recursive:true,mode:0o700})
const save=(name,value)=>fs.writeFileSync(path.join(output,name+'.json'),JSON.stringify(value,null,2),{mode:0o600})
const log=(...args)=>console.log(new Date().toISOString(),...args)
const report={project,mode:master?'master':preview?'preview':'cpu',output}
const publish=()=>{
  save('report',report)
  if(process.env.CINEMA_REPORT)fs.writeFileSync(process.env.CINEMA_REPORT,JSON.stringify(report,null,2))
}
const host={...process.env,ENGINE_CINEMA_DELAY_MS:'0'}
function invoke(argv,input,options={}){
  const p=spawnSync(engine,argv,{cwd:root,input,encoding:'utf8',env:{...host,...options.env},maxBuffer:16e6})
  if(p.error)throw p.error
  if(options.fail){
    assert.notEqual(p.status,0)
    assert.match(p.stdout,options.fail)
  }else if(p.status)throw Error(argv[0]+' '+p.stdout.slice(0,1600)+' '+p.stderr.slice(0,700))
  return JSON.parse(p.stdout)
}
const {session}=invoke(['session.open','-'],JSON.stringify({project,revision:process.env.CINEMA_REVISION,requestKey:key+'/open'}))
const call=(name,args={},options)=>invoke([name,'-'],JSON.stringify({session,...args}),options)
const write=(name,args,suffix,options)=>call(name,{...args,requestKey:key+'/'+suffix},options)
function psych(name,input){
  const value=invoke(['--session',session,'script.run','examples/programs/cinema-'+name+'.psy',
    '--key',key+'/script/'+name,'--input',JSON.stringify(input)],'').result
  save(name,value)
  return value
}
function finish(job,stopAt){
  let last=-1
  for(;;){
    const timeoutMs=stopAt&&last>=stopAt-8?500:15000
    const state=call('job.wait',{job:job.id,timeoutMs})
    const completed=state.progress?.completed??0
    if(completed>last){
      log(job.id,state.state,completed,state.progress?.total)
      last=completed
    }
    if(stopAt&&completed>=stopAt){
      assert.equal(completed,stopAt,'worker passed requested checkpoint')
      const result=write('job.cancel',{job:job.id},'cut')
      assert.equal(result.state,'cancelled')
      return result
    }
    if(['queued','running'].includes(state.state))continue
    if(state.state!=='succeeded')throw Error('Job '+job.id+' '+JSON.stringify(state.error||state.state))
    return state
  }
}
async function render(arch,sheet,plan,job){
  assert.equal(plan.take,arch.valid.take)
  assert.equal(plan.stateHash,sheet.stateHash)
  const dir=path.join(project,plan.root)
  const original=path.join(dir,indirect)
  const stored=path.join(output,'withheld-000144.exr')
  report.job=job.id
  publish()
  finish(job,352)
  await wait(4000)
  const prior=checkpoint(dir)
  save('prior',prior)
  assert(!fs.existsSync(stored))
  fs.renameSync(original,stored)
  let done
  try{
    const broken=call('film.verify',{plan:plan.id})
    save('withheld',broken)
    assert(!broken.valid)
    assert.equal(broken.frames,351)
    assert.equal(broken.issues[0].path,indirect)
    const resume=write('film.resume',{plan:plan.id},'resume')
    report.resume=resume.id
    publish()
    done=finish(resume).result
    save('resumed',done)
    report.repair=repaired(dir,prior,done)
    publish()
  }finally{
    if(!fs.existsSync(original))fs.renameSync(stored,original)
  }
  const verified=call('film.verify',{plan:plan.id})
  save('verified',verified)
  report.mcp=mcpProof({engine,session,arch,sheet,plan,job,cwd:root})
  const proof=masterReview({project,call,arch,sheet,plan,verified})
  save('telemetry',proof.rows)
  delete proof.rows
  report.master=proof
  report.comparisons=[]
  publish()
  for(const frame of isolatedFrames){
    const other=write('film.plan',{...arch.source,preset:'master',frame,tileSize:53,
      outputs:frame===focus?['png','exr','wav']:['png','exr'],passes:['direct','indirect']},'isolate/'+frame)
    finish(write('film.render',{plan:other.id},'isolate/'+frame+'/go',{env:{ENGINE_CINEMA_DELAY_MS:'17'}}))
    if(frame===focus)report.seekAudio=comparePcmExtract({project,call,plan,isolated:other,frame})
    report.comparisons.push(isolationCheck({project,call,plan,frame,isolated:other}))
    publish()
  }
  const movie=write('film.encode',{plan:plan.id,format},'encode')
  save('movie',movie)
  report.delivery=deliveryCheck(project,dir,movie)
  const absent=write('film.encode',{plan:plan.id,format,adapter:'ffmpeg'},'absent',{
    env:{ENGINE_FFPROBE:path.join(output,'unavailable-ffprobe')},fail:/unavailable/})
  const reopened=call('film.inspect',{plan:plan.id,frame:364})
  const after=call('film.verify',{plan:plan.id})
  assert(after.valid&&after.frames===576&&after.expectedSamples===1152000)
  report.missingEncoder={message:absent.message,verified:after.valid,reopened:reopened.path}
  report.page=buildReview({project,plan:plan.id,proof:report,output:path.join(output,'index.html')})
  publish()
}
let ok=false
try{
  log('local evidence',output)
  const build=process.env.CINEMA_BUILD||finish(write('build.create',{},'build')).build
  const arch=psych('arch',{build,sequence:'arch-'+token.slice(0,8),take:'oak-'+token.slice(0,8)})
  report.arch=arch
  let sheet
  if(preview){
    sheet=report.sheet=psych('sheet',{source:arch.source})
    report.previewPage=buildReview({project,plan:sheet.plan,output:path.join(output,'preview.html')})
  }
  const review=psych('review',{source:arch.source,renderRail:preview,masks:preview})
  report.review=preview?reviewCheck({call,project,arch,sheet,review}):review
  publish()
  const {plan,job}=psych('render',{source:arch.source,queue:master})
  assert.deepEqual([plan.frames,plan.width,plan.height,plan.spatial,plan.temporal],[576,3840,2160,4,8])
  report.plan=plan
  publish()
  if(master)await render(arch,sheet,plan,job)
  ok=true
  log('completed',report.mode,plan.id)
}finally{
  if(ok||!master)write('session.close',{},'close')
  else log('Use job.status and film.resume for the interrupted local plan',report.plan?.id)
}
