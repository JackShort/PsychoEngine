import test from 'node:test'
import assert from 'node:assert/strict'
import vm from 'node:vm'
import {readFileSync} from 'node:fs'

const source=readFileSync(new URL('../../web/runtime.mjs',import.meta.url),'utf8')
const helpers=source.slice(source.indexOf('function warmModule('),source.indexOf('let readerURL='))
  .replaceAll('import.meta.url',"'http://localhost/runtime.mjs'")
const wasm=bytes=>new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0,...bytes]))
const memory=wasm([2,15,1,3,101,110,118,6,109,101,109,111,114,121,2,0,1])
const callback=wasm([1,4,1,96,0,0,2,7,1,1,101,1,120,0,0])
const opts={typedScripts:true,presentation:{startup:{prewarmSimulation:true}}}
const level={index:{}}
const world=new Uint8Array([65,66,67,68]).subarray(1,3)
const orders=new Uint8Array([17,18,19]).buffer
const nav=new Uint8Array([35])

function fixture(host={}){
  const state={stops:0,workers:0,requests:0}
  const context={
    ArrayBuffer,TextDecoder,Uint8Array,URL,WebAssembly,
    navigator:{hardwareConcurrency:8,deviceMemory:8},
    setTimeout(fn,ms){state.timer=fn;state.delay=ms;return 42},
    clearTimeout(id){assert.equal(id,42);state.timer=null},
    Worker:class {
      constructor(url){
        assert.equal(url.search,'?simulation-prewarm')
        state.workers++
        state.worker=this
      }
      postMessage(input,transfer){
        state.requests++
        state.message=structuredClone(input,{transfer})
      }
      terminate(){state.stops++}
    },...host
  }
  const api=vm.runInNewContext(helpers+';({startSimulationWarmup,warmSimulation})',context)
  return {state,start:api.startSimulationWarmup,step:api.warmSimulation}
}

test('Only opted-in, linked and resident games without host calls may rehearse',()=>{
  const {start,state}=fixture()
  for(const [m,l,external,module] of [
    [{},level,null,memory],[{...opts,typedScripts:false},level,null,memory],
    [{...opts,presentation:{startup:{prewarmSimulation:1}}},level,null,memory],
    [opts,null,null,memory],[opts,{index:{stream:true}},null,memory],
    [opts,level,{},memory],[opts,level,null,callback],[opts,level,null,wasm([])]
  ])assert.equal(start(m,l,external,module,world,orders,null),undefined)
  for(const navigator of [{hardwareConcurrency:2},{deviceMemory:2}]){
    assert.equal(fixture({navigator}).start(opts,level,null,memory,world,orders,null),undefined)
  }
  assert.equal(start(opts,level,null,memory,new Uint8Array(32*1024*1024),orders,null),undefined)
  assert.equal(state.timer,undefined)
  assert.equal(state.workers,0)
})

test('Ready graphics cancels a pending rehearsal and a late worker error is harmless',()=>{
  const {start,state}=fixture()
  const ready=start(opts,level,null,memory,world,orders,null)
  assert.equal(state.delay,2400)
  ready()
  assert.equal(state.timer,null)
  assert.equal(state.workers,0)
  const late=start(opts,level,null,memory,world,orders,null)
  state.timer()
  let caught=false
  state.worker.onerror({preventDefault(){caught=true}})
  late()
  assert.equal(caught,true)
  assert.equal(state.stops,1)
  const blocked=fixture({Worker:class {constructor(){throw Error('denied')}}})
  const stop=blocked.start(opts,level,null,memory,world,orders,null)
  blocked.state.timer()
  stop()
})

test('Only copied input ranges travel to a fresh instance and all simulation work stays local',async()=>{
  const {start,state,step}=fixture()
  const stop=start(opts,level,null,memory,world,orders,nav)
  state.timer()
  const input=state.message
  assert.equal(state.requests,1)
  assert.deepEqual(Object.keys(input).sort(),['module','orders','tiles','world'])
  assert.deepEqual([...input.world],[66,67])
  assert.deepEqual([...input.orders],[17,18,19])
  assert.deepEqual([...input.tiles],[35])
  let loaded=0,called=0,freed=0
  const bindings=async()=>{
    loaded++
    return {
      initSync(config){assert.deepEqual(Object.keys(config),['module']);assert.equal(config.module,input.module)},
      Game:class {
        static with_navigation(text,code,tiles){
          assert.equal(text,'BC')
          code[0]=0
          tiles[0]=0
          return new this()
        }
        tick(){return 0}
        levelFlags(){return 0}
        advanceLevelsProfiled(count){called+=count;throw Error('discard')}
        free(){freed++}
      }
    }
  }
  await step({...input,module:callback},bindings)
  await step({...input,world:new Uint8Array(new SharedArrayBuffer(8))},bindings)
  await step({...input,tiles:world},bindings)
  assert.equal(loaded,0)
  await assert.rejects(step(input,bindings),/discard/)
  assert.equal(loaded,1)
  assert.equal(called,4)
  assert.equal(freed,1)
  assert.deepEqual([...new Uint8Array(world.buffer)],[65,66,67,68])
  assert.deepEqual([...new Uint8Array(orders)],[17,18,19])
  assert.deepEqual([...nav],[35])
  stop()
  assert.equal(state.stops,1)
})
