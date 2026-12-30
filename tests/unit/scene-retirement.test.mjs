// Replay complete Wasm scene streams with the production WebGPU decoder.
// The test device tracks allocations and closes, without requiring a GPU.
import assert from 'node:assert/strict'
import test from 'node:test'
import {setImmediate as settle} from 'node:timers/promises'
import {bindings} from '../runtime/display-player.mjs'

function trackingDevice() {
  const live = new Set()
  let made = 0, released = 0, duplicate = 0
  function check(object) {
    if (object?.owner) assert(live.has(object.owner), 'used a retired GPU resource')
  }
  function resource(desc, texture = false) {
    let mapping
    const item = {
      ...desc,
      destroy() {
        if (live.delete(item)) released++
        else duplicate++
      },
    }
    item.owner = item
    if (texture) item.createView = view => {
      check(item)
      return {...view, owner:item}
    }
    else Object.assign(item, {
      mapAsync: async () => check(item),
      getMappedRange(_offset, size = desc.size) {
        check(item)
        return mapping ??= new ArrayBuffer(size)
      },
      unmap() { mapping = undefined },
    })
    live.add(item)
    made++
    return item
  }
  const pass = new Proxy({}, {get:()=> (...args) => args.forEach(check)})
  const pipeline = () => ({getBindGroupLayout:()=>({})})
  const device = {
    features:new Set(), limits:{},
    createBuffer:desc=>resource(desc), createTexture:desc=>resource(desc, true),
    createQuerySet:desc=>resource(desc), createSampler:desc=>desc,
    createShaderModule:desc=>desc, createPipelineLayout:desc=>desc, createBindGroupLayout:desc=>desc,
    createComputePipeline:pipeline, createRenderPipeline:pipeline,
    createBindGroup(desc) {
      for (const {resource} of desc.entries) {
        check(resource)
        check(resource.buffer)
      }
      return {}
    },
    createCommandEncoder() {
      return new Proxy({
        beginRenderPass(desc) {
          for (const entry of desc.colorAttachments) check(entry?.view)
          check(desc.depthStencilAttachment?.view)
          return pass
        },
        beginComputePass:()=>pass, finish:()=>({}),
      }, {get:(encoder, key)=>encoder[key] ?? pass[key]})
    },
    queue:{writeBuffer:check, writeTexture:dst=>check(dst.texture), submit(){}, onSubmittedWorkDone:async()=>{}},
  }
  return {device, live, counts:()=>({made, released, duplicate})}
}

test('web scene retirement survives rejected replacements, round trips and final close', async () => {
  const ids = ['a','b','c']
  const game = new bindings.Game({
    game:{
      schema:1, id:'visit', name:'Visit', rules:'game', scene:'main', seed:7, tickLimit:600,
      environment:{waterY:-10}, terrain:{form:'flat',water:'dry'},
      play:{levels:{version:1, initial:'a', scenes:{
        a:{camera:'a_cam'}, b:{camera:'b_cam',tags:['b']}, c:{camera:'c_cam',tags:['c']},
      }}},
    },
    scene:{schema:1, scene:'main', entities:ids.map((id,i)=>({
      id:id+'_cam', name:id, tags:i ? [id] : [],
      components:{Transform:{translation:[i*2,3,8]}, Camera:{target:[0,0,0],fov:50}},
    }))},
    scripts:{game:''}, assets:{},
  })
  const {device, live, counts} = trackingDevice()
  const e = game._wasm(), driver = bindings.createGpuDriver(device)
  const p = driver.headerPtr(), n = bindings.HEADER_WORDS, q = e.blood_alloc(16,16)
  let handle, renderer
  const replay = () => assert.equal(driver.replaySessionHeader(handle).ok, true)
  const draw = () => {
    assert.equal(e.pe_gpu_draw_scene(handle, 0n, 1, 0,0, p,n), 1)
    replay()
  }
  const replace = (tick, bad = 0) => e.pe_gpu_replace_scene(
    handle, game._handle, tick, q,bad, q,bad, 0,0, 0,0, p,n,
  )
  const visits = []
  try {
    new Uint8Array(e.memory.buffer,q,2).set([123,125])
    handle = e.pe_gpu_open_scene(game._handle, 0,0, 0,0, 0,0, 0,0,
      160,90,160,90, 1,0,134217728n,0, q,2, p,n)
    assert.notEqual(handle, 0n)
    renderer = new bindings.Renderer(handle, driver, device, {scenePainter:true, width:160, height:90})
    replay()
    new Uint8Array(e.memory.buffer,q,1)[0] = 63
    for (const id of ['b','c','a','c','b','a']) {
      assert.equal(replace(99n), 0)
      assert.equal(replace(-1n, 1), 0)
      draw()
      game.reset(undefined, 0, id)
      assert.equal(replace(-1n), 1)
      replay()
      for (let frame=0; frame<4; ++frame) draw()
      await settle() // Complete asynchronous upload maps before measuring.
      if (id==='a') visits.push({objects:driver.resourceCount(), allocations:live.size})
    }
  } finally {
    if (renderer) {
      renderer.free()
      renderer.free()
    } else {
      driver.close()
      if (handle) e.pe_gpu_close(handle)
    }
    game.free()
    e.blood_free(q,16)
  }
  await settle()
  assert.equal(e.pe_gpu_close(handle), 0)
  assert.equal(driver.resourceCount(), 0)
  assert.equal(live.size, 0)
  const {made, released, duplicate} = counts()
  assert(made>0)
  assert.equal(made,released)
  assert.equal(duplicate,0)
  assert(visits[1].allocations <= visits[0].allocations+4, 'GPU allocations retained across a round trip')
  assert(visits[1].objects <= visits[0].objects+8, 'driver handles retained across a round trip')
})
