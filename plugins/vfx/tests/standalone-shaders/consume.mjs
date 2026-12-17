// Standalone consumer of a public VFX export. No engine or plugin runtime.
import assert from 'node:assert/strict'
import {readFile,writeFile} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
const [input,output]=process.argv.slice(2)
if(!input||!output)throw Error('Usage: node consume.mjs exports.json results.json')
const source=await readFile(input)
const suite=JSON.parse(source)
const sha=x=>createHash('sha256').update(x).digest('hex')
assert.equal(suite.version,1)
assert.equal(suite.absoluteTolerance,1e-5)
assert.ok(suite.groups.length>0)

function kernel(g){
  assert.equal(sha(g.wgsl),g.sha256)
  assert.match(g.name,/^vfx_mod_[A-Za-z0-9_]+$/)
  assert.ok(['particleSpawn','particleEvent','particleUpdate'].includes(g.stage))
  const event=g.stage==='particleEvent'
  const birth=g.stage!=='particleUpdate'
  // Keep the compiler export intact. Supply all sixteen parameter vectors,
  // the exact random vector, and event data where the function accepts it.
  return g.wgsl+`
struct CaseData {
  v: array<vec4f,5>, rotation:f32, dt:f32, ordinal:u32, padding:u32,
  slots:array<vec4f,16>, randoms:vec4f, payload:array<vec4f,6>
}
struct Evaluation {
  live:array<vec4f,6>, shorthand:array<vec4f,6>, zeros:array<vec4f,6>
}
@group(0) @binding(0) var<storage,read> cases:array<CaseData>;
@group(0) @binding(1) var<storage,read_write> answer:array<Evaluation>;
@group(0) @binding(2) var<storage,read> initial:array<vec4f,16>;
fn flatten(p:VfxParticle)->array<vec4f,6>{
  return array<vec4f,6>(vec4f(p.position,p.age),vec4f(p.previous,p.life),vec4f(p.velocity,p.size),
    p.tint,p.attrs,vec4f(p.rotation,0,0,0));
}
@compute @workgroup_size(16)
fn testExport(@builtin(global_invocation_id) id:vec3u){
  let i=id.x;
  if(i>=arrayLength(&cases)){return;}
  let v=cases[i].v;
  let p=VfxParticle(v[0].xyz,v[1].xyz,v[2].xyz,v[0].w,v[1].w,v[2].w,cases[i].rotation,v[3],v[4]);
  let dt=cases[i].dt;
  let ordinal=cases[i].ordinal;
  let a=bound_${g.name}(p,dt,ordinal,cases[i].slots${birth?',cases[i].randoms':''}${event?',cases[i].payload':''});
  let b=${g.name}(p,dt);
  let c=bound_${g.name}(p,dt,0u,initial${birth?',vec4f(0)':''}${event?',array<vec4f,6>()':''});
  answer[i]=Evaluation(flatten(a),flatten(b),flatten(c));
}
`
}
function packed(row){
  const p=row.before
  const f=[...p.position,p.age,...p.previous,p.life,...p.velocity,p.size,...p.tint,...p.lanes,
    p.rotation,row.dt,0,0]
  for(let i=0;i<16;i++)f.push(...(row.params[i]??[0,0,0,0]))
  f.push(...row.random,...(row.eventData?.flat()??Array(24).fill(0)))
  assert.equal(f.length,116)
  assert.ok(f.every(Number.isFinite))
  return f
}
function unpack(a){
  return {position:a.slice(0,3),age:a[3],previous:a.slice(4,7),life:a[7],
    velocity:a.slice(8,11),size:a[11],tint:a.slice(12,16),lanes:a.slice(16,20),rotation:a[20]}
}
const jobs=suite.groups.map(g=>{
  const code=kernel(g)
  assert.ok(g.rows.length>0&&g.rows.length<=1024)
  return {code,defaults:g.defaults.flat(),rows:g.rows.map(r=>({values:packed(r),ordinal:r.ordinal}))}
})
const entry=process.env.PSYCHOENGINE_PLAYWRIGHT||
  (process.env.NODE_LIB&&path.join(process.env.NODE_LIB,'playwright','index.mjs'))
const {chromium}=await import(entry?pathToFileURL(entry).href:'playwright')
const args=process.platform==='darwin'?['--use-angle=metal']:[]
const browser=await chromium.launch({headless:true,executablePath:process.env.CHROMIUM,args:[
  ...args,'--enable-unsafe-webgpu','--ignore-gpu-blocklist']})
let gpu
try{
  const page=await browser.newPage()
  // Fulfil the secure localhost page in memory. No web server or remote files.
  await page.route('**/*',r=>r.request().url()==='http://127.0.0.1/'?
    r.fulfill({status:200,contentType:'text/html',body:'<!doctype html><title>WGSL</title>'}):r.abort())
  await page.goto('http://127.0.0.1/')
  gpu=await page.evaluate(async jobs=>{
    const adapter=await navigator.gpu?.requestAdapter({powerPreference:'high-performance'})
    if(!adapter)throw Error('WebGPU unavailable')
    const {vendor,architecture,device,description}=adapter.info??{}
    const isFallbackAdapter=adapter.info?.isFallbackAdapter??adapter.isFallbackAdapter
    if(isFallbackAdapter||/swiftshader|llvmpipe/i.test([vendor,architecture,device,description].join(' ')))
      throw Error('Refusing a software adapter')
    const dev=await adapter.requestDevice()
    const errors=[]
    dev.addEventListener('uncapturederror',e=>errors.push(e.error.message))
    const groups=[]
    for(const job of jobs){
      dev.pushErrorScope('validation')
      const module=dev.createShaderModule({code:job.code})
      const messages=(await module.getCompilationInfo()).messages.map(m=>
        ({type:m.type,line:m.lineNum,column:m.linePos,message:m.message}))
      if(messages.some(m=>m.type==='error'))throw Error(JSON.stringify(messages))
      const pipeline=await dev.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'testExport'}})
      const runs=[]
      for(const rows of [job.rows,[...job.rows].reverse()]){
        const inputs=new Float32Array(rows.flatMap(r=>r.values))
        const bits=new Uint32Array(inputs.buffer)
        rows.forEach((r,i)=>bits[i*116+22]=r.ordinal)
        const n=rows.length*72*4
        const usage=GPUBufferUsage
        const upload=array=>{
          const b=dev.createBuffer({size:array.byteLength,usage:usage.STORAGE|usage.COPY_DST})
          dev.queue.writeBuffer(b,0,array)
          return b
        }
        const buffers=[upload(inputs),dev.createBuffer({size:n,usage:usage.STORAGE|usage.COPY_SRC}),
          upload(new Float32Array(job.defaults))]
        const read=dev.createBuffer({size:n,usage:usage.COPY_DST|usage.MAP_READ})
        const group=dev.createBindGroup({layout:pipeline.getBindGroupLayout(0),
          entries:buffers.map((buffer,binding)=>({binding,resource:{buffer}}))})
        const encoder=dev.createCommandEncoder()
        const pass=encoder.beginComputePass()
        pass.setPipeline(pipeline)
        pass.setBindGroup(0,group)
        pass.dispatchWorkgroups(Math.ceil(rows.length/16))
        pass.end()
        encoder.copyBufferToBuffer(buffers[1],0,read,0,n)
        dev.queue.submit([encoder.finish()])
        await read.mapAsync(GPUMapMode.READ)
        const values=Array.from(new Float32Array(read.getMappedRange()))
        if(!values.every(Number.isFinite))throw Error('Non-finite shader result')
        runs.push(rows.map((_,i)=>values.slice(i*72,i*72+72)))
        read.unmap()
        for(const b of [read,...buffers])b.destroy()
      }
      const issue=await dev.popErrorScope()
      if(issue)throw Error(issue.message)
      groups.push({messages,runs})
    }
    dev.destroy()
    if(errors.length)throw Error(errors.join('\n'))
    return {adapter:{vendor,architecture,device,description,isFallbackAdapter},
      userAgent:navigator.userAgent,groups}
  },jobs)
}finally{await browser.close()}

function diff(observed,expected){
  const out={}
  for(const k of Object.keys(expected)){
    if(k==='attributes')continue // the named view duplicates the four lanes
    const value=observed[k]
    const ref=[expected[k]].flat()
    const errors=[value].flat().map((x,i)=>Math.abs(x-ref[i]))
    assert.ok(errors.every(Number.isFinite),k)
    out[k]=Math.max(...errors)
  }
  return out
}
const max=x=>Math.max(...Object.values(x))
const groups=gpu.groups.map(({messages,runs},n)=>{
  const g=suite.groups[n],forward=runs[0]
  assert.deepEqual(forward,[...runs[1]].reverse())
  const rows=forward.map((v,i)=>{
    const r=g.rows[i]
    const bound=unpack(v.slice(0,24)),wrapper=unpack(v.slice(24,48)),defaults=unpack(v.slice(48))
    const inspectorErrors=diff(bound,r.after)
    // previous is a caller responsibility after the last initializer.
    const committed=g.stage==='particleUpdate'?
      {...bound,position:bound.position.map((x,k)=>Math.fround(x+Math.fround(r.dt*bound.velocity[k])))}:
      {...bound,previous:bound.position}
    const guestErrors=diff(committed,r.guest)
    const defaultErrors=diff(wrapper,defaults)
    return {variant:r.variant,tick:r.tick,ordinal:r.ordinal,bound,wrapper,defaults,
      inspectorErrors,guestErrors,defaultErrors,wrapperIsDistinct:max(diff(bound,wrapper))>suite.absoluteTolerance}
  })
  const peak=field=>Math.max(...rows.map(r=>max(r[field])))
  const summary={name:g.name,source:g.source,stage:g.stage,rows:rows.length,
    vsInspector:peak('inspectorErrors'),vsGuest:peak('guestErrors'),wrapperVsDefaults:peak('defaultErrors'),
    distinctRows:rows.filter(r=>r.wrapperIsDistinct).length}
  console.log(summary)
  return {summary,wgsl:g.sha256,kernel:sha(jobs[n].code),messages,reverseOrderExact:true,rows}
})
const ok=groups.every(({summary:s})=>s.distinctRows>0&&
  Math.max(s.vsInspector,s.vsGuest,s.wrapperVsDefaults)<=suite.absoluteTolerance)
const result={ok,sourceSha256:sha(source),release:suite.release,sdk:suite.sdk,
  absoluteTolerance:suite.absoluteTolerance,adapter:gpu.adapter,userAgent:gpu.userAgent,groups}
await writeFile(output,JSON.stringify(result,null,2)+'\n')
console.log('Adapter',gpu.adapter,'pass',ok)
assert.ok(ok,'Check per-row error records')
