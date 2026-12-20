// Analyze the authorized local export. No project assets or screenshots belong in this package.
import fs from "node:fs"
import os from "node:os"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const dir=resolve(process.argv[2])
const read=name=>JSON.parse(fs.readFileSync(resolve(dir,name+".json")))
const report=read("native"),rec=read("recording")
const client="app-"+report.build,compact=process.env.PROFILE==="compact"
const width=compact?1280:1920,height=compact?720:1080
const fast=process.argv.includes("--captures")
const roster=report.summary,people=roster.filter(x=>x.kind==="human")
const mounts=roster.filter(x=>x.kind==="horse")
assert.equal(people.length,200);assert.equal(mounts.length,40)
function distribution(a){
 const numbers=a.filter(Number.isFinite).sort((x,y)=>x-y)
 const q=f=>numbers[Math.ceil(numbers.length*f)-1]??null
 return {count:numbers.length,p50:q(.5),p95:q(.95),p99:q(.99),max:q(1)}
}
function cacheKey(){return report.build+"-"+rec.digest}
let peak,route=[]
const scan=resolve(dir,"roster-scan.json")
if(fs.existsSync(scan)&&JSON.parse(fs.readFileSync(scan)).key===cacheKey()){
 const prior=JSON.parse(fs.readFileSync(scan));route=prior.route;peak=prior.peak
}else{
const base=resolve(report.export,client)
const {initSync,Game}=await import(pathToFileURL(resolve(base,"player.js")))
const file=name=>fs.readFileSync(resolve(base,name))
initSync({module:file("player_bg.wasm")})
const sim=new Game(file("world.json").toString(),file("orders.psbc"))
sim.reset(rec.seed,rec.seat)
for(const c of rec.inputs)sim.command(JSON.stringify(c))
// Scan before profiling. Choose the first maximum number of inter-group
// neighbours within 4 m; the local framing target maximizes this count too.
const start=read("roster-1"),end=read("roster-"+rec.ticks)
for(let t=1;t<=rec.ticks;t++){
 sim.advance(1)
 if(t%12&&t!==rec.ticks&&t!==1)continue
 const state=JSON.parse(sim.ledger())
 const v=people.map(row=>{
  // The battle ledger encodes [X,Z] in centimetres. play.actors supplies
  // world-space Y in metres. Interpolate only the camera height estimate.
  const [x,z]=state.units[row.tag-1].p
  const last=end[row.entity].translation,first=start[row.entity].translation
  if(t===1||t===rec.ticks){
    const expected=t===1?first:last
    assert(Math.hypot(expected[0]-x*.01,expected[2]-z*.01)<.001)
  }
  return [x*.01,first[1]+(last[1]-first[1])*(t-1)/(rec.ticks-1),z*.01]
 }),density=new Uint16Array(people.length)
 let pairs=0
 for(let i=1;i<v.length;i++)for(let j=0;j<i;j++){
   if(people[i].group===people[j].group)continue
   const a=v[i],b=v[j],dx=a[0]-b[0],dz=a[2]-b[2]
   if(dx*dx+dz*dz<16){density[i]++;density[j]++;pairs++}
 }
 const top=density.indexOf(Math.max(...density)),target=v[top]
 const rider=people.filter(x=>x.partner).sort((a,b)=>{
  const d=n=>Math.hypot(...v[n.tag-1].map((x,k)=>x-target[k]))
  return d(a)-d(b)||a.id-b.id
 })[0]
 const current={tick:t,pairs,count:density[top],actor:people[top].tag,point:target,
  rider:rider.tag,mount:roster.find(x=>x.id===rider.partner).tag,root:v[rider.tag-1]}
 route.push(current)
 if(!peak||current.pairs>peak.pairs)peak=current
}
assert.equal(sim.digest(),rec.digest)
assert(peak.pairs>0,"Choose a longer recording for inter-group proximity")
sim.free()
fs.writeFileSync(scan,JSON.stringify({key:cacheKey(),route,peak}))
}
const [x,y,z]=peak.point,[a,b,c]=peak.root
const inv=1/Math.max(Math.hypot(a,c),1)
const high={eye:[0,86,78],target:[0,1,0],fov:61}
const close={eye:[x+11,y+10,z+10],target:[x,y+.8,z],fov:54}
const mounted={eye:[a+(3.7*c-3.7*a)*inv,b+2.2,c-(3.7*c+3.7*a)*inv],target:[a,b+1.6,c],fov:44}
const marks=[["overview",Math.min(24,peak.tick),high],["gathering",peak.tick,close],
 ["mounted",peak.tick,mounted],["return",rec.ticks,high]]
console.log("Densest sample",peak)
await fixture(async(page,errors)=>{
 const data={browser:page.context().browser().version(),build:report.build,lock:report.lock,
   hardware:os.cpus()[0].model,loadAverage:os.loadavg(),cores:os.cpus().length,os:os.release(),width,height,compact,fast,
   seed:rec.seed,seconds:rec.ticks/60,marks:{},samples:[],gpu:[],route,peak}
 await page.evaluate(async({rec,high})=>{
   for(const p of meta.pages.slice(1))await load(p.id)
   g.reset(rec.seed,rec.seat)
   for(const c of rec.inputs)g.command(JSON.stringify(c))
   await draw({...high,seconds:0,cut:true,alpha:1},14)
 },{rec,high})
 for(const [name,t,camera] of marks){
  const row=await page.evaluate(async({t,camera,roster,fast,frames,stride})=>{
   const samples=[],gpu=[],digests={}
   const first=r.frame_number()+1
   function drain(){
    const a=r.timings()
    for(let j=0;j<a.length;j+=12)gpu.push(Array.from(a.slice(j,j+12)))
   }
   drain()
   let stamp=performance.now()
   while(g.tick()<t){
    const before=g.tick(),begin=performance.now()
    g.advance(1)
    const end=performance.now()
    if(g.tick()!==before+1)throw Error("Simulation stalled at "+before)
    if(frames[g.tick()])digests[g.tick()]=g.digest()
    if(!fast){
     await draw({...camera,alpha:1,seconds:g.tick()/60,cut:r.frame_number()<first},1)
     const now=performance.now()
     samples.push([g.tick(),r.frame_number(),end-begin,now-stamp,wasm.memory.buffer.byteLength])
     stamp=now
    }
    drain()
   }
   const last=r.frame_number(),digest=g.digest()
   const ledger=JSON.parse(g.ledger()).passive.extensions.crowds.components
   const ids=[],links=[]
   for(const x of roster){
    const member=ledger[x.entity]?.Member
    if(!member||member.owner!==2||member.tick<1||member.tick>t||t-member.tick>=stride||["id","slot","partner","group"].some(k=>member[k]!==x[k]))
      throw Error("Identity mismatch "+x.entity+" at "+t)
    ids.push(member.id)
    if(member.partner)links.push([member.id,member.partner])
   }
   // Diagnostic ID readback follows profiling. It is excluded from steady timings.
   await draw({...camera,audit:true,jitter:false,cut:true,clearGi:true,alpha:1,seconds:t/60},5)
   drain()
   const gfx=JSON.parse(r.report()),cast=gfx.cast
   const tags=new Set(roster.map(x=>x.tag))
   const visible={}
   await draw({...camera,debug:4,audit:true,jitter:false,alpha:1,seconds:t/60},1)
   for(const tag of await r.objectIds())if(tags.has(tag))visible[tag]=(visible[tag]||0)+1
   await draw({...camera,debug:0,jitter:false,alpha:1,seconds:t/60},3)
   if(g.digest()!==digest)throw Error("Camera changed simulation")
   return {first,last,digest,digests,camera,tick:t,ids,links,visible,tiers:cast.tiers,
      people:cast.soldiers,mounts:cast.mounts,seatDriftM:cast.seatDriftM,internal:gfx.internal,
      actors:cast.actors.map(a=>({tag:a.tag,status:a.status,tier:a.tier})),
      memory:gfx.memoryEstimate,device:gfx.device,samples,gpu:gpu.filter(a=>a[0]>=first&&a[0]<=last)}
  },{t,camera,roster,fast,frames:report.frames,stride:report.stride||1})
  for(const [tick,d] of Object.entries(row.digests))assert.equal(d,report.frames[tick])
  assert.equal(new Set(row.ids).size,240);assert.equal(row.links.length,80)
  assert.equal(row.people,200);assert.equal(row.mounts,40)
  const submitted=new Set(row.actors.filter(a=>a.status==="submitted").map(a=>a.tag))
  row.counts={}
  for(const [kind,list] of [["human",people],["horse",mounts]]){
   row.counts[kind]={bound:list.length,submitted:kind==="human"?list.filter(x=>submitted.has(x.tag)).length:null,
     pairedRiderSubmitted:kind==="horse"?list.filter(x=>submitted.has(roster[x.partner-1].tag)).length:null,
     visible:list.filter(x=>row.visible[x.tag]).length}
  }
  console.log(name,t,row.counts,row.tiers)
  data.samples.push(...row.samples.slice(1));data.gpu.push(...row.gpu)
  delete row.samples;delete row.gpu
  data.marks[name]=row
  await page.screenshot({path:resolve(dir,name+(compact?"-compact":"")+".png")})
 }
 assert.equal(data.marks.return.digest,rec.digest)
 assert.equal(data.marks.mounted.digest,data.marks.gathering.digest)
 assert.deepEqual(errors,[])
 const rows=data.samples.filter(a=>a[0]>24)
 data.metrics={simulationMs:distribution(rows.map(s=>s[2])),frameMs:distribution(rows.map(s=>s[3])),
  gpuMs:distribution(data.gpu.map(s=>s[1])),linearBytes:Math.max(0,...rows.map(s=>s[4]))}
 const limits=compact?[35,50,5,24,128]:[18,25,3,12,192]
 const m=data.metrics
 if(!fast)data.checks={memory:Math.max(...Object.values(data.marks).map(v=>v.memory))<=1048576*(compact?192:384),
   frame:m.frameMs.p95<=limits[0]&&m.frameMs.p99<=limits[1],
  tick:m.simulationMs.p95<=limits[2],gpu:m.gpuMs.count?m.gpuMs.p95<=limits[3]:null,
  linear:m.linearBytes<=1048576*limits[4]}
 console.log("Replay matched",data.metrics,data.checks)
 fs.writeFileSync(resolve(dir,"camera"+(compact?"-compact":"")+(fast?"-captures":"")+".json"),JSON.stringify(data)+"\n")
 const pilot=data.marks.mounted.visible
 assert(pilot[peak.rider]&&pilot[peak.mount],"Mounted camera must show both IDs")
},{root:report.export,client,content:client,width,height,compact})
