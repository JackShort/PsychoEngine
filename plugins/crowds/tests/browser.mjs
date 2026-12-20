import {readFileSync,writeFileSync} from "node:fs"
import {resolve} from "node:path"
import {fileURLToPath,pathToFileURL} from "node:url"
import assert from "node:assert/strict"
import os from "node:os"
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const dir=resolve(process.argv[2])
const read=name=>JSON.parse(readFileSync(resolve(dir,name+".json")))
const report=read("author"),rec=read("recording")
const policy=JSON.parse(readFileSync(fileURLToPath(new URL("../profiles/budgets.json",import.meta.url))))
const client="app-"+report.build,compact=process.env.PROFILE==="compact"
const width=Number(process.env.W||1280),height=Number(process.env.H||750)
const fast=process.argv.includes("--captures")
const marks=process.env.MARKS?.split(",").map(Number)||
   report.scenario.captures||[75,284,731,1360]
function distribution(a){
 const numbers=a.filter(Number.isFinite).sort((x,y)=>x-y)
 const q=f=>numbers[Math.ceil(numbers.length*f)-1]??null
 return {count:numbers.length,p50:q(.5),p95:q(.95),p99:q(.99),max:q(1)}
}
await fixture(async(page,errors)=>{
 const data={browser:page.context().browser().version(),build:report.build,lock:report.lock,
   hardware:os.cpus()[0].model,loadAverage:os.loadavg(),cores:os.cpus().length,os:os.release(),width,height,compact,fast,
   seed:rec.seed,seconds:rec.ticks/60,marks:{},samples:[],gpu:[]}
 await page.evaluate(async rec=>{
  for(const p of meta.pages.slice(1))await load(p.id)
  g.reset(rec.seed,rec.seat)
  for(const c of rec.inputs)g.command(JSON.stringify(c))
  await draw({eye:[9,8,20],target:[0,1,0],fov:44,seconds:0,cut:true,alpha:1},12)
 },rec)
 for(const t of [...new Set([...marks.filter(t=>t<=rec.ticks),rec.ticks])].sort((a,b)=>a-b)){
  const {camera,first,last,digest,viewStable,check,device,memory,samples,gpu,stats}=await page.evaluate(async({t,fast})=>{
   const samples=[],gpu=[]
   let stamp=performance.now()
   const first=r.frame_number()+1
   const drain=()=>{const a=r.timings();for(let k=0;k<a.length;k+=12)gpu.push(Array.from(a.slice(k,k+12)))}
   drain()
   while(g.tick()<t){
    const begin=performance.now()
    g.advance(fast?Math.min(60,t-g.tick()):1)
    const end=performance.now()
    const cam=JSON.parse(g.hud()).play?.camera
    if(!cam)throw Error("Missing active camera at tick "+g.tick())
    if(!fast)await draw({...cam,alpha:1,seconds:g.tick()/60},1)
    const now=performance.now()
    if(!fast)samples.push([g.tick(),r.frame_number(),end-begin,now-stamp,wasm.memory.buffer.byteLength])
    stamp=now;drain()
   }
   const last=r.frame_number(),digest=g.digest(),camera=JSON.parse(g.hud()).play.camera
   const check={...camera,cut:true,alpha:1,seconds:t/60}
   if(fast)await draw(check,10)
   else await draw({...check,cut:false},3)
   drain()
   const gfx=JSON.parse(r.report())
   return {camera,first,last,digest,viewStable:g.digest()===digest,check,
      stats:gfx.extensions,device:gfx.device,memory:gfx.memoryEstimate,samples,gpu:gpu.filter(row=>row[0]>=first&&row[0]<=last)}
  },{t,fast})
  assert(viewStable)
  data.marks[t]={camera,first,last,digest,viewStable,check,stats}
  data.device=device;data.memory=memory
  data.samples.push(...samples.slice(1));data.gpu.push(...gpu)
  await page.screenshot({path:resolve(dir,"view-"+t+".png")})
  if(report.scenario.scene==="procession"&&t===284){
   const tiers=await page.evaluate(async camera=>{
    const before=g.digest(),state=JSON.parse(g.ledger()).play
    const input=JSON.stringify([state.state.issued,state.state.g.events,state.state.t,state.extensions.crowds.components])
    async function read(){
      const data=await r.extensionData("crowds","tiers",0,0,4096,1)
      const f=new Float32Array(data.buffer,data.byteOffset,1024)
      const levels={},distances={}
      for(let i=0;i<256;i++){
       const id=f[i*4+3]
       if(id){levels[id]=f[i*4];distances[id]=f[i*4+1]}
      }
      return {levels,distances,frame:r.frame_number()}
    }
    const start=await read()
    const samples=[]
    for(let i=0;i<8;i++){
     await draw({...camera,eye:[8,47,63],cut:i===0,alpha:1,seconds:g.tick()/60},1)
     samples.push(await read())
    }
    await draw({...camera,alpha:1,cut:true,seconds:g.tick()/60},8)
    const restored=await read(),live=JSON.parse(g.ledger()).play
    if(before!==g.digest()||input!==JSON.stringify([live.state.issued,live.state.g.events,live.state.t,live.extensions.crowds.components]))
       throw Error("Camera changed authoritative ledger")
    return {before,start,samples,restored}
   },camera)
   const count=row=>Object.values(row.levels).filter(x=>x===1).length
   assert(Object.keys(tiers.start.levels).length===50&&count(tiers.start)>0)
   let prior=count(tiers.start)
   for(const row of tiers.samples){assert(prior>=count(row)&&prior-count(row)<=32);prior=count(row)}
   assert.equal(prior,0)
   assert(count(tiers.restored)>0)
   data.transitions=tiers
  }
  console.log(t,digest)
 }
 assert.equal(data.marks[rec.ticks].digest,rec.digest)
 const second=await page.evaluate(async()=>{
  const before=g.digest();const camera=JSON.parse(g.hud()).play.camera
  const [x,y,z]=camera.target
  await draw({...camera,eye:[x-6,y+14,z-9],cut:true,alpha:1,seconds:g.tick()/60},4)
  return {before,after:g.digest()}
 })
 assert.equal(second.before,second.after)
 data.alternate=second
 await page.screenshot({path:resolve(dir,"alternate.png")})
 data.replay=await page.evaluate(rec=>{
  const last=g.digest(),at=Math.floor(rec.ticks/2)
  g.seek(at)
  const mid=g.digest(),save=g.save()
  g.advance(rec.ticks-at)
  const seek=g.digest()
  g.restore(save)
  const resume=g.digest()
  g.advance(rec.ticks-at)
  return {at,last,mid,seek,resume,restore:g.digest(),tick:g.tick()}
 },rec)
 assert.equal(data.replay.last,data.replay.seek)
 assert.equal(data.replay.mid,data.replay.resume)
 assert.equal(data.replay.last,data.replay.restore)
 assert.equal(data.replay.tick,rec.ticks)
 data.errors=errors
 assert.deepEqual(errors,[])
 const rows=data.samples.filter(s=>s[0]>policy.warmupTicks)
 data.metrics={simulationMs:distribution(rows.map(s=>s[2])),frameMs:distribution(rows.map(s=>s[3])),
  gpuMs:distribution(data.gpu.map(s=>s[1])),linearBytes:Math.max(0,...rows.map(s=>s[4]))}
 if(!fast){
   const m=data.metrics,b=policy.thresholds
   data.constraints={policy,checks:{
    frame:m.frameMs.p95<=b.p95FrameMs,tick:m.simulationMs.p95<=b.p95SimulationMs,
    gpu:m.gpuMs.count===0?null:m.gpuMs.p95<=b.p95MeasuredGpuMs,
    memory:m.linearBytes<=b.maximumLinearMiB*1048576}}
 }
 console.log("Replay matched",data.metrics)
 writeFileSync(resolve(dir,"browser"+(fast?"-captures":"")+".json"),JSON.stringify(data)+"\n")
},{root:report.export,client,content:client,width,height,compact})
