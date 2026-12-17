// Read every contact from the exported guest, keep full traces gzip compressed.
// Timing covers simulation step only. Ledger and capture overhead is separate.
import fs from "node:fs"
import os from "node:os"
import {createGzip} from "node:zlib"
import {finished} from "node:stream/promises"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const folder=resolve(process.argv[2])
const read=n=>JSON.parse(fs.readFileSync(resolve(folder,n+".json")))
const report=read("author"),rec=read("recording")
const base=resolve(report.export,"app-"+report.build)
const {initSync,Game}=await import(pathToFileURL(resolve(base,"player.js")).href)
const file=name=>fs.readFileSync(resolve(base,name))
const wasm=initSync({module:file("player_bg.wasm")})
const g=new Game(file("world.json").toString(),file("orders.psbc"))
const stream=createGzip({level:2})
const sink=fs.createWriteStream(resolve(folder,"contacts.ndjson.gz"))
stream.pipe(sink)
const stats=Array.from({length:16},()=>({assisted:[0,0,0,0],peaks:[0,0,0,0],lockedTicks:0,stopped:null,
  minContacts:12,maxContacts:0,wheelChecks:0,peakLoadN:0,endLoadsN:[],events:[],lastSequence:0,
  airtimeS:0,landingNs:0,steeringDeltaRad:0,highestM:0,distM:0,minGrip:null}))
const timings=[]
let proof
try{
 g.reset(rec.seed,rec.seat)
 for(const c of rec.inputs)g.command(JSON.stringify(c))
 for(let t=1;t<=rec.ticks;t++){
  const start=performance.now()
  g.advance(1)
  timings.push(performance.now()-start)
  const p=JSON.parse(g.ledger()).play
  const rows={}
  for(let i=0;i<16;i++){
   const id="v"+i,body=p.physics.bodies[id].pose,r=stats[i]
   assert(body.enabled&&!body.sleeping)
   const state=p.extensions?.vehicles?.components[id]
   const v=state?.Vehicle
   if(report.plain){assert(!v);rows[id]={body};continue}
   assert(v.ready&&v.tick===t&&v.resultTick===t)
   const speed=v.kinematics[0]
   if(i>=1&&i<=4&&speed<=.1&&r.stopped===null){
     r.stopped={tick:t,distanceM:-body.translation[2]}
   }
   const wheel=[]
   let locked=false,contacts=0,total=0
   for(let j=0;j<v.count;j++){
     const [fx,fy,n,grip]=v.forces[j]
     assert(n>=0&&Math.hypot(fx,fy)<=grip+.01)
     const [travel,steer,spin]=v.wheels[j]
     const [rest,stroke]=v.struts[j]
     assert(travel<=rest+.00001&&travel>=rest-stroke-.00001)
     const support=v.support[j],wetness=state.Ground.condition[j]
     if(i===2||i===4)assert.equal(wetness,1)
     if(support){
       contacts++
       assert(Math.abs(Math.hypot(...v.normals[j])-1)<.0001)
     }else{
       assert.equal(n,0)
     }
     if(n>100&&speed>2){
       r.minGrip=Math.min(r.minGrip??Infinity,grip/n)
       if(Math.abs(spin)<.15)locked=true
     }
     total+=n
     wheel.push([state.Ground.ids[j],support,v.points[j],v.normals[j],v.wheels[j],
       v.forces[j],v.slip[j],v.torques[j],wetness,v.material[j],v.contactSpeed[j]])
     r.wheelChecks++
   }
   assert.equal(v.contacts,contacts)
   if(v.count>=2)r.steeringDeltaRad=Math.max(r.steeringDeltaRad,
            Math.abs(Math.abs(v.wheels[1][1])-Math.abs(v.wheels[0][1])))
   r.peakLoadN=Math.max(r.peakLoadN,total)
   if(t>rec.ticks-60)r.endLoadsN.push(total)
   if(locked)r.lockedTicks++
   r.peakTravelM=Math.max(r.peakTravelM||0,...v.wheels.slice(0,v.count).map((a,j)=>v.struts[j][0]-a[0]))
   r.highestM=Math.max(r.highestM,body.translation[1])
   r.airtimeS=Math.max(r.airtimeS,v.landing[0])
   r.landingNs=Math.max(r.landingNs,v.landing[1])
   for(let j=0;j<4;j++){
     if(v.assisted[j]>.0001)r.assisted[j]++
     r.peaks[j]=Math.max(r.peaks[j],v.assisted[j])
   }
   r.minContacts=Math.min(r.minContacts,contacts)
   r.maxContacts=Math.max(r.maxContacts,contacts)
   while(r.lastSequence<v.sequence){
      const event=v.events[r.lastSequence%16]
      assert.equal(event[0],++r.lastSequence)
      assert.equal(event[3],t)
      r.events.push(event)
   }
   r.distM=-body.translation[2]
   r.speedMps=speed
   r.terminalM=body.translation
   r.gear=state.Drive?.gear
   rows[id]={body,wheel,controls:v.controls,assists:v.assisted,landing:v.landing,
      sequence:v.sequence,gear:r.gear,parts:state.Parts?.force.slice(0,state.Parts.count)}
  }
  stream.write(JSON.stringify({tick:t,rows})+"\n")
 }
 stream.end()
 await finished(sink)
 assert.equal(g.digest(),rec.digest)
 function summary(a){
   const sorted=a.slice().sort((a,b)=>a-b),q=f=>sorted[Math.max(0,Math.ceil(f*a.length)-1)]
   return {n:a.length,p50:q(.50),p95:q(.95),p99:q(.99),max:q(1),over50:a.filter(x=>x>50).length}
 }
 for(const r of stats){
   r.lastSecondN=r.endLoadsN.reduce((a,b)=>a+b,0)/60
   delete r.endLoadsN
   r.lockedSeconds=r.lockedTicks/60
 }
 proof={node:process.version,cpu:os.cpus()[0].model,os:os.release(),build:report.build,
    digest:g.digest(),wasmBytes:wasm.memory.buffer.byteLength,stats,
    ticksMs:timings,warmMs:summary(timings.slice(60)),rssHighWaterKB:process.resourceUsage().maxRSS,
    schema:["id","support","point","normal","state","force","slip","torque","wetness","material","contactSpeed"]}
 fs.writeFileSync(resolve(folder,"assessment.json"),JSON.stringify(proof,null,2)+"\n")
 console.log("Wasm CPU",proof.warmMs,"linear bytes",proof.wasmBytes)
}finally{g.free()}
if(!report.plain){
 assert(Math.abs(stats[0].lastSecondN-9810)<196.2)
 assert.equal(stats[0].minContacts,4)
 for(const i of [1,2,3,4])assert(stats[i].stopped&&Math.abs(stats[i].speedMps)<.05)
 for(const i of [1,2]){
   assert(stats[i].assisted[0]>0&&!stats[i+2].assisted[0])
   assert(stats[i].lockedTicks<stats[i+2].lockedTicks)
 }
 assert(stats[2].stopped.distanceM>1.3*stats[1].stopped.distanceM)
 assert(stats[5].assisted[1]>0&&!stats[6].assisted[1])
 assert(stats[7].assisted[2]>0&&!stats[8].assisted[2])
 assert(stats[7].steeringDeltaRad>.01)
 assert(stats[9].assisted[3]>0)
 assert.equal(stats[10].maxContacts,10)
 assert.equal(stats[11].maxContacts,0)
 assert(Math.abs(stats[11].speedMps+rec.ticks/-60)<.01)
 assert(stats[12].highestM>1.8&&stats[12].airtimeS>.2&&stats[12].landingNs>0)
 assert(stats[12].events.some(row=>row[1]===1)&&stats[12].events.some(row=>row[1]===2))
 assert(stats[13].gear>=3&&stats[14].gear===2)
 assert(Math.abs(stats[15].terminalM[1]-1.3)<.1)
}
