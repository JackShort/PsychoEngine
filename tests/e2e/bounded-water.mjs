// scripts/with-env node tests/e2e/bounded-water.mjs
// Exercise the exported WGSL in the browser. Native shader validation can
// accept a non-void fragment entry that ends in discard without a return.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdtempSync,rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {fileURLToPath} from 'node:url'
import {engineFile,observe,openGPU,serve} from '../runtime/harness.mjs'

const root=fileURLToPath(new URL('../..',import.meta.url))
const work=mkdtempSync(join(tmpdir(),'pe-bounded-water-'))
const project=join(work,'game')
const env={...process.env,ENGINE_HOME:root,ENGINE_STATE:join(work,'state')}
delete env.ENGINE_SESSION
delete env.ENGINE_SOCKET
let session,server,browser
function call(op,args={}){
  const input=JSON.stringify({session,byHand:true,...args})
  try{return JSON.parse(execFileSync(process.env.ENGINE_BIN||engineFile(root),[op,'-'],{cwd:root,input,env,encoding:'utf8'}))}
  catch(e){throw Error(op+' '+(e.stdout||e.message))}
}
try{
  call('project.create',{path:project,template:'blank',id:'bounded-water',requestKey:'create'})
  const opened=call('session.open',{project,branch:'main',requestKey:'open'})
  session=opened.session
  const {revision}=call('scene.patch',{base:opened.revision,requestKey:'setup',ops:[
    {op:'terrain.configure',value:{form:'flat',elevation:-2,water:'dry'}},
    {op:'water.configure',value:{bodies:[
      {id:'river',kind:'river',points:[[-20,-0.42,0],[20,-0.42,0]],width:12,speed:0.056}
    ]}}
  ]})
  assert.equal(call('water.inspect',{revision}).config.bodies[0].id,'river')
  const job=call('build.create',{revision,requestKey:'build'})
  const result=call('job.wait',{job:job.id,timeoutMs:180000})
  assert.equal(result.state,'succeeded',JSON.stringify(result))
  call('export.web',{build:result.result.build,path:'dist/web',requestKey:'export'})
  server=await serve(join(project,'dist/web'))
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:640,height:400}})
  const errors=observe(page)
  await page.goto(server.url)
  await page.evaluate(async()=>{window.report=(await import(document.querySelector('script[type=module]').src)).inspect})
  await page.waitForFunction(()=>{
    const s=report()
    return s.failure||s.errors.length||s.metrics.presented?.frame>0
  },null,{timeout:45000})
  const {failure,errors:runtime,metrics}=await page.evaluate(()=>report())
  assert.ok(!failure,String(failure))
  assert.deepEqual(runtime,[])
  assert.deepEqual(errors,[])
  assert.ok(metrics.presented.frame>0)
  console.log('PASS WebGPU presented the bounded river')
}finally{
  await browser?.close()
  await server?.close()
  if(session)call('session.close',{requestKey:'close'})
  rmSync(work,{recursive:true,force:true})
}
