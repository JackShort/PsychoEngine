// Compare the actual sealed players. WebGPU, geometry, weather and game state
// all come from the export. The SDK fixture supplies a canvas and diagnostics.
import assert from 'node:assert/strict'
import {readFile, writeFile, access, mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
const folder=resolve(process.argv[2])
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const hash=bytes=>createHash('sha256').update(bytes).digest('hex')
const exists=file=>access(file).then(()=>true,()=>false)
const results={}
const points=Array.from({length:14*9},(_,i)=>[(i%14+.5)/14,(Math.floor(i/14)+.5)/9])
const q=(arr,f)=>arr.length?[...arr].sort((a,b)=>a-b)[Math.ceil(arr.length*f)-1]:null
const summary=values=>({samples:values.length,p50:q(values,.5),p95:q(values,.95)})
const close=(x,y,t=.0001)=>assert.ok(Math.abs(x-y)<=t,JSON.stringify({x,y,t}))
const rms=(a,b)=>Math.sqrt(a.hdr.samples.flatMap((s,k)=>
  s.rgb.map((v,j)=>(v-b.hdr.samples[k].rgb[j])**2)).reduce((s,x)=>s+x,0)/(points.length*3))

// All views use the same schedule in every package variant, including the
// no-plugin game. An unchanged digest checks that observation is read-only.
function views(name,quick){
 const h=name==='mountain'?6:2
 const deck={eye:[-1,h+7,8.7],target:[7,h+.18,0],fov:58}
 const open={eye:[1.8,h+1.6,3.45],target:[-4,h+2.15,-6],fov:57}
 const shelter={eye:[14.7,h+1.6,1.25],target:[1,h+1.4,-.5],fov:61}
 const shadow=name==='mountain'?{eye:[30,56,16],target:[5,6,-15],fov:66}:
      {eye:[123,68,42],target:[123,0,-14],fov:72}
 const bank={eye:[18,22,104],target:[-4,49,-29],fov:61}
 return quick?[[2,'initial'],[12,'bank',bank],[12,'deck',deck]]:[
   [2,'initial'],[2,'dry',deck],[112,'bank',bank],[112,'shadow',shadow],[302,'approach'],[415,'front',open],
   [492,'sheltered',shelter],[540,'storm'],[540,'exposed',open],[600,'before'],
   [602,'flash'],[612,'after'],[690,'deck',deck],[806,'wake'],[902,'wind'],
   [1202,'departure'],[1203,'cleared'],[1207,'residue',deck]]
}

// Executed in a page whose only game and renderer are the exported modules.
async function initialize({compact,points}) {
 await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
 g.reset(world.game.seed,0)
 const adapter=await navigator.gpu.requestAdapter({powerPreference:'high-performance'})
 const device=JSON.parse(r.report()).device
 const read=(name,x=0,y=0,width=128,height=1)=>r.extensionData('atmosphere',name,x,y,width,height)
 async function measure(name){
   const w=compact?192:384,h=compact?108:216
   const keys=name==='stormMetrics'?['opticalDepth','transmittance','shadow','distance']:
      ['wetness','standing','snowCover','shelter']
   // Stratified scanlines keep each readback small. Sample both high banks
   // and close foreground, preserving extrema as well as screen averages.
   const sums=keys.map(()=>({min:Infinity,max:-Infinity,sum:0,positive:0}))
   let n=0
   for(let j=0;j<12;j++){
     const data=await read(name,0,Math.floor((j+.5)*h/12)-2,w,4)
     const pixels=new Float16Array(data.buffer,data.byteOffset,data.byteLength/2)
     for(let i=0;i<pixels.length;i+=4){
       for(let k=0;k<4;k++){
         const value=pixels[i+k],s=sums[k]
         if(!Number.isFinite(value))throw Error('nonfinite '+name+' sample')
         s.sum+=value
         if(value>.001)s.positive++
         s.min=Math.min(s.min,value);s.max=Math.max(s.max,value)
       }
       n++
     }
   }
   return {samples:n,...Object.fromEntries(keys.map((k,i)=>[k,{min:sums[i].min,max:sums[i].max,
       mean:sums[i].sum/n,positive:sums[i].positive}]))}
 }
 window.captureWeather=async ({tick,view,draws=5})=>{
   if(tick!==g.tick())g.advance(tick-g.tick())
   if(g.tick()!==tick)throw Error(JSON.stringify({expected:tick,actual:g.tick(),details:g.status()}))
   const digest=g.digest(),state=JSON.parse(g.ledger()).play.state
   const camera=view??JSON.parse(g.game_camera(1))
   await draw({...camera,alpha:1,seconds:tick/60,cut:true,clearGi:true,jitter:false},draws)
   const graph=JSON.parse(r.frame_graph())
   const hdr=JSON.parse(await r.resolvedSamples(JSON.stringify(points)))
   const report=JSON.parse(r.report())
   const pkg=report.extensions?.packages?.find(p=>p.id==='atmosphere')
   const inspection={}
   if(pkg){
     const floats=async (name,width)=>Array.from(new Float32Array((await read(name,0,0,width)).buffer))
     const receivers=await floats('stormReceivers',512)
     inspection.header=await floats('storm',96)
     inspection.stats=Array.from(new Uint32Array((await read('stormStats')).buffer))
     inspection.receivers=Array.from({length:3},(_,i)=>receivers.slice(i*16,i*16+16))
     inspection.metrics=await measure('stormMetrics')
     inspection.mask=await measure('stormMask')
   }
   if(g.digest()!==digest)throw Error('Rendering changed the world digest')
   return {tick,camera,digest,state,frame:report.frame,graph:graph.frame,graphTick:graph.tick,
      profile:report.profile,internal:report.internal,extensions:report.extensions,
      providers:report.providers??{},bytes:report.memoryEstimate,physicalBytes:graph.physicalBytes,
      hdr,...inspection}
 }
 return {device,adapter:{vendor:adapter.info.vendor,arch:adapter.info.architecture},
   browser:navigator.userAgent,wasmMemory:wasm.memory.buffer.byteLength}
}

async function capture(page,location,row,view,id,active){
 const sample=await page.evaluate(args=>captureWeather(args),{tick:row.tick,view})
 sample.id=id
 const raw=await page.screenshot({path:resolve(location,id+'.png')})
 sample.imageSha256=hash(raw)
 assert.equal(sample.frame,sample.hdr.gpuFrame)
 assert.equal(sample.graph,sample.frame)
 assert.equal(sample.graphTick,sample.tick)
 assert.equal(sample.digest,row.digest,'native digest mismatch at '+id+' tick '+row.tick)
 assert.deepEqual(sample.state,row.state)
 if(active){
   assert.equal(sample.header[3],row.tick)
   assert.equal(sample.header[10],3)
   assert.equal(sample.header[9],sample.state.provider.clouds)
   assert(sample.metrics.transmittance.min>=0&&sample.metrics.transmittance.max<=1.0001)
   assert(sample.metrics.opticalDepth.min>=0)
 }else assert(!sample.extensions)
 console.log(location.split('/').slice(-2).join('/'),id,sample.tick,
     'cloud',sample.metrics?.opticalDepth.max,'surface',sample.mask?.wetness.max,sample.mask?.snowCover.max)
 return sample
}

// This is a short, fixed-workload comparison. The CPU interval covers one
// simulation step and the draw submission. GPU timestamps are joined by frame.
async function meter(page,frames,drainQueue=false){
 const data=await page.evaluate(async ({frames,drainQueue})=>{
   const warm=18,start=480
   g.seek(start-warm)
   const rows=[],times={}
   const drain=()=>{
     const t=r.timings()
     if(t.length%12)throw Error('Unknown WebGPU timing row')
     for(let j=0;j<t.length;j+=12)times[t[j]]=t[j+1]
   }
   const cam=JSON.parse(g.game_camera(1))
   r.timings()
   for(let i=-warm;i<frames+8;i++){
     await new Promise(requestAnimationFrame)
     const t=performance.now()
     g.advance(1)
     const tick=g.tick(),mid=performance.now()
     const call=r.draw(g,JSON.stringify({...cam,alpha:1,seconds:tick/60,cut:i===-warm,
            clearGi:i===-warm,scale:1,jitter:false}))
     const end=performance.now()
     if(!call||tick!==start+i+1)throw Error('missing frame at '+tick)
     if(drainQueue)await r.resolvedSamples('[[0.5,0.5]]')
     drain()
     if(i>=0&&i<frames)rows.push({tick,frame:r.frame_number(),simulation:mid-t,
                  submit:end-mid,cpu:end-t,bytes:JSON.parse(r.report()).memoryEstimate})
   }
   for(const row of rows)row.gpu=times[row.frame]??null
   return {rows,warm,start,frames,extensions:JSON.parse(r.report()).extensions,
           wasmMemory:wasm.memory.buffer.byteLength}
 },{frames,drainQueue})
 data.synchronized=drainQueue
 data.timingMs={}
 for(const field of ['cpu','simulation','submit','gpu']){
   const values=data.rows.map(row=>row[field]).filter(v=>Number.isFinite(v)&&v>=0)
   data.timingMs[field]=values.length?summary(values):{unavailable:'No matching timestamps'}
 }
 data.peakBytes=Math.max(...data.rows.map(x=>x.bytes))
 if(!drainQueue&&data.timingMs.gpu.samples>0&&data.timingMs.gpu.samples<.95*frames){
   const repeat=await meter(page,frames,true)
   if(repeat.timingMs.gpu.samples>data.timingMs.gpu.samples){
     repeat.unpaced=data
     return repeat
   }
   data.synchronizedTrial=repeat
 }
 return data
}

async function replay(page,quick){
 const result=await page.evaluate(({first,last})=>{
   const digest=g.digest(),save=g.save(),ledger=g.ledger()
   g.seek(first)
   const firstHash=g.digest()
   const checkpoint=g.save()
   g.advance(last-first)
   const seek=g.digest()===digest&&g.ledger()===ledger
   g.restore(checkpoint)
   g.advance(last-first)
   const restore=g.digest()===digest&&g.ledger()===ledger
   g.restore(save)
   return {first,last,firstHash,digest,seek,restore,snapshot:g.save()===save}
 },quick?{first:2,last:12}:{first:540,last:1207})
 assert(result.seek&&result.restore&&result.snapshot)
 return result
}

// Replay a separate real input route through the authored controls. Every
// comparison uses a native reference digest, independent of the GPU.
async function flight(page,dest,record){
 await page.evaluate(buttons=>{
   g.reset(world.game.seed,0)
   for(const [tick,key] of buttons){
     for(const [dt,input] of [[0,{[key]:1}],[1,{}]]){
       g.command(JSON.stringify({action:'input',tick:tick+dt,id:'flight'+(tick+dt),input}))
     }
   }
 },record.flight.buttons)
 const result=[]
 for(const [i,row] of record.flight.rows.entries()){
   result.push(await capture(page,dest,row,null,record.flight.labels[i],record.tag==='active'))
 }
 return result
}

async function profile(record,compact){
 const {root,build,tag,name,observations}=record
 const client='app-'+build,quality=compact?'compact':'standard'
 const location=resolve(folder,tag,quality)
 await mkdir(location,{recursive:true})
 const width=compact?768:1280,height=compact?432:720
 const quick=observations.at(-1).tick<100,active=tag==='active'
 const report={tag,name,quality,build,width,height,frames:[]}
 await fixture(async page=>{
  report.device=await page.evaluate(initialize,{compact,points})
  for(const [tick,id,view] of views(name,quick)){
    const row=observations.find(r=>r.tick===tick)
    const sample=await capture(page,location,row,view,id,active)
    assert.deepEqual(sample.providers,record.providers)
    report.frames.push(sample)
  }
  report.replay=await replay(page,quick)
  assert.equal(report.replay.firstHash,observations.find(r=>r.tick===report.replay.first).digest)
  if(!quick){
    if(tag!=='restored')report.measure=await meter(page,Number(process.env.WEATHER_FRAMES||48))
    if(record.flight)report.flight=await flight(page,location,record)
  }
  await writeFile(resolve(location,'frames.json'),JSON.stringify(report,null,2))
  if(active&&!quick)verifyWeather(report,record)
 },{root,client,content:client,width,height,compact})
 return report
}

for(const tag of ['baseline','active','restored']){
 const file=resolve(folder,tag+'.json')
 if(!await exists(file)||process.env.ONLY&&process.env.ONLY!==tag)continue
 const record=JSON.parse(await readFile(file))
 results[tag]={}
 for(const compact of (process.env.QUICK?[false]:[false,true])){
    results[tag][compact?'compact':'standard']=await profile(record,compact)
 }
}
assert(Object.keys(results).length,'Missing browser receipts')
if(results.baseline&&results.active&&results.restored){
 const deltas={}
 for(const key of Object.keys(results.active)){
   const original=results.baseline[key].frames,weather=results.active[key].frames,
         restored=results.restored[key].frames
   deltas[key]=original.map((base,i)=>{
     const changed=rms(base,weather[i]),reset=rms(base,restored[i])
     assert(reset<1e-5,'Restored HDR mismatch for '+base.id)
     if(['bank','flash','storm'].includes(base.id))assert(changed>.001,'No HDR response '+base.id)
     return {id:base.id,tick:base.tick,changed,reset,sameBytes:base.imageSha256===restored[i].imageSha256}
   })
 }
 await writeFile(resolve(folder,'comparison.json'),JSON.stringify(deltas,null,2))
}

function verifyWeather(report,record){
 const rows=Object.fromEntries(report.frames.map(x=>[x.id,x]))
 const alpine=report.name==='mountain'
 const target=alpine?'snowCover':'wetness',lane=alpine?1:0
 const layers=report.quality==='compact'?1:record.layers
 assert(rows.bank.metrics.opticalDepth.max>1)
 assert(rows.bank.metrics.transmittance.min<.5)
 assert(rows.flash.stats[10]>0)
 assert.equal(rows.before.stats[10],0)
 assert(rows.storm.stats[lane]>0&&rows.exposed.stats[lane+3]>0)
 assert(rows.sheltered.stats[lane+6]>0)
 assert(rows.deck.mask[target].positive>0)
 assert(report.frames.some(x=>x.metrics.shadow.positive>0),'No visible surface shadow')
 for(const x of [...report.frames,...(report.flight||[])]){
   const [open,roof,protectedSite]=x.receivers
   assert.equal(x.extensions.tick,x.tick)
   assert.equal(x.extensions.frame,x.frame)
   assert.equal(x.stats[11],layers)
   for(const [i,label] of ['wetness','standing','snowCover'].entries()){
      close(open[i+4],x.state.storm[label])
      close(protectedSite[i+4],0)
   }
   assert.equal(roof[7],1)
   assert.equal(protectedSite[7],1)
   assert.deepEqual(protectedSite.slice(9,12),[0,0,0])
   assert.equal(x.stats[14],0)
 }
 if(report.flight){
   const f=Object.fromEntries(report.flight.map(x=>[x.id,x]))
   const trans=x=>x.metrics.transmittance.mean
   assert(trans(f.inside)<trans(f.below))
   assert(trans(f.inside)<trans(f.exit))
   assert(f.road.camera.eye[1]<10&&f.cover.state.view===2)
   assert(f.muted.header[13]<.1&&rows.flash.header[13]===1)
 }
}
