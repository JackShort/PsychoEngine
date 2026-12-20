// Time an exported character stage: a portrait of each character, a dialogue
// view, the party at play distance and open ground. For each lens: the GPU's
// span for the frame and for each pass, the pace of presented frames and the
// renderer's memory estimate. It reads only what every build of the player
// reports, so one build can be set against another.
//
//   python3 -B tests/character_stage.py --engine ./pe --out target/stage --export a=A.glb b=B.glb
//   node tests/character-timing.mjs target/stage [--label after] [--size 1280x720] [--frames 240]
//        [--compact] [--shading '{"subsurface":false,"strands":false}']
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from './harness.mjs'

const args=process.argv.slice(2)
const folder=args.find(a=>!a.startsWith('--'))
const flag=(name,fallback)=>{const i=args.indexOf('--'+name);return i<0?fallback:args[i+1]}
const stage=JSON.parse(await readFile(join(folder,'stage.json')))
check(stage.export,'stage.json holds no export. Run tests/character_stage.py with --export')
const content='app-'+stage.export.build
const [width,height]=flag('size','1280x720').split('x').map(Number)
const frames=+flag('frames',240)
const compact=args.includes('--compact')
const shading=JSON.parse(flag('shading','null'))
const label=flag('label',compact?'compact':'standard')
const output=join(folder,'timing-'+label)
await mkdir(output,{recursive:true})

// The public timing row: frame, whole GPU span, then these ten passes.
const PASSES=['visibility','shadowNear','shadowFar','indirect','forward','depthHistory','compose','temporal','bloom','present']
const shots=[
  ...stage.cast.map(c=>['portrait-'+c.name,stage.lenses[c.name].portrait]),
  ['dialogue',stage.lenses[stage.cast[0].name].dialogue],
  ...Object.entries(stage.play),
  // Open ground with no character in the frame.
  ['empty',{eye:[0,2,200],target:[0,1,260],fov:38}],
]
const quantile=(sorted,q)=>sorted.length?sorted[Math.min(sorted.length-1,Math.floor(q*sorted.length))]:null
const spread=values=>{const s=values.filter(Number.isFinite).sort((a,b)=>a-b);return {p50:quantile(s,.5),p95:quantile(s,.95),p99:quantile(s,.99)}}

const results={stage:{build:stage.export.build,rig:stage.export.rig,cast:stage.cast.map(c=>c.name),engine:stage.engine},
  resolution:[width,height],profile:compact?'compact':'standard',shading,frames,shots:{}}
await fixture(async page=>{
  results.device=await page.evaluate(async()=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const report=JSON.parse(r.report())
    return {adapter:report.device,browser:navigator.userAgent,internal:report.internal,profile:report.profile}
  })
  for(const [name,camera] of shots){
    const row=await page.evaluate(async({camera,shading,frames})=>{
      const c={...camera,seconds:g.tick()/60,...(shading?{shading}:{})}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,60)
      r.timings()
      const intervals=await draw(c,frames)
      // Timestamps resolve a batch behind the frames they measure.
      await draw(c,40)
      const report=JSON.parse(r.report())
      return {rows:Array.from(r.timings()),intervals,memoryEstimate:report.memoryEstimate,internal:report.internal,
        subsurface:report.shading?.subsurface?.drawn??null,strands:report.shading?.strands??null}
    },{camera,shading,frames})
    // Rows without a completed batch carry no span.
    const rows=Array.from({length:row.rows.length/12},(_,k)=>row.rows.slice(12*k,12*k+12)).filter(t=>Number.isFinite(t[1])&&t[1]>0)
    const record={camera,measured:rows.length,gpuMs:spread(rows.map(t=>t[1])),passMs:{},presentMs:spread(row.intervals),
      memoryMiB:row.memoryEstimate/1048576,internal:row.internal,subsurface:row.subsurface,
      strands:row.strands&&{drawn:row.strands.drawn,triangles:row.strands.triangles,widestPx:row.strands.widestPx}}
    PASSES.forEach((pass,i)=>{record.passMs[pass]=spread(rows.map(t=>t[2+i])).p50})
    await page.screenshot({path:join(output,name+'.png')})
    results.shots[name]=record
    const ms=v=>v==null?'    -':v.toFixed(2).padStart(5)
    console.log(name.padEnd(17),'gpu',ms(record.gpuMs.p50),ms(record.gpuMs.p95),ms(record.gpuMs.p99),
      ' present',ms(record.presentMs.p50),ms(record.presentMs.p95),ms(record.presentMs.p99),
      ' memory',record.memoryMiB.toFixed(1).padStart(6),'MiB',
      ' skin',String(record.subsurface??'-').padEnd(5),'strands',record.strands?.drawn?record.strands.triangles:'-')
  }
},{root:stage.export.path,client:content,content,width,height,compact})

await writeFile(join(output,'timing.json'),JSON.stringify(results,null,1)+'\n')
console.log('wrote',join(output,'timing.json'))
