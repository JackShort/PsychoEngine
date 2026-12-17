// Local shader experiments only. No changes to sealed builds or release verdicts.
// Supply directories of WGSL snippets, starting with the fragments embedded in
// the release. Measure the selected version in a fresh device on every pass.
// Example: node tests/lighting-study.mjs target/demo target/variants run1 ref v v ref
import {serve, openGPU, observe, initFixture} from './harness.mjs'
import {measureLighting} from './gi-cost.mjs'
import {strict as check} from 'node:assert'
import {readFile, writeFile, mkdir, readdir} from 'node:fs/promises'
import {gzipSync} from 'node:zlib'
import {createHash} from 'node:crypto'
import path from 'node:path'

const [,,dir,variants,out,...order]=process.argv
const compact=process.env.PROFILE==='compact'
const profile=compact?'compact':'standard'
const pairs=Number(process.env.PAIRS??48), scale=Number(process.env.SCALE??(compact?.8:.88))
const [width,height]=compact?[1280,720]:[1920,1080]
const viewport={width,height}, camera=JSON.parse(process.env.CAMERA||'{"eye":[0,54,54],"target":[0,0,6.8],"fov":52,"seconds":1.2}')
const row=JSON.parse(await readFile(path.join(dir,'author.json')))
const client='app-'+row.build
const root=path.join(variants,out)
await mkdir(root,{recursive:true})
const hash=s=>createHash('sha256').update(s).digest('hex')
const manifest=JSON.parse(await readFile(path.join(row.export,'manifest.json')))
const module=hash(await readFile(path.join(row.export,client,'player_bg.wasm')))
check.equal(module,manifest.files['player_bg.wasm'].sha256)
check(order.length>=1&&pairs>0&&pairs%2===0)
async function read(variant){
  const folder=path.join(variants,variant)
  const entries=(await readdir(folder)).filter(f=>f.endsWith('.wgsl')).sort()
  check(entries.length>0)
  return Object.fromEntries(await Promise.all(entries.map(async name=>[name,await readFile(path.join(folder,name),'utf8')])))
}
const original=await read(order[0])
const cases={}
for(const key of new Set(order)){
  const fragments=await read(key)
  for(const name of Object.keys(fragments))check(Object.hasOwn(original,name))
  cases[key]=fragments
}
const result={purpose:'development comparison',build:row.build,revision:row.revision,module,camera,profile,viewport,pairs,scale,order,hashes:{},runs:[]}
for(const [key,fragments]of Object.entries(cases)){
  result.hashes[key]=Object.fromEntries(Object.entries({...original,...fragments}).map(([k,v])=>[k,hash(v)]))
}
const server=await serve(row.export,{fixture:true}),browser=await openGPU()
let baseline
try{
  result.browser=browser.version()
  for(const [i,variant]of order.entries()){
    const page=await browser.newPage({viewport})
    const errors=observe(page)
    await page.goto(server.url)
    await page.evaluate(({original,fragments})=>{
      const proto=GPUDevice.prototype, compile=proto.createShaderModule
      const changed=[]
      proto.createShaderModule=function(descriptor){
        let code=descriptor.code
        for(const [name,old]of Object.entries(original)){
          if(!code.includes(old))continue
          code=code.replace(old,()=>fragments[name]??old)
          changed.push([name,descriptor.label])
        }
        return compile.call(this,{...descriptor,code})
      }
      window.endStudySetup=()=>{proto.createShaderModule=compile;return changed}
    },{original,fragments:cases[variant]})
    const info=await initFixture(page,{compact,width,height,scale,client,content:client})
    const applied=await page.evaluate(()=>endStudySetup())
    for(const name of Object.keys(original)){
      const edits=applied.filter(([n])=>n===name)
      check.equal(edits.length,name==='light.wgsl'?2:1,'fragment mismatch '+name+' '+JSON.stringify(applied))
    }
    const report={profile,tick:Number(process.env.TICK||0),info,applied,variant}
    await measureLighting({args:{scale,pairs},page,report,camera:async()=>camera})
    check(report.checks.filter(c=>c.assert!=='p95.combined').every(c=>c.pass))
    check(report.metrics.coverage>=.95)
    if(i)check.deepEqual(report.summary.digest,result.runs[0].digest)
    if(process.env.LINEAR!=='0'){
      const {encoded,field}=await page.evaluate(async(config)=>{
        await draw(config)
        const [w,h]=JSON.parse(r.report()).internal
        const input=await r.linearPixels(0,0,w,h)
        if(!input.every(Number.isFinite)||!input.some(v=>v>.08))throw Error('Invalid HDR data')
        const probes=await r.probeField()
        const field=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',probes)),v=>v.toString(16).padStart(2,'0')).join('')
        return {encoded:new Uint8Array(input.buffer,input.byteOffset,input.byteLength).toBase64(),field}
      },report.camera)
      const raw=Buffer.from(encoded,'base64')
      const pixels=new Float32Array(raw.buffer,raw.byteOffset,raw.byteLength/4)
      baseline??=pixels
      check.equal(baseline.length,pixels.length)
      let sum=0,max=0,over=0,changed=0
      for(let j=0;j<pixels.length;j++){
        const d=Math.abs(baseline[j]-pixels[j])
        if(d>0)changed++
        if(d>.001)over++
        sum+=d;max=Math.max(max,d)
      }
      report.radiance={digest:hash(raw),field,channels:pixels.length,meanAbs:sum/pixels.length,changed,max,over}
    }
    await page.close()
    check.deepEqual(errors,[])
    const {quantiles:q,summary:s}=report
    const file=i+'-'+variant+'.json.gz'
    await writeFile(path.join(root,file),gzipSync(JSON.stringify(report)))
    const pick=k=>[q[k].p50,q[k].p95].map(x=>+x.toFixed(3))
    const data={variant,file,digest:s.digest,gi:pick('combined'),update:pick('update'),forward:pick('forward'),direct:pick('direct'),gpu:pick('gpu'),radiance:report.radiance}
    result.runs.push(data)
    console.log(i,variant,JSON.stringify({gi:data.gi,gpu:data.gpu,forward:data.forward,direct:data.direct,above:.001,channels:data.radiance?.over,mean:data.radiance?.meanAbs}))
    await writeFile(path.join(root,'runs.json'),JSON.stringify(result,null,2)+'\n')
  }
}finally{await browser.close();await server.close()}
