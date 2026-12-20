import {strict as check} from 'node:assert'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const root=path.resolve(process.argv[2])
const info=JSON.parse(await readFile(path.join(root,'fleet.json')))
const client='app-'+info.build
async function shot({tick,near}){
  const steps=tick-g.tick()
  const started=performance.now()
  if(steps>0)g.advance(steps)
  const simulation=steps>0?(performance.now()-started)/steps:null
  if(tick===18)globalThis.save18=g.save()
  const digest=g.digest()
  const camera=near?{eye:[.2,1.88,9],target:[-.5,1.,1],fov:36}
                   :{eye:[8,16,23],target:[0,0,-4],fov:49}
  const cam={...camera,cut:false,clearGi:false,audit:true,jitter:false,seconds:tick/60,alpha:1}
  await draw({...cam,cut:true,clearGi:true},3)
  const first=r.frame_number()+1
  const before=performance.now()
  const intervals=await draw(cam,8)
  const milliseconds=(performance.now()-before)/8
  const last=r.frame_number()
  const timing=[]
  globalThis.submittedTimings??=[]
  const pending=r.timings()
  for(let i=0;i<pending.length;i+=12)submittedTimings.push(
    {frame:pending[i],gpuMs:pending[i+1],forwardMs:pending[i+6]})
  const report=JSON.parse(r.report())
  const visuals=report.geometry.visuals
  if(digest!==g.digest() || report.tick!==tick || visuals.missingClips)throw Error("bad frame")
  const audit=visuals.audit
  const mounts=audit.filter(a=>a.id[0]==='m').length
  const guards=audit.filter(a=>a.id[0]==='f').length
  return {tick,digest,camera,milliseconds,mounts,guards,head:audit[0],
    submitted:audit.filter(a=>a.status==='submitted').length,
    lod:visuals.refinement,joints:visuals.joints,skinned:visuals.skinnedParts,
    presentation:report.animation||null,bytes:visuals.bytes,memory:wasm.memory.buffer.byteLength,
    profile:{first,last,samples:timing,unavailable:timing.length?null:"No timestamp samples"},
    intervals,simulationMsPerTick:simulation,
    triangles:visuals.triangles}
}
for(const compact of [false,true]){
  const width=compact?1280:1920,height=compact?720:1080
  const dir=path.join(root,compact?'compact':'standard')
  await mkdir(dir,{recursive:true})
  await fixture(async page=>{
    await page.evaluate(async()=>{await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))})
    const rows=[]
    for(const tick of [2,12,18,28,36,48]){
      for(const near of [false,true]){
        const row=await page.evaluate(shot,{tick,near})
        check.equal(row.digest,info.checks[tick].digest)
        check.equal(row.guards,200)
        check.equal(row.mounts,40)
        if(!near) {
          const fast=Math.max(0,Math.min(tick,30)-12)
          const target=-2+((tick-1-fast)*1.25+fast*2.9)/60
          check.equal(row.head.id,"f000")
          check(Math.abs(row.head.world[14]-target)<.001,"Moved the wrong distance at "+tick)
        }
        if(!near) check.equal(row.submitted,240)
        if([18,36].includes(tick))await page.screenshot({path:path.join(dir,(near?'close-':'overview-')+tick+'.png')})
        rows.push(row)
      }
    }
    // Timestamps arrive in asynchronous batches spanning multiple cameras.
    // Match by frame ID before attributing a sample to any measurement.
    const values=await page.evaluate(async({cam,end})=>{
      const rows=submittedTimings
      for(let pass=0;pass<24;pass++) {
        const data=r.timings()
        for(let i=0;i<data.length;i+=12)
          rows.push({frame:data[i],gpuMs:data[i+1],forwardMs:data[i+6]})
        if(rows.some(row=>row.frame>=end))break
        await draw({...cam,audit:true,jitter:false,alpha:1},4)
      }
      return rows
    },{cam:rows.at(-1).camera,end:rows.at(-1).profile.last})
    for(const {profile} of rows) {
      profile.samples=values.filter(t=>t.frame>=profile.first&&t.frame<=profile.last)
      profile.unavailable=profile.samples.length===8?null:"Missing timestamp sample(s)"
    }
    const replay=await page.evaluate(()=>{g.restore(save18);g.advance(30);return g.digest()})
    check.equal(replay,info.checks[48].digest)
    await writeFile(path.join(dir,'fleet.json'),JSON.stringify(rows,null,2))
    console.log(compact?'compact':'standard',rows.length,rows[0].guards,rows[0].mounts,rows.reduce((n,v)=>n+v.profile.samples.length,0))
  },{root:info.export,client,content:client,width,height,compact})
}
