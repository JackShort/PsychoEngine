// Compare two trusted delivery exports on an identical public player. Run
// untouched release clocks separately from ledger hashing and attribution.
import assert from "node:assert/strict"
import {readFileSync,writeFileSync} from "node:fs"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
import {createHash} from "node:crypto"
import {cpus,arch,release,platform,loadavg} from "node:os"

const [out,before,after,cycles="6"]=process.argv.slice(2)
const rounds=Number(cycles)
assert.ok(after&&Number.isInteger(rounds)&&rounds>=0&&rounds%2===0,
  "node tests/compare.mjs OUTPUT PREVIOUS_DELIVERY NEW_DELIVERY [EVEN_ROUNDS]")
const hash=b=>createHash("sha256").update(b).digest("hex")

function load(root){
  const route=JSON.parse(readFileSync(join(root,"route.json")))
  assert.match(route.build,/^[a-f0-9]{20}$/)
  const dir=join(root,"web","app-"+route.build)
  const read=name=>readFileSync(join(dir,name))
  const code=read("orders.psbc"),world=read("world.json").toString(),player=read("player_bg.wasm")
  const hashes={player:hash(player),wrapper:hash(read("player.js")),code:hash(code),world:hash(world)}
  const receipt={build:route.build,release:route.lock.destruction.sha256,hashes}
  return {receipt,route,player,world,code,url:pathToFileURL(resolve(dir,"player.js")).href}
}

function stats(values){
  const ordered=[...values].sort((x,y)=>x-y)
  assert.ok(values.length>0&&ordered.every(Number.isFinite))
  const q=f=>ordered[Math.ceil(ordered.length*f)-1]
  return {n:ordered.length,sum:values.reduce((a,b)=>a+b,0),p50:q(.5),p95:q(.95),p99:q(.99),max:q(1)}
}
const inputs=[before,after].map(load)
const [old,next]=inputs
for(const field of ["player","wrapper"])
  assert.equal(old.receipt.hashes[field],next.receipt.hashes[field],"Different engine "+field)
assert.deepEqual(old.route.commands,next.route.commands,"Different command stream")
assert.deepEqual(old.route.checkpoints,next.route.checkpoints,"Changed native checkpoints")
const checks=new Map(old.route.checkpoints.map(c=>[c.tick,c.digest]))
const horizon=old.route.checkpoints.at(-1).tick
assert.ok(horizon>0&&checks.size===old.route.checkpoints.length)
const {Game,initSync}=await import(old.url)
initSync({module:old.player})

function replay({route,code,world},kind){
  const game=new Game(world,code)
  const traces=[],times=[]
  const measured=kind==="metrics",ledger=kind==="trace"
  try{
    if(measured)game.instrument(true)
    for(const command of route.commands)game.command(JSON.stringify(command))
    for(let tick=1;tick<=horizon;tick++){
      const start=performance.now()
      if(measured)game.advance_profiled(1)
      else game.advance(1)
      const cost=performance.now()-start
      assert.equal(game.tick(),tick)
      if(checks.has(tick))assert.equal(game.digest(),checks.get(tick),"Checkpoint "+tick)
      if(ledger)traces.push(hash(game.ledger()))
      times.push(cost)
    }
    if(ledger)return traces
    if(measured){
      const data=JSON.parse(game.metric_samples())
      assert.ok(data.enabled&&!data.dropped&&!data.expired,"Incomplete metric history")
      return data
    }
    return {times,summary:stats(times)}
  }finally{
    game.free()
  }
}

const trace=inputs.map(x=>replay(x,"trace"))
for(let t=0;t<horizon;t++)assert.equal(trace[0][t],trace[1][t],"Changed ledger at tick "+(t+1))
if(cycles==="0"){
  writeFileSync(out,JSON.stringify({
    version:1,mode:"identity",ticks:horizon,commands:old.route.commands.length,
    matched:{native:checks.size,ledger:trace[0]},releases:inputs.map(x=>x.receipt)
  })+"\n",{flag:"wx"})
  console.log(horizon,"identical ledgers,",checks.size,"identical native checkpoints")
  process.exit(0)
}

function profile(data){
  const rows=data.rows.filter(row=>row.module==="destruction")
  const stages={}
  for(const key of ["prePhysics","postPhysics"]){
    const sample=rows.filter(r=>r.name===key)
    assert.equal(sample.length,horizon,key+" missing observations")
    const times=sample.map(r=>r.costs.time)
    const values=Object.fromEntries(["fuel","hostCalls","transferBytes","outputs"]
       .map(k=>[k,stats(sample.map(r=>r.costs[k]))]))
    for(const k of ["stepMs","hostMs","guestMs","exchangeMs"])
      if(times.every(t=>Number.isFinite(t?.[k])))values[k]=stats(times.map(r=>r[k]))
    const series=sample.map(r=>[r.tick,r.costs.transferBytes,r.costs.fuel,r.value])
    stages[key]={...values,byTick:series}
  }
  const world=data.rows.filter(r=>r.name==="world"&&r.module==="world")
  if(world.length)stages.world={
    scriptMs:stats(world.map(r=>r.value)),
    inputBytes:stats(world.map(r=>r.costs.inputBytes))
  }
  return stages
}

const host={node:process.version,architecture:arch(),os:platform(),release:release(),
  cpu:cpus()[0]?.model,processors:cpus().length,loadStart:loadavg()}
const reports=inputs.map(input=>({source:input.receipt,rounds:[]}))
for(const input of inputs)replay(input,"warm")
for(let i=0;i<rounds;i++){
  for(const j of [i%2,1-i%2]){
    const result=replay(inputs[j],"clock")
    reports[j].rounds.push(result)
  }
}
for(let j=0;j<inputs.length;j++){
  reports[j].timingMs=stats(reports[j].rounds.flatMap(round=>round.times))
  reports[j].profile=profile(replay(inputs[j],"metrics"))
}
host.loadEnd=loadavg()
const output={
  version:1,host,rounds,ticks:horizon,commands:old.route.commands.length,
  note:"Alternating single-tick Wasm simulation only. Clock and instrumented passes are separate. No WebGPU or presentation costs.",
  fields:["tick","transferBytes","fuel","ms"],
  matched:{native:checks.size,ledger:trace[0]},reports
}
writeFileSync(out,JSON.stringify(output)+"\n",{flag:"wx"})
console.log(horizon,"identical ledgers,",checks.size,"identical native checkpoints")
for(const run of reports)console.log(run.source.build,run.timingMs,run.profile.postPhysics.transferBytes)
