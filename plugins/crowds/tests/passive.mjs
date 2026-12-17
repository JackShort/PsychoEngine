// Compare the controller's trajectory with and without Crowds in one process.
// Only the supplied local exports are read. Preserve just times and digests.
import fs from "node:fs"
import os from "node:os"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const dir=resolve(process.argv[2])
const read=name=>JSON.parse(fs.readFileSync(resolve(dir,name+".json")))
const report=read("native"),rec=read("recording")
assert(report.control,"Use tests/banners.py with --control --export")
async function player(build){
 const base=resolve(build.export,"app-"+build.build)
 const {initSync,Game}=await import(pathToFileURL(resolve(base,"player.js")))
 const file=name=>fs.readFileSync(resolve(base,name))
 const wasm=initSync({module:file("player_bg.wasm")})
 const game=new Game(file("world.json").toString(),file("orders.psbc"))
 game.reset(rec.seed,rec.seat)
 for(const c of rec.inputs)game.command(JSON.stringify(c))
 return {wasm,game,build:build.build,steps:[]}
}
function stats(values){
 const a=values.slice().sort((x,y)=>x-y)
 const pct=f=>a[Math.ceil(f*a.length)-1]
 return {samples:a.length,p50:pct(.5),p95:pct(.95),p99:pct(.99),maximum:pct(1)}
}
const a=await player(report.control),b=await player(report)
const comparison=[]
let newest=0,oldest=0
for(let tick=1;tick<=rec.ticks;tick++){
 for(const run of tick%2?[a,b]:[b,a]){
  const start=performance.now()
  run.game.advance(1)
  const cost=performance.now()-start
  if(tick>24)run.steps.push(cost)
  assert.equal(run.game.tick(),tick)
 }
 if(tick===rec.ticks||tick===1||tick%12===0){
  const original=JSON.parse(a.game.ledger()),live=JSON.parse(b.game.ledger())
  for(const key of ["units","groups","sides","orders","result","eliminated"]){
    assert.equal(JSON.stringify(original[key])===JSON.stringify(live[key]),true,key+" diverged at "+tick)
  }
  let updates=0
  for(const x of report.summary){
   const m=live.passive.extensions.crowds.components[x.entity].Member
   assert.equal(m.id,x.id);assert.equal(m.partner,x.partner)
   const age=tick-m.tick
   assert(age>=0&&age<(report.stride||1))
   if(age===0)updates++
   oldest=Math.max(oldest,age)
  }
  newest=Math.max(newest,tick>1?updates:0)
  comparison.push([tick,a.game.digest(),b.game.digest(),updates])
 }
}
assert.equal(b.game.digest(),rec.digest)
const measure=run=>({build:run.build,ticksMs:stats(run.steps),linearBytes:run.wasm.memory.buffer.byteLength})
const data={seed:rec.seed,hardware:os.cpus()[0].model,os:os.release(),node:process.version,
 controller:measure(a),observed:measure(b),stride:report.stride,oldest,peakAfterStartup:newest,
 overheadMs:stats(b.steps.map((v,i)=>v-a.steps[i])),comparison}
console.log("Control",data.controller,"Observed",data.observed,"Overhead",data.overheadMs)
fs.writeFileSync(resolve(dir,"paired.json"),JSON.stringify(data,null,2)+"\n")
a.game.free();b.game.free()
