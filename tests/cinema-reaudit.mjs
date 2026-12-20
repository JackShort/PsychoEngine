// Re-open an existing Under the Arch record with the current public API.
// No render, repair or encoder job is submitted. --full rehashes every frame.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {createHash,randomUUID} from 'node:crypto'
import {spawnSync} from 'node:child_process'
import {reviewCheck} from './cinema-check.mjs'

const root=fileURLToPath(new URL('../',import.meta.url))
const engine=path.resolve(process.env.ENGINE_BIN||path.join(root,'target/release/engine'))
const load=name=>JSON.parse(fs.readFileSync(path.join(root,'tests/records',name+'.json')))
const archive=load('g11')
const {arch,sheet,review,additionalJobs}=load('g11-camera')
const project=path.resolve(process.env.CINEMA_PROJECT||path.join(root,archive.project))
const output={host:createHash('sha256').update(fs.readFileSync(engine)).digest('hex'),plans:{}}
const command=(op,args)=>{
  const p=spawnSync(engine,[op,'-'],{input:JSON.stringify(args),cwd:root,encoding:'utf8',maxBuffer:24e6})
  if(p.error)throw p.error
  const v=JSON.parse(p.stdout)
  if(p.status)throw Error(op+' '+(v.message||v.code))
  return v
}
const ticket=process.env.CINEMA_ARCHIVE_SESSION
const session=ticket||command('session.open',{project,requestKey:randomUUID()}).session
const call=(op,args)=>command(op,{session,...args})
try{
  if(ticket){
    const jobs=[]
    for(const job of [archive.initial,...additionalJobs,archive.resume]){
      const r=call('job.status',{job})
      jobs.push({id:r.id,operation:r.operation,state:r.state,completed:r.progress?.completed??r.result?.frames,
          rendered:r.result?.renderedFrames,reused:r.result?.reusedFrames,passes:r.result?.renderedPasses,
          audioRetained:r.result?.reusedAudio})
    }
    assert.equal(jobs[0].operation,'film.render')
    assert(jobs.slice(1).every(j=>j.operation==='film.resume'))
    assert(jobs.slice(0,-1).every(j=>j.state==='cancelled'))
    assert.equal(jobs.at(-2).completed,352)
    const last=jobs.at(-1)
    assert.deepEqual([last.state,last.reused,last.rendered,last.passes,last.audioRetained],['succeeded',351,225,673,true])
    output.jobs=jobs
  }
  const check=reviewCheck({call,project,arch,sheet,review})
  for(const field of ['repeated','tiles','states','replay','margin','affected','pairedMasks','collision','obstruction','queuedMasters']){
    assert.deepEqual(check[field],archive.review[field],field)
  }
  const sample=call('sequence.sample',{...arch.source,frames:[364,143,364],width:640,height:360})
  assert.deepEqual(sample.rows[0],sample.rows[2])
  assert.equal(sample.stateHash,check.states)
  assert.equal(sample.take,check.replay)
  const pair=call('film.compare',{left:sheet.plan,right:archive.plan,mode:'pose',frames:check.tiles})
  assert(pair.match&&pair.sameTake)
  output.camera={repeated:check.repeated,tiles:check.tiles,matchingPoses:pair.match,framed:check.frames,infeasible:check.affected,
    margin:check.margin,collision:check.collision,blocked:check.obstruction,blocker:check.blocker,decodedMasks:check.pairedMasks}
  for(const [kind,plan] of [['master',archive.plan],['rail',check.framingPlan],['obstruction',check.obstructionPlan],['sheet',check.preview]]){
    const replay=call('film.replay',{plan,limit:0})
    assert(replay.valid&&replay.matchesPlan&&replay.matchesLedger)
    assert.deepEqual([replay.compared,replay.differences,replay.stateHash,replay.take],[1441,0,archive.master.states,archive.master.take])
    const entry=output.plans[kind]={plan,states:replay.compared,differences:replay.differences}
    if(process.argv.includes('--full')){
      const r=call('film.verify',{plan})
      assert(r.valid&&r.complete&&r.failures===0)
      Object.assign(entry,{frames:r.frames,checked:r.checked,bytes:r.bytes,failures:r.failures})
    }
  }
  const args={plan:archive.plan,shot:'rail',view:'cues',cue:'hoof',limit:64}
  const mix=call('film.audio',args)
  let next=mix.next
  while(Number.isInteger(next)){
    const batch=call('film.audio',{...args,offset:next})
    mix.rows.push(...batch.rows)
    assert(!Number.isInteger(batch.next)||batch.next>next)
    next=batch.next
  }
  assert(mix.samples===1152000&&mix.selection.pcm.samples===384000)
  assert(mix.rows.length>0&&mix.rows.every(c=>c.sample===c.sourceTick*800&&c.sample===c.frame*2000+c.inFrame))
  output.audio={samples:mix.samples,rail:mix.selection.pcm.samples,cues:mix.rows.length}
  if(process.env.CINEMA_AUDIT_REPORT)fs.writeFileSync(process.env.CINEMA_AUDIT_REPORT,JSON.stringify(output,null,2)+'\n')
  console.log(JSON.stringify(output))
}finally{
  if(!ticket)call('session.close',{requestKey:randomUUID()})
}

