// Portable WebGPU player qualification from the installed SDK.
import {readFileSync,writeFileSync} from "node:fs"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
import os from "node:os"
import assert from "node:assert/strict"
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const folder=resolve(process.argv[2])
const read=name=>JSON.parse(readFileSync(resolve(folder,name+".json")))
const report=read("author"),rec=read("recording"),native=read("native")
const client="app-"+report.build
const compact=process.env.PROFILE!=="standard"
const width=compact?1280:1920,height=compact?720:1080
const profile=compact?"compact":"standard"
function dist(values){
  const a=values.filter(Number.isFinite).sort((a,b)=>a-b)
  const q=x=>a[Math.ceil(x*a.length)-1]??null
  return {n:a.length,p50:q(.5),p95:q(.95),p99:q(.99),max:q(1),
     over50:a.filter(x=>x>50).length,over100:a.filter(x=>x>100).length}
}
await fixture(async(page,errors)=>{
 const browser=page.context().browser().version()
 const check=await page.evaluate(async rec=>{
   for(const p of meta.pages.slice(1))await load(p.id)
   g.reset(rec.seed,rec.seat)
   for(const c of rec.inputs)g.command(JSON.stringify(c))
   await draw({eye:[4,4,8],target:[0,0,0],fov:44,alpha:1,cut:true,seconds:0},16)
   const raw=[],gpu=[],digests=[]
   let stamp=performance.now()
   function drain(){
     const a=r.timings()
     for(let k=0;k<a.length;k+=12)gpu.push(Array.from(a.slice(k,k+12)))
   }
   drain()
   const first=r.frame_number()+1
   for(let t=1;t<=rec.ticks;t++){
     const start=performance.now()
     g.advance(1)
     const end=performance.now()
     const camera=JSON.parse(g.hud()).play?.camera
     if(!camera?.eye)throw Error("No active script camera")
     await draw({...camera,seconds:t/60,alpha:1},1)
     const now=performance.now()
     raw.push([t,r.frame_number(),end-start,now-stamp,wasm.memory.buffer.byteLength])
     stamp=now
     drain()
     if(t%30===0)digests.push(g.digest())
   }
   const last=r.frame_number()
   const final=g.digest()
   const gfx=JSON.parse(r.report())
   const view=JSON.parse(g.hud()).play.camera
   await draw({...view,seconds:rec.ticks/60,alpha:1},6)
   drain()
   return {first,last,final,view,raw,digests,unmodified:final===g.digest(),
      device:gfx.device,gpuBytes:gfx.memoryEstimate,gpu:gpu.filter(s=>s[0]>=first&&s[0]<=last)}
 },rec)
 assert.equal(check.final,rec.digest)
 assert.deepEqual(check.digests,native.steps.map(x=>x.digest))
 assert(check.unmodified)
 const warm=check.raw.slice(60).filter(([tick])=>tick%30!==1)
 const summary={simulationMs:dist(warm.map(a=>a[2])),frameMs:dist(warm.map(a=>a[3])),
   gpuMs:dist(check.gpu.map(a=>a[1])),giMs:dist(check.gpu.map(a=>a[5])),
   wasmLinearHighWaterBytes:Math.max(...check.raw.map(a=>a[4]))}
 console.log("Matched",check.digests.length,"native checkpoints",summary)
 await page.screenshot({path:resolve(folder,profile+"-camera-a.png")})
 const alternate=await page.evaluate(async()=>{
    const before=g.digest()
    const camera=JSON.parse(g.hud()).play.camera
    const [x,y,z]=camera.target
    const other={...camera,eye:[x+3,y+3.5,z+5],cut:true,clearGi:true,seconds:g.tick()/60,alpha:1}
    await draw(other,12)
    return {camera:other,before,after:g.digest()}
 })
 assert.equal(alternate.after,alternate.before)
 await page.screenshot({path:resolve(folder,profile+"-camera-b.png")})
 const resumed=await page.evaluate(moving=>{
   g.seek(moving.ticks)
   const seek=g.digest()
   g.restore(JSON.stringify(moving))
   const restored=g.digest()
   g.advance(moving.ticks)
   return {seek,restored,continued:g.digest()}
 },native.moving)
 assert.equal(resumed.seek,native.moving.digest)
 assert.equal(resumed.restored,native.moving.digest)
 assert.equal(resumed.continued,rec.digest)
 assert.deepEqual(errors,[])
 writeFileSync(resolve(folder,profile+"-browser.json"),JSON.stringify({
   build:report.build,cpu:os.cpus()[0].model,platform:os.platform(),os:os.release(),browser,
   profile,width,height,columns:["tick","frame","simulationMs","presentIntervalMs","wasmLinearBytes"],
   samples:"One frame per step. Summary excludes ticks 1 to 60 and the frame after each digest read.",
   ...check,alternate,resumed,summary},null,2)+"\n")
},{root:report.export,client,content:client,width,height,compact})
