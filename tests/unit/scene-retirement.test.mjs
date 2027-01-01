// Replay complete Wasm scene streams with the production WebGPU decoder.
// The test device tracks allocations and closes, without requiring a GPU.
import assert from 'node:assert/strict'
import test from 'node:test'
import {readFileSync} from 'node:fs'
import {runInNewContext} from 'node:vm'
import {LevelStream} from '../../web/levels.mjs'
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

test('a staged scene reaches the card in one piece and every way out of it gives all back', async () => {
  const ids = ['a','b','c']
  const game = new bindings.Game({
    game:{
      schema:1, id:'ahead', name:'Ahead', rules:'game', scene:'main', seed:7, tickLimit:600,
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
  const p = driver.headerPtr(), n = bindings.HEADER_WORDS, name = e.blood_alloc(16,16)
  let renderer
  try {
    const handle = e.pe_gpu_open_scene(game._handle, 0,0, 0,0, 0,0, 0,0, 160,90,160,90, 1,0,134217728n,0, 0,0, p,n)
    assert.notEqual(handle, 0n)
    renderer = new bindings.Renderer(handle, driver, device, {scenePainter:true, width:160, height:90})
    const replay = () => assert.equal(driver.replaySessionHeader(handle).ok, true)
    const draw = (times=1) => {
      while(times-->0){
        assert.equal(e.pe_gpu_draw_scene(handle, 0n, 1, 0,0, p,n), 1)
        replay()
      }
    }
    const stage = id => {
      const ahead = game.navigationCopy()
      ahead.reset(undefined, 0, id)
      const held = counts().made
      new Uint8Array(e.memory.buffer,name,1)[0] = id.charCodeAt(0)
      try { assert.equal(e.pe_gpu_stage_scene(handle, ahead._handle, name,1, 0,0, 0,0, 0,0, 0,0, p,n), 1) }
      finally {
        driver.scanAndPrewarmSessionHeader(handle)
        assert.equal(e.pe_gpu_park_scene(handle), 1)
        ahead.free()
      }
      assert.equal(counts().made, held, 'nothing reaches the card before the scene is admitted')
    }
    const take = () => e.pe_gpu_take_scene(handle, game._handle, p,n)
    const admit = () => { assert.equal(e.pe_gpu_admit_scene(handle, p,n), 1); replay() }
    replay()
    draw(4)
    const sizes = []
    for (const [id, way] of [...'bcabacba'].map((id,i)=>[id,i%4])) {
      stage(id)
      draw(3)
      if (way===0 || way===2) { admit(); draw(2) }
      if (way===2 || way===3) {
        assert.equal(e.pe_gpu_drop_scene(handle), 1)
        assert.equal(take(), 0)
        draw(2)
        stage(id)
      }
      game.reset(undefined, 0, id)
      assert.equal(take(), 1)
      replay()
      draw(6)
      await settle()
      if (id==='a') sizes.push(live.size)
    }
    assert(Math.max(...sizes) <= sizes[0]+4, 'GPU allocations retained: '+sizes)
    stage('b')
  } finally {
    renderer?.free()
    e.blood_free(name,16)
    game.free()
  }
  await settle()
  assert.equal(driver.resourceCount(), 0)
  assert.equal(live.size, 0)
  const {made, released, duplicate} = counts()
  assert.equal(made, released)
  assert.equal(duplicate, 0)
})

test('web scene retirement handles rejected prewarm and a partial real replay without stale owners', async () => {
  const source=readFileSync(new URL('../../web/runtime.mjs',import.meta.url),'utf8')
  const at=source.indexOf('async function navigate(')
  assert(at>=0)
  const navigate=source.slice(at,source.indexOf('\n}',at)+2)
  const index={version:1,initial:'a',scenes:{a:'',b:'levels/'+'b'.repeat(20)+'/'}}
  for(const fault of ['prewarm','replay','sync']){
    const owner=new bindings.Game({
      game:{schema:1,id:'lease',name:'Lease',rules:'game',scene:'main',seed:7,tickLimit:600,
        environment:{},terrain:{},play:{levels:{version:1,initial:'a',
          scenes:{a:{camera:'a_cam'},b:{camera:'b_cam',tags:['b']}}}}},
      scene:{schema:1,scene:'main',entities:['a','b'].map((id,i)=>({
        id:id+'_cam',name:id,tags:i?[id]:[],
        components:{Transform:{translation:[i,3,8]},Camera:{target:[0,0,0],fov:50}},
      }))},scripts:{game:''},assets:{},
    })
    const e=owner._wasm(), n=bindings.HEADER_WORDS
    const memory=ptr=>new Uint32Array(e.memory.buffer,ptr,n)
    const old=trackingDevice()
    const open=({device})=>{
      const driver=bindings.createGpuDriver(device)
      const handle=e.pe_gpu_open_scene(owner._handle,0,0,0,0,0,0,0,0,160,90,160,90,
        1,0,134217728n,0,0,0,driver.headerPtr(),n)
      assert.notEqual(handle,0n)
      driver.replaySessionHeader(handle)
      const r=new bindings.Renderer(handle,driver,device,{scenePainter:true,width:160,height:90})
      r._game=owner
      r._gameHandle=owner._handle
      r._live=false
      r._lastHeader={drawCalls:88}
      return r
    }
    const first=open(old), driver=first._driver, handle=first._handle
    const replay=driver.replaySessionHeader
    driver.supportsAsyncPipelines=()=>fault!=='sync'
    let real=0,scan=0,published,staged,reconnected
    driver.replaySessionHeader=(h,ptr,started,options)=>{
      if(!started){real++;return replay(h,ptr)}
      scan++
      const jobs=replay(h,ptr,started,options)
      memory(driver.headerPtr()).fill(0) // The shared slot is no longer usable.
      if(fault==='prewarm')throw Error('no speculative scan')
      return jobs
    }
    if(fault!=='prewarm')old.device.createTexture=()=>{throw Error('texture creation rejected')}
    const levels=new LevelStream(index,{},{
      policy:bindings.levelPolicy(),now:()=>0,send(){},publish:(_bundle,game)=>{published=game},
    })
    levels.fetch=async id=>({id,raw:'',base:new Uint8Array()})
    const worker={levels,g:owner,renderer:first,fixedProducts:true,timeline:null,changed(){},
      recover(error){throw error},
      connect(){worker.renderer=reconnected=open(trackingDevice())},
    }
    runInNewContext(navigate,worker)
    const attempt=()=>worker.navigate(next=>{staged=next;next.reset(7,0,'b')},null,{level:'b'})
    try {
      owner.command({id:'recorded',tick:1,seat:0,input:{}})
      owner.advance(2)
      const journal=owner.save(),digest=owner.digest()
      if(fault==='prewarm'){
        await attempt()
        assert.equal(scan,1)
        assert.equal(real,1)
        assert.equal(first._lastHeader,null)
        assert.equal(first._game,staged)
        assert.equal(published,staged)
        assert.equal(worker.g,staged)
        assert.equal(reconnected,undefined)
      }else{
        await assert.rejects(attempt(),/texture creation rejected/)
        assert.equal(scan,fault==='sync'?0:1)
        assert.equal(first._sessionHandle,0n)
        assert.equal(first._gameHandle,0n)
        assert.equal(first._game,owner)
        assert.equal(e.pe_gpu_close(handle),0)
        assert.equal(worker.g,owner)
        assert.equal(published,undefined)
        assert.throws(()=>staged.tick(),/freed/)
        assert.equal(owner.save(),journal)
        assert.equal(owner.digest(),digest)
        assert.equal(owner.advance(1),3)
        assert.equal(worker.renderer,reconnected)
      }
      const r=worker.renderer
      assert.equal(e.pe_gpu_draw_scene(r._handle,0n,1,0,0,r._driver.headerPtr(),n),1)
      assert.equal(r._driver.replaySessionHeader(r._handle).ok,true)
    }finally{
      worker.renderer.free()
      worker.g.free()
      await settle()
    }
    assert.equal(old.live.size,0)
  }
})
