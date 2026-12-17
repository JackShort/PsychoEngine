// Full public ledgers are consumed one at a time. Persist only the inspection slice.
import fs from "node:fs"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
import {createGzip} from "node:zlib"
import {finished} from "node:stream/promises"
import assert from "node:assert/strict"
import os from "node:os"
import {chart} from "./heatmap.mjs"
const path=resolve(process.argv[2])
const read=n=>JSON.parse(fs.readFileSync(resolve(path,n+".json")))
const report=read("author"),rec=read("recording")
const base=resolve(report.export,"app-"+report.build)
const {initSync,Game}=await import(pathToFileURL(resolve(base,"player.js")).href)
const file=name=>fs.readFileSync(resolve(base,name))
const wasm=initSync({module:file("player_bg.wasm")})
const g=new Game(file("world.json").toString(),file("orders.psbc"))
const trace=createGzip({level:3}),sink=fs.createWriteStream(resolve(path,"trace.ndjson.gz"))
trace.pipe(sink)
const scenario=report.scenario.scene
const result=read("final")
const initial=report.preview.names
const ids=Object.keys(initial)
const names=new Set(ids)
const halfway=Math.floor(rec.ticks/2),start=scenario==="arena"?100:halfway
const seen=new Map(),blocked=new Map(),crossings=new Map(),stalls=new Set()
const heat=new Map(),visits=[],states={},times=[],samples=[]
const columns=new Set()
let snapshot,checkpoint,inside
let wall=0,min=Infinity,deepest=0,contacts=0,dwell=0,soft=0,first=0,highest=0,oldest=0
let fixes=0,detour=0,occupiers=0,flagged=0
let height=[Infinity,-Infinity],clearance=Infinity
function snap(p){
 return JSON.stringify({people:p.extensions.crowds.components,queues:p.state.queues,orders:p.state.issued,
   occupancy:p.state.occupied,events:p.state.g?.events})
}
function digest(a){
 const x=a.slice().sort((a,b)=>a-b)
 const q=n=>x[Math.ceil(n*x.length)-1]
 return {n:a.length,p50:q(.5),p95:q(.95),p99:q(.99)}
}
try{
 g.reset(rec.seed,rec.seat)
 for(const c of rec.inputs)g.command(JSON.stringify(c))
 for(let tick=1;tick<=rec.ticks;tick++){
  const a=performance.now()
  g.advance(1)
  times.push(performance.now()-a)
  const p=JSON.parse(g.ledger()).play
  const s=p.state
  const members=p.extensions.crowds.components
  const frame=[],touched=new Set(),winner=new Set(),slots=new Set()
  for(const [index,name] of ids.entries()){
   const data=members[name].Member
   const pose=p.physics.bodies[name].pose
   const [x,y,z]=pose.translation
   const id=data.id
   assert.equal(initial[name],id)
   assert(!touched.has(id));touched.add(id)
   const role=data.group+"."+data.slot
   if(data.group&&data.slot){assert(!slots.has(role));slots.add(role)}
   const status=data.status
   const spec=report.scenario.groups[data.group-1]
   const r=spec.members?.[data.slot-1]?.radius||spec.radius||.27
   const last=seen.get(id)
   const record=[id,x,y,z,...pose.velocity,status]
   if(scenario==="procession"){
    if(Math.abs(z)<.3&&Math.abs(x)+r>.7251)wall++
    if(z>=0&&last&&last[2]<0){
     if(crossings.has(id))fixes++
     else crossings.set(id,tick)
    }
   }
   if(scenario==="arena"){
    if(tick>36&&tick<=217&&Math.abs(z)<.16&&Math.abs(x+4)<.90+r)wall++
    if(id===1)detour=Math.max(detour,x+4)
   }
   if(scenario==="aviary"){
    const obstacle=p.physics.bodies.glider.pose.translation
    clearance=Math.min(clearance,Math.hypot(x-obstacle[0],y-obstacle[1],z-obstacle[2])-.54-r)
   }
   if(scenario==="shoal"&&Math.abs(z)<.70)clearance=Math.min(clearance,Math.abs(x)-1.1-r)
   if(status===11)stalls.add(id)
   height=[Math.min(height[0],y),Math.max(height[1],y)]
   frame.push(record)
   const cell=Math.floor(x)+","+Math.floor(z)
   const row=heat.get(cell)||[0,0,0,0,0]
   row[0]++;row[1]+=Math.hypot(...pose.velocity);row[2]+=pose.velocity[0];row[3]+=pose.velocity[2]
   if([3,5,8,10,13,17].includes(status))row[4]++
   heat.set(cell,row)
   states[status]=(states[status]||0)+1
   seen.set(id,[x,y,z])
   for(let j=0;j<index;j++){
    const [other,xx,yy,zz]=frame[j]
    const binding=members[ids[j]].Member
    const otherSpec=report.scenario.groups[binding.group-1]
    const radius=otherSpec.members?.[binding.slot-1]?.radius||otherSpec.radius||.27
    const gap=Math.hypot(xx-x,yy-y,zz-z)-radius-r
    min=Math.min(min,gap)
    if(gap<-.001){contacts++;deepest=Math.max(deepest,-gap)}
    if(gap<.1)soft++
   }
  }
  for(const q of s.queues||[]){
   assert(q.owners.filter(Boolean).length<=q.capacity)
   oldest=Math.max(oldest,q.oldest)
   for(let i=0;i<q.capacity;i++){
    const id=q.owners[i],token=q.tokens[i]
    if(!id){assert(!token);continue}
    assert(!winner.has(id)&&token>0);winner.add(id)
    if(q.occupied&(1<<i))occupiers++
    const key=blocked.get(token)
    if(key===undefined)blocked.set(token,id)
    else assert.equal(key,id)
   }
  }
  if(s.g&&s.queried===tick-1){
   assert.equal(s.g.states.reduce((a,b)=>a+b,0),s.g.members)
   columns.add(s.g.columns)
   samples.push([tick,s.active,s.arrived,s.waiting,s.g.columns,s.g.crossings,s.g.truncated,s.g.checks,s.g.conflicts,s.g.oldest])
  }
  highest=Math.max(highest,s.occupied||0)
  if(!first&&s.first)first=s.first
  if(tick===start){snapshot=g.save();inside=snap(p);checkpoint=g.digest()}
  trace.write(JSON.stringify({tick,frame,actor:s.queried===tick-1?s.t:null,queues:tick%6===0?s.queues:null})+"\n")
 }
 trace.end()
 await finished(sink)
 const final=g.digest()
 assert.equal(final,rec.digest)
 g.seek(start)
 assert.equal(g.digest(),checkpoint)
 g.restore(snapshot)
 assert.equal(g.digest(),checkpoint)
 assert.equal(snap(JSON.parse(g.ledger()).play),inside)
 g.advance(rec.ticks-start)
 assert.equal(g.digest(),final)
 if(scenario==="procession"){
  assert.equal(wall,0);const completion=ids.length-(report.scenario.denied||0)
  assert.equal(crossings.size,completion);assert(columns.has(2)&&columns.has(5))
  assert(result.g.done&&result.g.restored===completion&&result.arrived===completion)
  if(report.scenario.denied)assert(result.t.status===16&&result.t.id===1&&!crossings.has(1))
 }
 if(scenario==="arena"){assert.equal(highest,12);assert(detour>1.2);assert.equal(wall,0)}
 if(scenario==="market")assert.equal(highest,3)
 if(scenario==="walkers"){
  assert.equal(result.arrived,8);assert.equal(result.supported,8)
  assert(result.stepped>=8&&height[1]>1.05&&height[0]>.89)
 }
 const rolled={build:report.build,seed:rec.seed,scenario,agents:ids.length,steps:rec.ticks,first,
  final,restored:start,checkpoint,states,columns:[...columns],wall,detour,
  minGapM:min,hardContactPairTicks:contacts,deepestM:deepest,softSpacingPairTicks:soft,
  heightRangeM:height,minimumObstacleClearanceM:clearance,stalls:[...stalls],repeatedCrossings:fixes,
  passage:Object.fromEntries(crossings),sustainedPerSecond:crossings.size?crossings.size*60/
    (Math.max(...crossings.values())-Math.min(...crossings.values())+1):0,
  tokens:Object.fromEntries(blocked),occupiedSamples:occupiers,highestOccupied:highest,oldestWaitTicks:oldest,
  series:["tick","active","arrived","waiting","columns","crossings","truncated","checks","conflicts","oldest"],
  samples,timingMs:digest(times.slice(30)),linearBytes:wasm.memory.buffer.byteLength,cpu:os.cpus()[0].model,
  rssHighWaterKB:process.resourceUsage().maxRSS}
 fs.writeFileSync(resolve(path,"assessment.json"),JSON.stringify(rolled,null,2)+"\n")
 const cells=[...heat.entries()].map(([k,[n,v,x,z,w]])=>[...k.split(",").map(Number),n/rec.ticks,v/n,x/n,z/n,w/60])
 fs.writeFileSync(resolve(path,"density.json"),JSON.stringify({columns:["floorX","floorZ","meanCountM2","meanSpeedMps","eastMps","northMps","totalWaitSeconds"],
  projection:"Orthographic XZ, one metre square, all elevations",cells})+"\n")
 fs.writeFileSync(resolve(path,"density.svg"),chart(report.scenario.title,cells,ids.length,rec.ticks/60))
 console.log("Restored",start,"and validated",seen.size,"identities",final)
} finally{g.free()}
