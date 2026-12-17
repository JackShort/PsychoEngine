// Deterministic worker tests for outcomes difficult to force on a real GPU.
// The integration in levels_browser.mjs also uses real fetch, Wasm and WebGPU.
import assert from 'node:assert/strict'
import {setTimeout as delay} from 'node:timers/promises'
import {LevelStream} from '../web/levels.mjs'

const index={version:1,initial:'a',scenes:{a:'',b:'levels/00000000000000000000/'},cancelInput:'back'}
for(const scenes of [{a:'x'},{a:'',b:''},{a:'',b:'../bad/'},{a:'',b:3}]){
  assert.throws(()=>new LevelStream({...index,scenes},{},{}),/Invalid level index/)
}
const pending={to:'b',at:4,requested:1}
const normal=async key=>key.endsWith('.json')?new TextEncoder().encode('{"labels":{}}'):new Uint8Array([1])
function fixture(asset=normal,timeoutMs=2000){
  const events=[],actions=[]
  let clock=0
  let status={id:'a',serial:1,pending}
  const player={
    levelStatus:()=>JSON.stringify(status),tick:()=>3,ended:()=>false,
    prepareLevel:()=>actions.push('cpu'),
    navigationCopy:()=>({
      levelStatus:()=>JSON.stringify({id:'b',serial:2}),tick:()=>10,ended:()=>false,
      free:()=>actions.push('destroy candidate')
    }),
    free:()=>actions.push('destroy recorder')
  }
  const renderer={
    async prepareLevel(){
      actions.push('gpu')
      return {free:()=>actions.push('destroy gpu')}
    },
    commitLevel:()=>actions.push('commit')
  }
  const stream=new LevelStream(index,{},{
    asset,timeoutMs,send:(type,data)=>{if(type==='level')events.push(data)},
    publish:()=>actions.push('publish'),now:()=>clock
  })
  const tick=(state,input={})=>stream.tick(player,renderer,input,()=>{
    actions.push('advance')
    status=state
  })
  return {stream,player,renderer,events,actions,tick,clock:t=>{clock=t}}
}
const loaded={id:'b',serial:2}
const cancelled={id:'a',serial:1,last:{status:'cancelled'}}
{
  // A late response can never bring a cancelled scene back.
  let release
  const latch=new Promise(resolve=>{release=resolve})
  const t=fixture(async key=>{await latch;return normal(key)})
  assert.equal(await t.tick(loaded),'held')
  t.clock(7)
  assert.equal(await t.tick(cancelled,{back:1}),'advanced')
  release()
  await delay(0)
  assert.deepEqual(t.events.map(e=>e.phase),['loading','waiting','cancelled'])
  assert.equal(t.events.at(-1).waitMs,7)
  assert.deepEqual(t.actions,['cpu','advance'])
}
{
  // A timed-out transaction stays at the declared boundary until a
  // successful retry. No simulation command is inserted by a deadline.
  let fail=true
  const t=fixture(async(key,_module,signal)=>{
    if(!fail)return normal(key)
    return new Promise((_,reject)=>signal.addEventListener('abort',()=>reject(Error('aborted'))))
  },10)
  assert.equal(await t.tick(loaded),'held')
  await delay(40)
  assert.match(t.events.at(-1).reason,/timed out/)
  assert.deepEqual(t.actions,['cpu'])
  fail=false
  t.clock(999)
  assert.equal(await t.tick(loaded),'held')
  assert.equal(t.events.at(-1).phase,'retrying')
  t.clock(1001)
  assert.equal(await t.tick(loaded),'held')
  await delay(0)
  assert.equal(await t.tick(loaded),'loaded')
  assert.deepEqual(t.actions,['cpu','gpu','advance','commit','publish'])
  assert.equal(t.events.at(-1).at,pending.at)
  assert.equal(t.events.at(-1).attempt,2)
  assert.equal(t.events.at(-1).waitMs,1001)
}
{
  // Rejected GPU preparation leaves gameplay untouched. A later transfer
  // failure frees the new allocations and preserves the old presentation.
  const t=fixture()
  t.stream.observe(t.player,{id:'a',pending})
  await delay(0)
  const prepare=t.renderer.prepareLevel
  t.renderer.prepareLevel=async()=>{throw Error('rejected allocation')}
  assert.equal(await t.tick(loaded),'held')
  assert.deepEqual(t.actions,['cpu'])
  assert.equal(t.events.at(-1).reason,'rejected allocation')
  t.renderer.prepareLevel=prepare
  t.clock(1001)
  assert.equal(await t.tick(loaded),'held')
  await delay(0)
  const failed={id:'a',serial:1,last:{status:'failed',reason:'missing actor'}}
  assert.equal(await t.tick(failed),'advanced')
  assert.deepEqual(t.actions,['cpu','gpu','advance','destroy gpu'])
  assert.equal(t.events.at(-1).phase,'failed')
  assert.equal(t.events.at(-1).reason,'missing actor')
}
{
  // A failed replay or interface restore must not replace the old recorder,
  // discard its pending transition, or leak the new resource set.
  const t=fixture()
  t.stream.observe(t.player,{id:'a',pending})
  await delay(0)
  const old=t.stream.job
  const fail=()=>{throw Error('bad checkpoint')}
  await assert.rejects(t.stream.navigate(t.player,t.renderer,fail),/bad checkpoint/)
  assert.equal(t.stream.job,old)
  await assert.rejects(t.stream.navigate(t.player,t.renderer,()=>{},fail),/bad checkpoint/)
  assert.equal(t.stream.job,old)
  assert.deepEqual(t.actions,['cpu','destroy candidate','gpu','destroy gpu','destroy candidate'])
  assert.equal(t.events.at(-1).phase,'rollback')
  await t.stream.navigate(t.player,t.renderer,()=>{})
  assert.equal(t.stream.job,null)
  assert.deepEqual(t.actions.slice(-4),['gpu','commit','publish','destroy recorder'])
}
console.log('PASS level cancellation, timeout, retry, allocation rejection, transfer failure and restore rollback')
