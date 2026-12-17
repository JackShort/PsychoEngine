// Observe the actual shipping Wasm, once directly and once through the live
// window/trace code. The optional Chromium path uses a CPU-only blank page.
import fs from "node:fs"
import path from "node:path"
import crypto from "node:crypto"
import assert from "node:assert/strict"
import {pathToFileURL} from "node:url"
import {gunzipSync} from "node:zlib"
import {profileWindow} from "../tools/live/window.mjs"

const [base,file,mode]=process.argv.slice(2)
const record=JSON.parse(fs.readFileSync(file))
const read=name=>fs.readFileSync(path.join(base,name))
const hash=crypto.createHash("sha256").update(read("player_bg.wasm")).digest("hex")

async function observe({data,record,url}){
  const {Game,default:initialize}=await import(url)
  if(!data){
    const read=async name=>new Uint8Array(await (await fetch("./"+name)).arrayBuffer())
    data={world:new TextDecoder().decode(await read("world.json")),code:await read("orders.psbc"),
          wasm:await read("player_bg.wasm")}
  }
  await initialize({module_or_path:await WebAssembly.compile(data.wasm)})
  function make(){
    const g=new Game(data.world,data.code)
    g.reset(record.seed,record.seat)
    for(const command of record.inputs)g.command(JSON.stringify(command))
    return g
  }
  const plain=make(),measured=make()
  measured.instrument(true)
  const history={frames:[],tickTimes:[],inputs:[],gpu:[],layout:[],allocations:[],marks:[]}
  for(let tick=0;tick<=record.ticks;tick++){
    if(tick){
      plain.advance(1)
      const start=performance.now()
      measured.advance_profiled(1)
      const stop=performance.now()
      const span=Array.from(measured.tick_spans())
      const {rows,...instrumentation}=JSON.parse(measured.metric_samples())
      if(span.length!==8||span[0]!==tick||!rows.length||instrumentation.dropped)throw Error("Missing marks at "+tick)
      history.frames.push({frame:tick,gpuFrame:tick,run:"instrumentation",tick,prior:tick-1,
        frameStart:start,workerDurationMs:stop-start,simulationMs:stop-start,
        arrival:stop,renderOpportunity:stop,instrumentation})
      history.tickTimes.push({frame:tick,timing:span})
      history.marks.push(...rows.map(row=>({...row,frame:tick})))
    }
    for(const key of ["save","ledger","receipts","events"]){
      if(measured[key](0)!==plain[key](0))throw Error("Observation altered "+key+" on "+tick)
    }
  }
  if(JSON.parse(plain.metric_samples()).stored)throw Error("Disabled session retained samples")
  const digest=measured.digest()
  plain.free()
  measured.free()
  return {history,digest}
}

let result,runtime=process.version
if(mode==="browser"){
  const {serve,openGPU,observe:watch}=await import("./harness.mjs")
  const server=await serve(base,{fixture:true})
  let browser
  try{
    browser=await openGPU({args:["--disable-gpu"]})
    runtime=browser.version()
    const page=await browser.newPage()
    const errors=watch(page)
    await page.goto(server.url)
    result=await page.evaluate(observe,{record,url:server.url+"player.js"})
    assert.deepEqual(errors,[])
  }finally{
    await browser?.close()
    await server.close()
  }
}else{
  result=await observe({record,url:pathToFileURL(path.resolve(base,"player.js")).href,
    data:{world:read("world.json").toString(),code:read("orders.psbc"),wasm:read("player_bg.wasm")}})
}

const {history,digest}=result
assert.equal(digest,record.digest)
if(process.argv[5]==="views"){
  // The view fixture verifies these receipts against its paired native calls.
  await new Promise(resolve=>process.stdout.write(JSON.stringify({
    digest,wasm:hash,runtime,marks:history.marks
  })+"\n",resolve))
  process.exit(0)
}
const args={spike:"gauge.world.visits",radius:4,raw:true}
const report=profileWindow(history,args)
assert.equal(report.window.center,24)
assert.equal(report.metrics["self.world.sample"].count,9)
assert.equal(report.metrics["selfModule.traffic"].count,9)
assert.equal(report.metrics["counter.world.buckets"].delta,18)
assert.equal(report.metrics["span.traffic.move"].count,18)
assert.equal(report.measured.markerErrors,0)
assert.equal(report.measured.markerExpiry,0)
const compressed=profileWindow(history,args,true,{build:hash})
const trace=JSON.parse(gunzipSync(Buffer.from(compressed.gzip,"base64")))
const script=trace.traceEvents.filter(e=>e.cat==="script")
const move=script.find(x=>x.name==="move"&&x.args.owner==="west/drive")
assert.ok(move)
const parent=script.find(x=>x.args.call===move.args.call&&x.args.id===move.args.parent)
assert.equal(parent.name,"group")
assert.ok(parent.args.shared)
assert.ok(parent.args.selfMs>=0)
assert.equal(parent.args.owner,"batch")
assert.equal(parent.args.parent,0)
assert.equal(script.filter(x=>x.name==="move").length,18)
assert.equal(trace.metadata.window.center,24)
assert.ok(script.indexOf(parent)<script.indexOf(move))
const byCall=new Map()
for(const e of script){
  const a=e.args
  if(a.parent!=null){
    const parent=byCall.get(a.call+"/"+a.parent)
    assert.ok(parent&&parent.ts<=e.ts&&parent.ts+parent.dur>=e.ts+e.dur)
  }
  byCall.set(a.call+"/"+a.id,e)
}
for(const actor of ["east","west"]){
  assert.ok(trace.traceEvents.some(e=>e.ph==="C"&&e.name==="traffic.speed ["+actor+"/drive] (m/s)"))
}
console.log(JSON.stringify({digest,hash,mode,runtime,states:record.ticks+1,
                           marks:history.marks.length,events:compressed.events}))
