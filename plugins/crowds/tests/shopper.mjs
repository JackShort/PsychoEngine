// Replay the actual sealed game. Inspect 7 bodies every tick and all published reservations.
import {readFileSync,writeFileSync} from "node:fs"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const dir=resolve(process.argv[2])
const read=name=>JSON.parse(readFileSync(resolve(dir,name+".json")))
const info=read("author"),rec=read("checkpoints")
const base=resolve(info.export,"app-"+info.build)
const data=name=>readFileSync(resolve(base,name))
const {initSync,Game}=await import(pathToFileURL(resolve(base,"player.js")).href)
initSync({module:data("player_bg.wasm")})
const g=new Game(data("world.json").toString(),data("orders.psbc"))
g.reset(rec.seed,0)
const names=Object.keys(info.preview.names)
const out={build:info.build,seed:rec.seed,package:info.lock.sha256,members:names.length,stuck:0,
  entered:[],gateOpen:[],timeline:[],slotEvents:[],wait:0,counterWait:0,maximumOccupied:0,minimumGap:100,arrivals:[],contactChecks:0,marks:{}}
const ever=new Map()
let grant=0,stamp="",admission=true
const recording=read("recording")
assert.equal(recording.inputs.length,0)
const count=recording.ticks
assert.equal(count,info.scenario.ticks)
for(let t=1;t<=count;t++){
 assert.equal(g.advance(1),t)
 const frame=JSON.parse(g.ledger()).play,s=frame.state
 const row=frame.extensions.crowds.components
 const points=[]
 let occupied=0
 for(const name of names){
  const person=row[name].Member,status=person.status
  assert.equal(person.tick,t)
  assert.equal(person.id,info.preview.names[name])
  if(status===11)out.stuck++
  if(status===9)occupied++
  const p=frame.physics.bodies[name].pose.translation
  for(const z of points){
   out.contactChecks++
   out.minimumGap=Math.min(out.minimumGap,Math.hypot(p[0]-z[0],p[2]-z[2])-.48)
  }
  points.push(p)
 }
 out.maximumOccupied=Math.max(out.maximumOccupied,occupied)
 assert(occupied<=3)
 assert.equal(s.rejected,0)
 if(t>1){
  const [a,b]=s.admission
  assert.equal(a.integrated,t-1)
  assert.equal(b.integrated,t-1)
  assert.equal(a.token,b.token)
  assert.equal(a.owner,b.owner)
  assert(!(a.grant&&b.grant))
  assert(!(a.inside&&b.inside))
  if(a.token!==grant){
   out.entered.push({tick:t-1,stream:a.owner,token:a.token})
   grant=a.token
  }
  if(a.open!==admission){out.gateOpen.push({tick:t-1,open:a.open,inside:a.inside});admission=a.open}
  out.wait=Math.max(out.wait,a.oldest,b.oldest)
 }
 if(t%6===0){
  const q=s.queues[0],ids=q.owners.filter(Boolean),tokens=q.tokens.filter(Boolean)
  assert(ids.length===new Set(ids).size&&tokens.length===new Set(tokens).size)
  assert(ids.length===tokens.length&&ids.length<=q.capacity&&q.capacity===3)
  assert(!(q.closed&q.occupied))
  for(let j=0;j<q.capacity;j++){
   const id=q.owners[j],token=q.tokens[j]
   assert.equal(!!id,!!token)
   if(!token)continue
   if(ever.has(token))assert.deepEqual(ever.get(token),[id,j])
   else ever.set(token,[id,j])
  }
  const shape=[...q.owners.slice(0,3),...q.tokens.slice(0,3),q.closed,q.occupied,q.waiting].join("/")
  if(stamp!==shape){
   out.slotEvents.push({tick:t-1,owners:q.owners.slice(0,3),tokens:q.tokens.slice(0,3),closed:q.closed,occupied:q.occupied,waiting:q.waiting})
   stamp=shape
  }
  out.counterWait=Math.max(out.counterWait,q.oldest)
 }
 if(t%60===0){
  const [a,b]=s.admission
  out.timeline.push([t-1,a.admitted,b.admitted,a.waiting,b.waiting,a.inside,b.inside,s.front?.arrived,s.rear?.arrived,s.served.length])
 }
 if(rec.marks[t]){
  out.marks[t]=g.digest()
  assert.equal(out.marks[t],rec.marks[t])
 }
 if(t===count){
  out.served=s.served
  out.orders=s.issued
  out.arrivals=points.map((p,j)=>Math.hypot(...p.map((x,i)=>x-info.scenario.counter.exit[j][i])))
 }
}
out.ticks=count
assert.equal(g.digest(),recording.digest)
assert.equal(Object.keys(out.marks).length,Object.keys(rec.marks).length)
assert.equal(out.wait,rec.summary.maximumWaiting)
assert.deepEqual(out.served,rec.counterReplay.served)
assert.equal(out.gateOpen.length,2)
assert(out.minimumGap>=-.001)
if(count>=1250){
 assert.equal(out.served.length,6)
 assert.equal(out.stuck,0)
 assert.equal(out.maximumOccupied,3)
 assert(out.arrivals.every(x=>x<.076))
 writeFileSync(resolve(dir,'walk-'+count+'.json'),JSON.stringify(out)+"\n")
}
console.log(count,out.wait,out.counterWait,out.stuck,out.minimumGap,out.served.length,out.maximumOccupied)
