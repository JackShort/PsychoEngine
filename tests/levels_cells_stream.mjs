// Isolate scheduling errors from ordinary level activation tests.
import {LevelStream} from '../web/levels.mjs'
import assert from 'node:assert/strict'

const flush=()=>new Promise(resolve=>setTimeout(resolve,0))
const folder='levels/01234567890123456789/'
const names=[folder+'scenery.json',folder+'scenery/foundation.mesh']
const files={[names[0]]:{bytes:2},[names[1]]:{bytes:4000}}
const hint={id:'a',serial:1,cell:{warm:'b'}}
const cold={id:'a',serial:1,cell:{warm:null}}
const next={...cold,pending:{to:'b',at:70,requested:60}}
const ready={id:'b',serial:2}
const standard=async key=>key===names[0]?new TextEncoder().encode('{}'):new Uint8Array(4000)
function fixture({budget=8000,price=4002,get=standard,timeout=2000}={}){
  const index={version:1,initial:'a',scenes:{a:'',b:folder},
    cells:{maxBytes:budget,packages:{b:{foundation:names,foundationBytes:price}}}}
  let now=10
  const log=[],requests=[],actions=[]
  let status=next
  const game={ended:()=>false,levelStatus:()=>JSON.stringify(status),tick:()=>69,
    prepareLevel(){actions.push('cpu')}}
  const renderer={async prepareLevel(){actions.push('gpu');return {free(){actions.push('destroy')}}},
    commitLevel(){actions.push('commit')}}
  const stream=new LevelStream(index,files,{send(type,d){if(type==='level')log.push(d)},
    now:()=>now,timeoutMs:timeout,publish(){actions.push('publish')},
    async asset(key,raw,signal){requests.push({key,signal});return get(key,raw,signal)}})
  return {stream,requests,log,actions,observe:s=>stream.observe(game,s),
    start:()=>{stream.observe(game,hint);stream.observe(game,hint)},
    tick:()=>stream.tick(game,renderer,{},()=>{actions.push('advance');status=ready}),
    advance:t=>{now+=t}}
}
{
  const t=fixture()
  t.start()
  await flush()
  assert.deepEqual(t.log.map(e=>e.phase),['prefetching','prefetched'])
  assert.equal(t.stream.job,null)
  t.observe(next)
  assert.equal(await t.tick(),'loaded')
  assert.equal(t.log.at(-1).reused,true)
  assert.equal(t.log.at(-1).bytes,4002)
  assert.equal(t.log.at(-1).waitMs,0)
  assert.deepEqual(t.requests.map(r=>r.key),names)
  assert.deepEqual(t.actions,['cpu','gpu','advance','commit','publish'])
}
{
  let release
  const latch=new Promise(resolve=>{release=resolve})
  const t=fixture({get:async key=>{await latch;return standard(key)}})
  t.start()
  t.observe(next)
  assert.equal(await t.tick(),'held')
  t.advance(289)
  release()
  await flush()
  assert.equal(await t.tick(),'loaded')
  assert.equal(t.log.at(-1).waitMs,289)
  assert.equal(t.log.at(-1).fetchMs,289)
  for(const key of ['cpuMs','decodeMs','prepareMs','activateMs','commitMs']){
    assert.equal(t.log.at(-1)[key],0)
  }
  assert.equal(t.requests.length,2)
}
{
  let release
  const latch=new Promise(resolve=>{release=resolve})
  const t=fixture({get:async key=>{await latch;return standard(key)}})
  t.start()
  t.observe(cold)
  assert.ok(t.requests.every(r=>r.signal.aborted))
  assert.equal(t.stream.warm,null)
  release()
  await flush()
  assert.equal(t.log.at(-1).phase,'evicted')
  assert.equal(t.stream.job,null)
}
for(const config of [{budget:1024},{price:10}]){
  const t=fixture(config)
  t.start()
  assert.deepEqual(t.log.map(e=>e.phase),['prefetchSkipped'])
  assert.deepEqual(t.requests,[])
  // Optional byte limits cannot reject a required level load.
  t.observe(next)
  await flush()
  assert.equal(await t.tick(),'loaded')
  assert.equal(t.requests.length,2)
}
{
  let fail=true
  const t=fixture({get:async k=>{if(fail)throw Error('test refusal');return standard(k)}})
  t.start()
  await flush()
  assert.equal(t.log.at(-1).phase,'prefetchFailed')
  t.start()
  assert.equal(t.requests.length,2)
  fail=false
  t.observe(next)
  await flush()
  assert.equal(await t.tick(),'loaded')
  assert.equal(t.requests.length,4)
}
console.log('PASS cell prefetch reuse, promotion, eviction, optional budget and retry')
