// `build.create` on a running `pe serve --project`: the service starts a process of its own for the
// build, and publishes what that made. Nothing is shown and no graphics card is used.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {execFile,spawn} from 'node:child_process'
import fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {promisify} from 'node:util'
import {engineFile} from '../runtime/harness.mjs'

const ROOT=path.resolve(fileURLToPath(new URL('../..',import.meta.url)))
const engine=process.env.PE_ENGINE||engineFile(ROOT)
const env={...process.env}
delete env.ENGINE_SOCKET

/** Starts the service on a free port, with the way to send it a command and to end it. */
async function serve(project){
  const child=spawn(engine,['serve',project,'--project',project,'--http','0'],{cwd:project,env,windowsHide:true,stdio:['ignore','pipe','pipe']})
  let out='',err=''
  child.stderr.setEncoding('utf8').on('data',v=>{err+=v})
  child.stdout.setEncoding('utf8')
  const {port,token}=JSON.parse(await new Promise((resolve,reject)=>{
    const late=setTimeout(()=>{child.kill();reject(Error('no start line after 30 s: '+err))},30_000)
    child.on('error',e=>{clearTimeout(late);reject(e)})
    child.on('exit',code=>{clearTimeout(late);reject(Error(`ended with ${code}: ${out}${err}`))})
    child.stdout.on('data',v=>{out+=v;const end=out.indexOf('\n');if(end>=0){clearTimeout(late);resolve(out.slice(0,end))}})
  }))
  const ended=new Promise(resolve=>child.once('exit',resolve))
  const post=(way,body)=>fetch(`http://127.0.0.1:${port}${way}`,{method:'POST',body,
    headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},signal:AbortSignal.timeout(60_000)})
  let id=0
  return {
    child,
    /** The result of a command, or its error as `{error}`. */
    async ask(op,args){
      const answer=await(await post('/api/rpc',JSON.stringify({api:1,id:++id,op,args}))).json()
      return answer.error?{error:answer.error}:answer.result
    },
    async end(){await post('/api/shutdown','');assert.equal(await ended,0)},
  }
}
const folders=at=>fs.readdir(at).catch(()=>[])
/** On Windows a scanner can hold a folder for a moment, and the service then deletes it a little later. */
async function empty(at){
  for(let i=0;i<50&&(await folders(at)).length;i++)await new Promise(resolve=>setTimeout(resolve,100))
  assert.deepEqual(await folders(at),[],'the folder of the job is still there')
}

test('a build is made by a process of its own and is the one of pe pack',{timeout:240_000},async t=>{
  const top=await fs.mkdtemp(path.join(os.tmpdir(),'pe-jobs-'))
  const project=path.join(top,'a game'),builds=path.join(project,'.engine','builds'),work=path.join(project,'.engine','work')
  await fs.cp(path.join(ROOT,'tests/fixtures/first-game'),project,{recursive:true,filter:from=>path.basename(from)!=='.engine'})
  let service=await serve(project)
  try{
    const {session}=await service.ask('session.open',{})
    const build=async requestKey=>{
      const job=await service.ask('build.create',{session,requestKey})
      assert.ok(job.id,JSON.stringify(job))
      return service.ask('job.wait',{session,job:job.id,timeoutMs:60_000})
    }
    let first
    await t.test('it has the ID and the manifest of pe pack',async()=>{
      const packed=path.join(top,'packed')
      const {stdout}=await promisify(execFile)(engine,['pack','--project',project,'--output',packed],{env,windowsHide:true})
      const expected=JSON.parse(stdout)
      first=await build('one')
      assert.equal(first.state,'succeeded',JSON.stringify(first))
      assert.equal(first.attempts,1)
      assert.equal(first.result.build,expected.build)
      assert.equal(first.result.manifestSha256,expected.manifestSha256)
      const place=path.join(builds,expected.build)
      assert.deepEqual(await fs.readFile(path.join(place,'manifest.json')),await fs.readFile(path.join(packed,'manifest.json')))
      await promisify(execFile)(engine,['verify',place],{env,windowsHide:true})
      await empty(work)
    })
    await t.test('the same project again is the same build in the same folder',async()=>{
      const again=await build('two')
      assert.equal(again.state,'succeeded',JSON.stringify(again))
      assert.notEqual(again.id,first.id)
      assert.equal(again.result.build,first.result.build)
      assert.deepEqual(await folders(builds),[first.result.build])
    })
    await t.test('after a restart the job, its build and drafts from it are there',async()=>{
      await service.end()
      service=await serve(project)
      const job=await service.ask('job.status',{session,job:first.id})
      assert.equal(job.state,'succeeded',JSON.stringify(job))
      assert.equal(job.result.build,first.result.build)
      const draft=await service.ask('runtime.draft',{session,fromBuild:first.result.build,revision:first.revision})
      assert.ok(!draft.error,JSON.stringify(draft))
    })
    await service.end()
  }finally{
    if(service.child.exitCode===null)service.child.kill()
    await fs.rm(top,{recursive:true,force:true,maxRetries:10,retryDelay:100})
  }
})

test('a project that may not be passed on is not built, and the job says why',{timeout:120_000},async()=>{
  const project=await fs.mkdtemp(path.join(os.tmpdir(),'pe-jobs-'))
  await fs.cp(path.join(ROOT,'tests/fixtures/first-game'),project,{recursive:true,filter:from=>path.basename(from)!=='.engine'})
  const digest='ab'.repeat(32)
  await fs.mkdir(path.join(project,'assets'),{recursive:true})
  await fs.writeFile(path.join(project,'assets','song.asset.json'),JSON.stringify({digest,format:'wav',source:`assets/data/${digest}.wav`,
    license:'All rights reserved',author:'Somebody',distribute:false,bytes:6,settings:{cue:'start'}}))
  const service=await serve(project)
  try{
    const {session}=await service.ask('session.open',{})
    const job=await service.ask('build.create',{session,requestKey:'one'})
    const end=await service.ask('job.wait',{session,job:job.id,timeoutMs:60_000})
    assert.equal(end.state,'failed',JSON.stringify(end))
    assert.equal(end.error.code,'rights_denied')
    assert.match(end.error.message,/song/)
    assert.equal(end.attempts,1)
    assert.deepEqual(await folders(path.join(project,'.engine','builds')),[])
    await service.end()
  }finally{
    if(service.child.exitCode===null)service.child.kill()
    await fs.rm(project,{recursive:true,force:true,maxRetries:10,retryDelay:100})
  }
})

test('a build outlives a service that is killed right after it took it',{timeout:120_000},async()=>{
  const project=await fs.mkdtemp(path.join(os.tmpdir(),'pe-jobs-'))
  await fs.cp(path.join(ROOT,'tests/fixtures/first-game'),project,{recursive:true,filter:from=>path.basename(from)!=='.engine'})
  let service=await serve(project)
  try{
    const {session}=await service.ask('session.open',{})
    const job=await service.ask('build.create',{session,requestKey:'one'})
    assert.ok(job.id,JSON.stringify(job))
    const gone=new Promise(resolve=>service.child.once('exit',resolve))
    service.child.kill('SIGKILL')
    await gone
    service=await serve(project)
    // Whether the build had not begun, was running or had just ended: the caller sees the same.
    const end=await service.ask('job.wait',{session,job:job.id,timeoutMs:60_000})
    assert.equal(end.state,'succeeded',JSON.stringify(end))
    assert.ok(end.attempts<=2)
    assert.deepEqual(await folders(path.join(project,'.engine','builds')),[end.result.build])
    // The same request again is still that job.
    assert.equal((await service.ask('build.create',{session,requestKey:'one'})).id,job.id)
    await service.end()
  }finally{
    if(service.child.exitCode===null)service.child.kill()
    await fs.rm(project,{recursive:true,force:true,maxRetries:10,retryDelay:100})
  }
})
