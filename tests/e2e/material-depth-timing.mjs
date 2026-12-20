// Time the forward pass for material depth. `stage` draws the shading
// fixture's two stages, whose surfaces use none of the material depth
// features, so one build can be set against another. `detail` draws each
// feature in the shading fixture's detail row on and off, and `decals` the
// lighting-depth fixture's decal row with its textured decal, flat and off.
//
//   node tests/e2e/material-depth-timing.mjs target/shading --shots stage [--label before] [--compact]
//   node tests/e2e/material-depth-timing.mjs target/lighting-depth --shots decals [--reverse] [--frames 240] [--size 1280x720]
//   node tests/e2e/material-depth-timing.mjs target/shading --shots detail --paired [--compact]
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const args=process.argv.slice(2)
const folder=args.find(a=>!a.startsWith('--'))
const flag=(name,fallback)=>{const i=args.indexOf('--'+name);return i<0?fallback:args[i+1]}
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const [width,height]=flag('size','1280x720').split('x').map(Number)
const frames=+flag('frames',240)
const compact=args.includes('--compact')
const set=flag('shots','stage')
const label=flag('label',set+'-'+(compact?'compact':'standard'))
const output=join(folder,'timing-'+label)
await mkdir(output,{recursive:true})

const still={jitter:false,effects:false}
const tile={eye:[60,1.25,1.7],target:[60,.3,-.1],fov:40,sun:[.85,.2,-.48]}
const brushed={eye:[66,1,2.6],target:[66,1,0],fov:35,sun:[0,.45,1]}
const eye={eye:[80.5,1.1,1.6],target:[80,1,0],fov:30,sun:[-.3,.17,.94]}
const blend={eye:[76,1.25,1.7],target:[76,.3,-.1],fov:40,sun:[.3,.8,.5]}
const skin={eye:[92,.8,.45],target:[92,.3,0],fov:30,sun:[0,.74,-.67]}
const wrinkles={eye:[101,.8,.45],target:[101,.3,0],fov:30,sun:[0,.74,-.67]}
const coarse={eye:[69,1,2.6],target:[69,1,0],fov:35,sun:[0,.45,1]}
const decal={eye:[-3.5,2.4,124.4],target:[-3.5,.04,122.2],fov:45}
const off=shading=>({shading})
const shots={
  stage:[['layers',{eye:[0,1.3,10],target:[0,1.3,0],fov:40}],['control',{eye:[26,1.3,10],target:[26,1.3,0],fov:40}]],
  detail:[
    ['relief',tile],['relief-parallax-off',{...tile,...off({parallax:false})}],
    ['relief-occlusion-off',{...tile,...off({occlusionMaps:false})}],['relief-depth-off',{...tile,...off({parallax:false,occlusionMaps:false,anisotropy:false})}],
    ['brushed',brushed],['brushed-anisotropy-off',{...brushed,...off({anisotropy:false})}],
    ['eye',eye],['eye-off',{...eye,...off({eyes:false})}],
    ['blend',blend],['blend-off',{...blend,...off({layerBlend:false})}],
    ['skin',skin],['skin-maps-off',{...skin,...off({skinMaps:false})}],
    ['wrinkles',wrinkles],['wrinkles-off',{...wrinkles,...off({wrinkles:false})}],
    ['tangents',coarse],['tangents-off',{...coarse,...off({vertexTangents:false})}],
  ],
  decals:[['decal-textured',decal],['decal-flat',{...decal,...off({decalMaps:false})}],['decal-off',{...decal,...off({decals:false})}]],
}[set]
if(!shots)throw Error('--shots is stage, detail or decals')
// The GPU's clock drifts over a session: run once each way and pair them.
if(args.includes('--reverse'))shots.reverse()
// With --paired, each feature is drawn on and off in alternating blocks
// of frames within one session, and the cost is the median of the
// differences between neighbouring blocks, which the drift cancels out of.
const paired=args.includes('--paired')
const pairs={
  stage:[],
  detail:[['relief','relief-depth-off'],['relief','relief-parallax-off'],['relief','relief-occlusion-off'],
    ['brushed','brushed-anisotropy-off'],['eye','eye-off'],['blend','blend-off'],['skin','skin-maps-off'],['wrinkles','wrinkles-off'],['tangents','tangents-off']],
  decals:[['decal-textured','decal-flat'],['decal-flat','decal-off']],
}[set]

// The public timing row: frame, whole GPU span, then these ten passes.
const PASSES=['visibility','shadowNear','shadowFar','indirect','forward','depthHistory','compose','temporal','bloom','present']
const quantile=(sorted,q)=>sorted.length?sorted[Math.min(sorted.length-1,Math.floor(q*sorted.length))]:null
// Timestamps come in steps of about 0.066 ms on some devices, so the mean
// of many frames resolves a difference finer than the median can.
const spread=values=>{const s=values.filter(Number.isFinite).sort((a,b)=>a-b);return {p50:quantile(s,.5),p95:quantile(s,.95),mean:s.reduce((a,b)=>a+b,0)/Math.max(1,s.length)}}
const results={build:game.build,resolution:[width,height],profile:compact?'compact':'standard',frames,shots:{}}
await fixture(async page=>{
  results.device=await page.evaluate(async()=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    g.advance(10)
    const report=JSON.parse(r.report())
    return {adapter:report.device,browser:navigator.userAgent,internal:report.internal,profile:report.profile}
  })
  if(paired){
    const lens=Object.fromEntries(shots)
    results.pairs={}
    for(const [a,b] of pairs){
      const blocks=await page.evaluate(async({a,b,frames})=>{
        const forward=async camera=>{
          const c={...camera,seconds:g.tick()/60}
          await draw(c,8)
          r.timings()
          await draw(c,frames)
          await draw(c,8)
          const t=Array.from(r.timings()),rows=[]
          for(let k=0;k+12<=t.length;k+=12)if(Number.isFinite(t[k+1])&&t[k+1]>0)rows.push(t[k+6])
          return rows.reduce((x,y)=>x+y,0)/Math.max(1,rows.length)
        }
        for(const c of [a,b])await draw({...c,seconds:g.tick()/60,cut:true,clearGi:true},1),await draw({...c,seconds:g.tick()/60},40)
        const out=[]
        for(let k=0;k<12;k++){
          const first=k%2?b:a,second=k%2?a:b
          const x=await forward(first),y=await forward(second)
          out.push(k%2?y-x:x-y)
        }
        return out
      },{a:{...still,...lens[a]},b:{...still,...lens[b]},frames:48})
      const sorted=[...blocks].sort((x,y)=>x-y)
      results.pairs[a+' - '+b]={differencesMs:blocks,medianMs:sorted[Math.floor(sorted.length/2)],range:[sorted[0],sorted.at(-1)]}
      console.log((a+' - '+b).padEnd(44),'forward',sorted[Math.floor(sorted.length/2)].toFixed(3),'ms  quartiles',sorted[3].toFixed(3),sorted[8].toFixed(3))
    }
  }
  for(const [name,camera] of paired?[]:shots){
    const row=await page.evaluate(async({camera,frames})=>{
      const c={...camera,seconds:g.tick()/60}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,60)
      r.timings()
      await draw(c,frames)
      // Timestamps resolve a batch behind the frames they measure.
      await draw(c,40)
      return {rows:Array.from(r.timings())}
    },{camera:{...still,...camera},frames})
    const rows=Array.from({length:row.rows.length/12},(_,k)=>row.rows.slice(12*k,12*k+12)).filter(t=>Number.isFinite(t[1])&&t[1]>0)
    const record={camera,measured:rows.length,gpuMs:spread(rows.map(t=>t[1])),passMs:{}}
    PASSES.forEach((pass,i)=>{record.passMs[pass]=spread(rows.map(t=>t[2+i]))})
    await page.screenshot({path:join(output,name+'.png')})
    results.shots[name]=record
    const ms=v=>v==null?'    -':v.toFixed(3).padStart(6)
    console.log(name.padEnd(24),'gpu',ms(record.gpuMs.p50),ms(record.gpuMs.p95),' forward',ms(record.passMs.forward.p50),ms(record.passMs.forward.p95),' frames',rows.length,' forward mean',ms(record.passMs.forward.mean))
  }
},{root:game.export,client:content,content,width,height,compact})

await writeFile(join(output,'timing.json'),JSON.stringify(results,null,1)+'\n')
console.log('wrote',join(output,'timing.json'))
