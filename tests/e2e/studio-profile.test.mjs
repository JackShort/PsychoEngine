// Test the release Wasm player itself. The clock is an optional host service
// and must be absent from a plain deterministic simulation.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {Game,initSync} from '../../web/player.mjs'

const wasm=readFileSync(new URL('../../target/client/player_bg.wasm',import.meta.url))
const module=new WebAssembly.Module(wasm)
const {exports:e}=initSync({module})
// Only a game with a script takes controls.
const scene={game:{seed:1,scene:'main',tickLimit:2000,rules:'game',play:{state:{}}},scene:{scene:'main',entities:[
  {id:'eye',components:{Transform:{translation:[0,2,6]},Camera:{target:[0,2,0],fov:45}}}]},scripts:{game:''}}

test('Studio timing is optional, scoped to profiled steps, drained once and outside gameplay state',t=>{
  assert.deepEqual(WebAssembly.Module.imports(module),[])
  assert.equal(e.pe_profile_clock.length,1)
  assert.equal(e.pe_profile_clock.get(0),null)
  const plain=new Game(scene),watched=new Game(scene)
  t.after(()=>{plain.free();watched.free()})
  plain.advance(1)
  assert.equal(e.pe_profile_clock.get(0),null)
  assert.equal(plain.timings().length,0)
  // Direct freestanding exports also operate if the embedder has no clock.
  assert.equal(e.pe_game_profile(watched._handle,3),1)
  watched.advance(1)
  const ptr=e.blood_alloc(64,16)
  try{
    assert.equal(e.pe_game_take_tick_spans(watched._handle,ptr,7),8)
    assert.equal(e.pe_game_take_tick_spans(watched._handle,ptr,8),8)
    assert.deepEqual(Array.from(new Float64Array(e.memory.buffer,ptr,8)),[1,0,0,0,0,0,0,0])
    assert.equal(e.pe_game_take_tick_spans(watched._handle,ptr,8),0)
  }finally{e.blood_free(ptr,64)}
  watched.instrument(true)
  assert.equal(typeof e.pe_profile_clock.get(0),'function')
  for(const game of [plain,watched])game.controls({right:1})
  plain.advance(4)
  watched.advance_profiled(3)
  watched.advance(1)
  const spans=watched.tick_spans()
  const timings=watched.timings()
  assert.equal(spans.length,3*8)
  assert.equal(timings.length,3*7)
  for(let i=0;i<3;i++){
    const [tick,a,b,c,d,f,g,h]=spans.subarray(i*8,(i+1)*8)
    assert.equal(tick,i+2)
    assert.ok(a>0&&h>a&&a<=b&&b<=c&&c<=d&&d<=f&&f<=g&&g<=h)
    assert.deepEqual(timings.subarray(i*7,(i+1)*7),Float32Array.from([tick,h-a,c-b,d-a,f-d,g-f,h-g]))
  }
  assert.equal(watched.tick_spans().length,0)
  assert.equal(watched.timings().length,0)
  const packet=JSON.parse(watched.metric_samples())
  assert.equal(packet.enabled,true)
  assert.equal(packet.rows.length,packet.stored)
  assert.equal(JSON.parse(watched.metric_samples()).stored,0)
  watched.instrument(false)
  watched.advanceLevelsProfiled(3)
  plain.advance(3)
  assert.equal(watched.timings().length,3*7)
  assert.equal(watched.tick_spans().length,0)
  assert.equal(JSON.parse(watched.metric_samples()).enabled,false)
  for(const fn of ['tick','digest','receipts','ledger','events','playState'])assert.equal(watched[fn](),plain[fn](),fn)
})

test('Studio timing retains at most 384 interval rows between reads',t=>{
  const game=new Game(scene)
  t.after(()=>game.free())
  game.instrument(true)
  for(let n=0;n<13;n++)game.advance_profiled(30)
  assert.equal(game.tick(),390)
  assert.equal(game.tick_spans().length,384*8)
  assert.equal(game.timings().length,384*7)
  game.advance_profiled(1)
  assert.equal(game.tick_spans()[0],391)
  assert.equal(game.timings()[0],391)
})
