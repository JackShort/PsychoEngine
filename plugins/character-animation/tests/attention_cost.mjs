// Measure only fixed simulation, excluding draws, diagnostics and GPU waits.
// Keep all world assets in the private project directory. Only hashes,
// sample times and configuration metadata leave the local game instances.
// Usage: node tests/attention_cost.mjs OUT.json [--browser] JOB1 JOB2 [...]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { cpus, loadavg, platform, release } from 'node:os'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
const [out,...args]=process.argv.slice(2)
// All tested plans use an interval of 12 with the first ranking on tick one.
const browser=args.includes('--browser')
const roots=args.filter(v=>v!=='--browser').map(v=>resolve(v))
assert.ok(roots.length>=2,'Supply two or more private exports from roster.py')
const bytes=(...keys)=>readFileSync(join(...keys))
const data=(base,key)=>JSON.parse(bytes(base,key+'.json'))
const sha=bin=>createHash('sha256').update(bin).digest('hex')
const info=roots.map(root=>{
  const game=data(root,'roster'),app=join(game.export,'app-'+game.build)
  const world=bytes(app,'world.json').toString(),orders=bytes(app,'orders.psbc')
  return {build:game.build,player:sha(bytes(app,'player_bg.wasm')),wrapper:sha(bytes(app,'player.js')),
          source:sha(world),orders:sha(orders),seed:JSON.parse(world).game.seed,app,world,code:[...orders]}
})
for(const key of ['player','wrapper','seed','orders']){
  assert.equal(new Set(info.map(v=>v[key])).size,1,'Different '+key)
}
const before=loadavg()
function measure(){
  const {rows,Game}=globalThis.animationCPU
  const players=rows.map(item=>new Game(item.world,new Uint8Array(item.code)))
  const samples=[],digests=[],ledgers=[]
  const warm=45,steps=300,iterations=2,seat=255
  try{
    for(let pass=0;pass<iterations;pass++){
      const times=players.map(()=>[])
      for(let i=0;i<players.length;i++){
        const player=players[i]
        player.reset(rows[i].seed,seat)
        if(player.advance(warm)!==warm)throw Error('warmup failed '+i)
      }
      // Rotate the first player each tick and reverse the order on pass two.
      for(let j=0;j<steps;j++){
        for(let k=0;k<players.length;k++){
          const i=(j+(pass?players.length-1-k:k))%players.length,player=players[i]
          const begin=performance.now()
          const tick=player.advance(1)
          const elapsed=performance.now()-begin
          if(tick!==warm+j+1)throw Error('failed commit '+i+'/'+tick)
          times[i].push(elapsed)
        }
      }
      const states=players.map(v=>v.digest())
      if(pass>0&&states.some((x,i)=>x!==digests[0][i]))throw Error('failed repeat')
      digests.push(states)
      const routes=players.map(v=>{
        const s=JSON.parse(v.ledger())
        if(s.units.length!==200)throw Error('roster changed')
        if(s.passive?.poses&&Object.keys(s.passive.poses).length!==240)throw Error('lost placement')
        delete s.passive
        return JSON.stringify(s)
      })
      if(routes.some(v=>v!==routes[0]))throw Error('gameplay ledger diverged after '+(warm+steps))
      ledgers.push(routes[0])
      samples.push(times)
    }
    const quantiles=series=>{
      const v=[...series].sort((a,b)=>a-b)
      const q=p=>v[Math.ceil(v.length*p)-1]
      return {count:v.length,p50:q(.5),p95:q(.95),p99:q(.99),peak:v.at(-1)}
    }
    const pooled=players.map((_,i)=>samples.flatMap(p=>p[i]))
    const summary=pooled.map((values,i)=>{
      const chosen=ranking=>values.filter((_,j)=>((j%steps+warm+1)%12===1)===ranking)
      return {ticks:quantiles(values),ranking:quantiles(chosen(true)),steady:quantiles(chosen(false)),
              rounds:samples.map(entries=>quantiles(entries[i])),
              paired:pooled.map(other=>{
                const d=values.map((v,j)=>v-other[j])
                return {...quantiles(d),faster:d.filter(v=>v<0).length}
              })}
    })
    return {digests,ledgers,samples,warm,steps,iterations,seat,summary}
  }finally{for(const player of players)player.free()}
}
let result,host
if(browser){
  const tools=await import(pathToFileURL(join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
  const server=await tools.serve(info[0].app,{fixture:true})
  const instance=await tools.openGPU()
  try{
    host=instance.version()
    const page=await instance.newPage()
    await page.goto(server.url)
    await page.evaluate(async rows=>{
      const {Game,default:init}=await import('./player.js')
      await init()
      globalThis.animationCPU={rows,Game}
    },info.map(({world,code,seed})=>({world,code,seed})))
    result=await page.evaluate(measure)
  }finally{await instance.close();await server.close()}
}else{
  host=process.version
  const {Game,initSync}=await import(pathToFileURL(join(info[0].app,'player.js')))
  initSync({module:bytes(info[0].app,'player_bg.wasm')})
  globalThis.animationCPU={rows:info,Game}
  result=measure()
}
result.ledgers=result.ledgers.map(sha)
assert.equal(new Set(result.ledgers).size,1)
const metadata={host,browser,device:cpus()[0].model,platform:platform(),os:release(),
               loads:[before,loadavg()],unit:'ms',scope:'Game.advance(1), fixed simulation only, no draws',
               subjects:info.map(({app,world,code,...record})=>record)}
writeFileSync(resolve(out),JSON.stringify({...metadata,...result},null,2),{flag:'wx'})
for(let i=0;i<info.length;i++){
  const row=result.summary[i]
  console.log(host,info[i].build,'p50/p95, rank p50, steady p95',...[row.ticks.p50,row.ticks.p95,
    row.ranking.p50,row.steady.p95].map(x=>x.toFixed(4)))
}
