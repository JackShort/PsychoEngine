// Compare two trusted clients against one exported game and its native route.
// node tests/player-pair.mjs <app-dir> <route.json> <old-client> <new-client> <out> [even rounds]
// Only one-tick simulation calls are timed. Command submission, hashing,
// rendering and instrumentation happen outside the timing samples.
import assert from 'node:assert/strict'
import {readFileSync,writeFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {cpus,loadavg,arch,platform,release} from 'node:os'

const [app,file,previous,current,out,n='8']=process.argv.slice(2)
const rounds=Number(n)
assert(out&&Number.isSafeInteger(rounds)&&rounds>=0&&rounds<=64&&rounds%2===0)
const hash=v=>createHash('sha256').update(v).digest('hex')
const read=(base,item)=>readFileSync(resolve(base,item))
const world=read(app,'world.json').toString(),script=read(app,'orders.psbc')
const route=JSON.parse(readFileSync(file)),inputs=route.recording||route
const commands=(inputs.inputs||inputs.commands).map(v=>JSON.stringify(v))
const checks=inputs.checkpoints||route.checkpoints||[]
const ticks=inputs.ticks??checks.at(-1)?.tick
assert(Number.isSafeInteger(ticks)&&ticks>=1&&ticks<=100000)
const expected=new Map(checks.map(({tick,digest})=>[tick,digest]))
assert.equal(expected.size,checks.length)
for(const [tick,value] of expected)assert(Number.isSafeInteger(tick)&&tick>=0&&tick<=ticks&&typeof value==='string')

function report(values) {
  const v=[...values].sort((a,b)=>a-b)
  assert(v.length&&v.every(Number.isFinite))
  const q=p=>v[Math.ceil(p*v.length)-1]
  return {count:v.length,mean:v.reduce((a,b)=>a+b,0)/v.length,p50:q(.5),p95:q(.95),p99:q(.99),max:q(1)}
}
function stages(metrics) {
  assert(metrics.enabled&&!metrics.dropped&&!metrics.expired,'Incomplete metric history')
  const groups=new Map()
  for(const {module,name,costs} of metrics.rows) {
    if(!costs?.time)continue
    const id=JSON.stringify([module,name])
    if(!groups.has(id))groups.set(id,[])
    groups.get(id).push(costs)
  }
  return [...groups].map(([key,items])=>{
    const [module,name]=JSON.parse(key)
    const stats={}
    for(const key of ['fuel','hostCalls','transferBytes','outputs','stepMs','hostMs','guestMs','exchangeMs']){
      const values=items.map(c=>c[key]??c.time[key])
      if(values.every(Number.isFinite))stats[key]=report(values)
    }
    return {module,name,stats}
  })
}
async function client(dir,label) {
  const uri=pathToFileURL(resolve(dir,'player.js'))
  uri.searchParams.set('trial',label)
  const {initSync,Game}=await import(uri.href)
  const wasm=read(dir,'player_bg.wasm')
  initSync({module:wasm})
  function run(mode){
    const game=new Game(world,script),samples=[]
    try{
      if(inputs.seed!=null)game.reset(inputs.seed,inputs.seat??0)
      if(mode==='metrics')game.instrument(true)
      for(const cmd of commands)game.command(cmd)
      const check=tick=>{
        if(expected.has(tick))assert.equal(game.digest(),expected.get(tick),label+' checkpoint '+tick)
      }
      check(0)
      for(let t=1;t<=ticks;t++){
        if(mode==='timing'){
          const start=performance.now()
          game.advance(1)
          samples.push(performance.now()-start)
        }else if(mode==='metrics')game.advance_profiled(1)
        else game.advance(1)
        assert.equal(game.tick(),t)
        check(t)
        if(mode==='ledger')samples.push(hash(game.ledger()))
      }
      if(mode==='metrics')return stages(JSON.parse(game.metric_samples()))
      return samples
    }finally{game.free()}
  }
  return {label,player:hash(wasm),wrapper:hash(read(dir,'player.js')),run,times:[]}
}
const start=loadavg()
const players=[await client(previous,'prior'),await client(current,'candidate')]
const ledger=players[0].run('ledger')
players[1].run('ledger').forEach((value,i)=>assert.equal(value,ledger[i],'Ledger divergence at tick '+(i+1)))
if(rounds){
  for(const p of players)p.run('warm')
  for(let i=0;i<rounds;i++){
    for(const j of [i%2,1-i%2])players[j].times.push(players[j].run('timing'))
  }
  for(const p of players){
    p.profile=p.run('metrics')
    p.stepMs=report(p.times.flat())
    p.roundMs=p.times.map(report)
  }
}
const summary={
  schema:1,scope:'single-tick Wasm simulation only, alternating order, independent profile pass',
  host:{start,end:loadavg(),cpu:cpus()[0]?.model,arch:arch(),os:platform(),release:release(),node:process.version},
  ticks,rounds,commands:commands.length,matchedNative:expected.size,ledgerSha256:hash(ledger.join('')),
  inputs:{world:hash(world),script:hash(script),route:hash(readFileSync(file))},
  players:players.map(({run,...result})=>result)
}
writeFileSync(out,JSON.stringify(summary)+'\n',{flag:'wx'})
console.log(ticks,'matched ledgers,',expected.size,'native checkpoints',players.map(p=>p.stepMs||p.player))
