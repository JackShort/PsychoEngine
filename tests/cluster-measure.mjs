// Measure clustered geometry against the conventional path on one scene.
// For each unpacked app: load every page, then time fixed cameras while the
// simulation runs, and read triangles, page bytes and the memory estimate.
// Both apps must come from the same project and revision except for the
// clustering policy. Prepare them with tests/clustered_geometry.py, then
// --conventional on the same output directory.
//
//   node tests/cluster-measure.mjs target/relief-check [--compact] [--frames 240]
//   python3 tests/clustered_geometry.py --out target/crowd-check --crowd 60 --prepare --conventional
//   node tests/cluster-measure.mjs target/crowd-check
import {strict as check} from 'node:assert'
import fs from 'node:fs'
import path from 'node:path'
import {fixture} from './harness.mjs'

const args=process.argv.slice(2)
const out=path.resolve(args.find(a=>!a.startsWith('--')))
const flag=(name,fallback)=>{const i=args.indexOf('--'+name);return i<0?fallback:args[i+1]}
const compact=args.includes('--compact')
const frames=+flag('frames',240)
const apps={clustered:JSON.parse(fs.readFileSync(path.join(out,'state.json'))).app,
  conventional:JSON.parse(fs.readFileSync(path.join(out,'state-conventional.json'))).app}
const PASSES=['visibility','shadowNear','shadowFar','indirect','forward','depthHistory','compose','temporal','bloom','present']
const shots={
  near:{eye:[0,2.25,7.5],target:[0,2.25,0],fov:45},
  close:{eye:[-1.2,2.6,2.4],target:[-.4,2.2,0],fov:45},
  far:{eye:[0,2.25,67.5],target:[0,2.25,0],fov:45},
  // Over the relief toward the rows a --crowd build adds behind it.
  wide:{eye:[0,7,14],target:[0,1.5,-12],fov:55},
}
const quantile=(s,q)=>s.length?s[Math.min(s.length-1,Math.floor(q*s.length))]:null
const spread=v=>{const s=v.filter(Number.isFinite).sort((a,b)=>a-b);return {p50:quantile(s,.5),p95:quantile(s,.95)}}
const results={profile:compact?'compact':'standard',frames,viewport:[960,540],apps:{}}
for(const [label,app] of Object.entries(apps)){
  results.apps[label]={app,shots:{}}
  await fixture(async page=>{
    results.apps[label].device=await page.evaluate(async()=>{
      for(const p of meta.pages.slice(1))await load(p.id)
      const report=JSON.parse(r.report())
      return {adapter:report.device,browser:navigator.userAgent,internal:report.internal,
        conventional:meta.visuals?.conventional??{},groups:meta.visuals?.hierarchy?.length??0}
    })
    for(const [name,camera] of Object.entries(shots)){
      const row=await page.evaluate(async({camera,frames})=>{
        const c={...camera,jitter:false}
        await draw({...c,cut:true},1)
        // The mover slides while the camera holds still.
        const step=async n=>{for(let i=0;i<n;i++){g.advance(1);await draw(c,1)}}
        await step(60)
        r.timings()
        const started=performance.now()
        await step(frames)
        const wall=performance.now()-started
        await step(40)
        const report=JSON.parse(r.report())
        const v=report.geometry.visuals
        return {rows:Array.from(r.timings()),wall,memoryEstimate:report.memoryEstimate,
          triangles:v.triangles,directTriangles:v.directTriangles,draws:v.draws,
          refinement:v.refinement&&{indices:v.refinement.latest.indices,selected:v.refinement.latest.selected,
            leafDraws:v.refinement.latest.leafDraws,levels:v.refinement.latest.levels,bufferBytes:v.refinement.bufferBytes},
          visualBytes:v.bytes,residentPageBytes:report.geometry.residentPageBytes,residency:report.geometry.residency,
          rendererBytes:report.geometry.bytes}
      },{camera,frames})
      const rows=Array.from({length:row.rows.length/12},(_,k)=>row.rows.slice(12*k,12*k+12)).filter(t=>Number.isFinite(t[1])&&t[1]>0)
      check(rows.length>frames/2,`${label} ${name}: too few timed frames (${rows.length})`)
      const record={camera,measured:rows.length,gpuMs:spread(rows.map(t=>t[1])),passMs:{},...row,rows:undefined}
      PASSES.forEach((pass,i)=>{record.passMs[pass]=spread(rows.map(t=>t[2+i])).p50})
      results.apps[label].shots[name]=record
      console.log(label.padEnd(13),name.padEnd(6),'gpu p50',record.gpuMs.p50.toFixed(3),'visibility',record.passMs.visibility.toFixed(3),
        'forward',record.passMs.forward.toFixed(3),'triangles',row.triangles,'memory',(row.memoryEstimate/1048576).toFixed(2),'MiB')
    }
  },{root:app,client:'.',content:'.',compact,width:960,height:540})
}
fs.writeFileSync(path.join(out,(compact?'compact-':'')+'measure.json'),JSON.stringify(results,null,1)+'\n')
console.log('wrote',path.join(out,(compact?'compact-':'')+'measure.json'))
