// Run in a fresh process against the linked city that linked_turn.py seals.
// Isolate the compiled scene and camera without queue submission or the GPU.
// Report latency separately from the memory and output regression checks.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join,resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'

const [app,client=app]=process.argv.slice(2).map(x=>resolve(x))
const player=await import(pathToFileURL(join(client,'player.js')))
const read=name=>readFileSync(join(app,name))
const bytes=readFileSync(join(client,'player_bg.wasm'))
const {exports:e,memory}=player.initSync({module:bytes})
const text=read('world.json').toString()
const actors=JSON.parse(text).scene.entities.length
assert.equal(actors,24265)
const game=new player.Game(text,read('orders.venom'))
const allocations=[]
function upload(buffer){
  const ptr=e.blood_alloc(buffer.length,16)
  assert.ok(ptr)
  new Uint8Array(memory.buffer,ptr,buffer.length).set(buffer)
  allocations.push([ptr,buffer.length])
  return [ptr,buffer.length]
}
const foundation=read('scenery/foundation.mesh')
const [out]=upload(Buffer.alloc(64*1024))
let handle,arm
try{
  // Same packed open as Renderer.connect, with no presentation surface.
  handle=e.pe_gpu_open_scene(game._handle,...upload(read('scenery.json')),...upload(foundation),
    0,0,0,0,960,540,960,540,1,0,134217728n,0,...upload(Buffer.from('{}')),out,player.HEADER_WORDS)
  assert.ok(handle)
  const renderer={_handle:handle}
  const before=game.digest()
  const opened=memory.buffer.byteLength
  arm=new player.CameraController(game,renderer,foundation)
  const ready=memory.buffer.byteLength
  const lens={eye:[0,2,-10],target:[0,2,0],fov:60,arm:{radius:.25,padding:.12,minimum:.5}}
  const query=()=>[
    e.pe_gpu_settling(handle),e.pe_gpu_light_settling(handle),e.pe_gpu_awaits(handle,out,16384),
    e.pe_gpu_ui_layer_info(handle,out,16384),e.pe_gpu_ui_layer_tex_id(handle),
    e.pe_gpu_diag_meta(handle,out,65536),e.pe_gpu_tiles_found(handle)
  ]
  const solve=()=>arm.solve(game,renderer,lens,1/60,true)
  const fields=query(),expected=solve()
  const report=JSON.parse(expected)
  assert.equal(report.status,'clear')
  assert.deepEqual(report.resolved.eye,lens.eye)
  assert.equal(report.geometry.instances,23264)
  assert.equal(report.geometry.skippedDynamic,1000)
  function measure(fn,value){
    const samples=[]
    for(let i=0;i<35;i++){
      const begin=performance.now()
      const answer=fn()
      const elapsed=performance.now()-begin
      assert.deepEqual(answer,value)
      if(i>=3)samples.push(elapsed)
    }
    samples.sort((a,b)=>a-b)
    return {p50Ms:samples[16],p95Ms:samples[30]}
  }
  const queries=measure(query,fields)
  const camera=measure(solve,expected)
  const after=memory.buffer.byteLength
  assert.equal(game.digest(),before)
  console.log(JSON.stringify({actors,queries,camera,opened,ready,after,
    output:createHash('sha256').update(expected).digest('hex')}))
  // This fixture builds a small static arm index. A copied painter, running
  // scene or game uses tens of MiB. Allow heap page rounding and scratch space.
  assert.ok(ready-opened<16*1024*1024,'binding a camera grew memory by a scene-sized allocation')
  assert.ok(after-ready<4*1024*1024,'read-only queries allocated a scene-sized temporary')
}finally{
  arm?.free()
  if(handle)e.pe_gpu_close(handle)
  for(const [ptr,cap] of allocations)e.blood_free(ptr,cap)
  game.free()
}
