// Offline, unjittered one-sample coverage pass at the exact game cuts. Beauty and profiling use browser.mjs.
import {readFileSync,writeFileSync} from "node:fs"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const dir=resolve(process.argv[2])
const read=name=>JSON.parse(readFileSync(resolve(dir,name+".json")))
const report=read("author"),rec=read("recording")
const client="app-"+report.build,compact=process.env.PROFILE==="compact"
const width=Number(process.env.W||1280),height=Number(process.env.H||750)
const {captures,ambient=0,logical,prepare}=report.scenario
assert(prepare.filter(item=>item.method==="stream"||item.method==="audience").every(item=>item.args.filmIds),"Use an explicitly instrumented district recipe")
await fixture(async(page,errors)=>{
 const data=await page.evaluate(async({rec,width,height,captures,ambient,logical})=>{
  for(const p of meta.pages.slice(1))await load(p.id)
  r.filmStart(2048)
  const report=JSON.parse(r.report())
  if(report.internal.some((n,i)=>n!==[width,height,width,height][i]))throw Error("Unavailable resolution")
  g.reset(rec.seed,rec.seat)
  for(const c of rec.inputs)g.command(JSON.stringify(c))
  for(let tick=0;tick<=rec.ticks;tick++){
   if(tick&&g.advance(1)!==tick)throw Error("Interrupted replay")
   r.filmKey(g)
  }
  if(g.digest()!==rec.digest)throw Error("Replay mismatched")
  const rows=[]
  for(const tick of captures){
   if(g.seek(tick)!==tick)throw Error("Cannot reach capture")
   const digest=g.digest(),cam=JSON.parse(g.hud()).play.camera
   const opts={...cam,scale:1,alpha:1,clearGi:true,cut:true,effects:false,jitter:false,seconds:tick/60}
   if(!r.draw(g,JSON.stringify(opts)))throw Error("Missing frame")
   const packages=JSON.parse(r.report()).extensions.packages
   const pass=packages.flatMap(p=>p.passes).find(row=>row.name==="plugin.crowds.distant")
   const submitted=pass?.submittedInstances
   if(!pass||!Number.isInteger(submitted)||pass.submittedVertices!==6*submitted)
     throw Error("Missing or inconsistent distant draw counters")
   r.filmSample(1,true,false)
   const count=new Uint32Array(15001)
   let pixels=0
   for(let start=0;start<height;start+=16){
    const raw=await r.filmPixels(start,Math.min(16,height-start))
    const a=new Float32Array(raw.buffer,raw.byteOffset,raw.byteLength/4)
    for(let i=0;i<a.length;i+=4){
     if(a[i+2]!==3.25)continue
     const lo=(a[i]-1)*256,hi=(a[i+1]-2)*128
     if(!Number.isInteger(lo)||!Number.isInteger(hi)||lo<0||lo>=128||hi<0)continue
     const id=lo+128*hi
     if(!id||id>5000+ambient||id>logical&&id<=5000)continue
     pixels++
     count[id]++
    }
   }
   if(g.digest()!==digest)throw Error("Drawing altered the state")
   rows.push({tick,digest,cam,submitted,vertices:pass.submittedVertices,visibleLogical:count.slice(1,5001).filter(Boolean).length,
    visibleCosmetic:count.slice(5001).filter(Boolean).length,pixels,
    atLeast4px:count.filter(n=>n>=4).length,
    bins:Array.from(count.entries()).filter(([id,n])=>n>0)})
  }
  return {device:report.device,rows}
 },{rec,width,height,captures,ambient,logical})
 assert.deepEqual(errors,[])
 for(const {tick,visibleCosmetic,visibleLogical,pixels,submitted} of data.rows){
  assert.equal(submitted%4,0)
  assert(submitted<=4*Math.ceil(((logical||0)+ambient)/4))
  assert(visibleLogical+visibleCosmetic<=submitted)
  console.log(tick,{visibleCosmetic,visibleLogical,pixels})
  assert(pixels>0)
 }
 writeFileSync(resolve(dir,"visibility.json"),JSON.stringify({
   build:report.build,width,height,compact,capacity:15000,submitted:Math.max(...data.rows.map(row=>row.submitted)),active:{logical,ambient},
   method:"Unjittered one-sample film with opt-in raw RGB IDs, post-depth-test, ≥1 surviving pixel",
   ...data})+"\n")
},{root:report.export,client,content:client,width,height,compact})
