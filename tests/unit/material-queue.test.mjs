import {GpuPolicy,StreamPolicy} from '../runtime/display-player.mjs'
const streamPolicy=new StreamPolicy()
import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
import {pipelineBatch} from '../../web/pipelines.mjs'
import {explainFailure} from '../../web/support.mjs'
import {VideoSurfaceManager} from '../../web/video.mjs'

// Exercise the worker's real queue in isolation without requiring a GPU.
const runtime=readFileSync(new URL('../../web/runtime.mjs',import.meta.url),'utf8')
const start=runtime.indexOf('function queueMaterials(')
const end=runtime.indexOf('async function start(',start)
assert(start>=0&&end>start)
function worker(materials,quality='standard'){
  const demand=new Float32Array(128)
  return vm.runInNewContext(runtime.slice(start,end)+`
    ;({reset:queueMaterials,next:nextMaterial,get size(){return materialRequests.length},demand})
  `,{streamPolicy,materialRequests:[],quality,skyMap:null,backgroundRequest:false,renderer:{materialDemand:()=>demand},scenery:{materials},demand})
}
function pooled(materials){
  const goals=new Uint32Array(128),failed=new Map()
  const w={goals,failed,resident:[]}
  const renderer={materialGoals:()=>goals.some(Boolean)?goals:new Uint32Array(0),residentMaterials:()=>w.resident}
  return Object.assign(w,vm.runInNewContext(runtime.slice(start,end)+`
    ;({reset:queueMaterials,follow:followGoals,early:earlyMaterials,jobs:detailJobs,
       take(slot){materialRequests=materialRequests.filter(r=>!(r.extra&&r.slot===slot))},
       queue:()=>JSON.stringify(materialRequests.map(r=>[r.slot,r.edge,r.file??null]))})
  `,{streamPolicy,materialRequests:[],quality:'standard',skyMap:null,backgroundRequest:false,renderer,failedDetails:failed,scenery:{materials}}))
}
test('dispatch follows camera changes and stays behind resident detail',()=>{
  const layers=[{slot:17,flags:32},{slot:0,flags:0},{slot:8,flags:32,detailEdge:2048},
                {slot:117,flags:32,detailEdge:1024},{slot:28,flags:32}]
  const w=worker(layers)
  w.reset()
  w.demand[117]=.42
  w.demand[8]=.33
  w.demand[28]=.01
  assert.equal(w.next().slot,117)
  w.demand[17]=.83
  assert.equal(w.next().slot,17)
  assert.equal(w.next().slot,8)
  assert.equal(w.next().slot,0)
  assert.equal(w.next().slot,28)
  assert.equal(w.next().edge,1024)
  assert.equal(w.next().edge,2048)
  assert.equal(w.size,0)
  w.reset({0:512,8:512,17:512,28:512,117:1024})
  assert.equal(w.size,1)
  assert.equal(w.next().edge,2048)
  w.reset({8:2048,117:1024})
  assert.equal(w.size,3)
})
test('visible foreground detail preempts zero-demand offscreen base layers',()=>{
  const layers=[{slot:40,flags:32},{slot:41,flags:32,detailEdge:1024},{slot:11,flags:32,detailEdge:1024}]
  const w=worker(layers)
  w.reset()
  w.demand[11]=.55
  // 1) Visible hero gets its 512px base first.
  const first=w.next()
  assert.deepEqual([first.slot,first.edge],[11,512])
  // 2) Visible hero's 1024px detail now preempts unseen offscreen 512px slots 40 & 41.
  // It waits for an idle queue, which they must not refill meanwhile.
  assert.equal(w.next(false),null)
  // One may go beside a detail map that is still being read.
  const beside=worker(layers)
  beside.reset({11:512})
  beside.demand[11]=.55
  assert.equal(beside.next(false,true).slot,40)
  const second=w.next()
  assert.deepEqual([second.slot,second.edge],[11,1024])
  // 3) Offscreen bases load next, followed by offscreen detail.
  const rest=[]
  while(w.size){const it=w.next();rest.push([it.slot,it.edge])}
  assert.deepEqual(rest,[[40,512],[41,512],[41,1024]])
})
test('compact and mobile schedule 256px display layers once even on former hardcoded slots',()=>{
  for(const quality of ['compact','mobile']){
    const layers=[{slot:14,flags:16},{slot:19,flags:3},{slot:20,flags:32,detailEdge:2048},
                  {slot:12,flags:0},{slot:18,flags:32}]
    const w=worker(layers,quality)
    w.reset({18:512})
    w.demand[20]=.2
    const slots=[]
    while(w.size){
      const it=w.next()
      assert.equal(it.edge,256)
      assert.equal(it.extra,false)
      slots.push(it.slot)
    }
    assert.deepEqual(slots,[20,14,19,12],quality)
  }
})
test('renumbering import slots preserves priority and stable ties',()=>{
  for(const ids of [[12,14,15],[127,17,26]]){
    const w=worker(ids.map(slot=>({slot,flags:32})))
    w.reset()
    for(const slot of ids)w.demand[slot]=.1
    w.demand[ids[2]]=.3
    assert.deepEqual([w.next().slot,w.next().slot,w.next().slot],[ids[2],ids[0],ids[1]])
  }
})
test('connection and device recovery query the new coarse map before dispatch',async()=>{
  const materials=[{slot:19,flags:3},{slot:81,flags:16},{slot:7,flags:32,detailEdge:1024}]
  const begin=runtime.indexOf('let graphics=null')
  assert(begin>=0&&begin<start)
  for(const quality of ['mobile','compact','standard','high','ultra']){
    const connected=[]
    const low=quality==='compact'||quality==='mobile'
    const context={
      streamPolicy,
      GpuPolicy,self:{},pipelineBatch:()=>undefined,quality,rendererOptions:undefined,manifest:{renderer:'spatial'},scenery:{materials},materialRequests:[],mustRefresh:false,
      nextGeneration:()=>1,loadGeneration:1,held:new Set(),failed:new Set(),complete:[],
      output:{},g:{},base:null,coarseMaterials:{19:64,81:256,7:64},
      width:640,height:360,resolveWidth:undefined,resolveHeight:undefined,scale:1,renderer:null,interfacePack:null,skyMap:null,
      backgroundRequest:false,fixedProducts:false,discardArm(){},
      now:()=>0,opened:false,setInterval:()=>0,clearInterval(){},
      Renderer:{connect:async(...args)=>{
        connected.push(args)
        const levels=new Uint32Array(128)
        return {
          materials:initial=>Object.assign(levels,initial),
          residentMaterials:()=>levels.slice(),free(){}
        }
      }}
    }
    const run=vm.runInNewContext(runtime.slice(begin,end)+
      '\n;({connect,requests:()=>materialRequests})',context)
    await run.connect()
    const packets=()=>Array.from(run.requests(),p=>[p.slot,p.edge])
    assert.deepEqual(packets(),low?[[19,256],[7,256]]:[[19,512],[81,512],[7,512],[7,1024]])
    // The compact flag matches compact/mobile, and ANY explicit tier is forwarded to Renderer.connect.
    assert.equal(connected[0][4],low,quality)
    assert.equal(connected[0][11],JSON.stringify({tier:quality}),quality)
    // The lost device's upgraded layers must not suppress the fresh downloads.
    context.renderer.materials({19:512,81:512,7:1024})
    const initial=packets()
    await run.connect()
    assert.deepEqual(packets(),initial)
  }
})
test('standard, high and ultra worlds with a matching base request a background, including after recovery',()=>{
  for(const quality of ['mobile','compact','standard','high','ultra']){
    const full=quality!=='compact'&&quality!=='mobile'
    const context={streamPolicy,quality,scenery:{materials:[],backgroundWidth:4096},
      skyMap:new Uint8Array([1]),backgroundRequest:false,materialRequests:[]}
    const reset=vm.runInNewContext(runtime.slice(start,end)+'\n;queueMaterials',context)
    reset()
    assert.equal(context.backgroundRequest,full,quality)
    context.skyMap=null
    reset()
    assert.equal(context.backgroundRequest,false)
    context.skyMap=new Uint8Array([1])
    reset()
    assert.equal(context.backgroundRequest,full,quality)
    delete context.scenery.backgroundWidth
    reset()
    assert.equal(context.backgroundRequest,false)
  }
})
test('decode worker pool scales with hardwareConcurrency up to 8 while compact/mobile keep 1',()=>{
  const decStart=runtime.indexOf('function maxDecoders(')
  const decEnd=runtime.indexOf('function prepare(',decStart)
  assert(decStart>=0&&decEnd>decStart)
  const run=(quality,cores)=>vm.runInNewContext(runtime.slice(decStart,decEnd)+';maxDecoders()',{
    streamPolicy,reduced:()=>quality==='compact'||quality==='mobile',
    globalThis:{navigator:cores===undefined?undefined:{hardwareConcurrency:cores}}
  })
  assert.equal(run('mobile',16),1)
  assert.equal(run('compact',16),1)
  assert.equal(run('standard',undefined),2)
  assert.equal(run('standard',4),2)
  assert.equal(run('high',8),4)
  assert.equal(run('ultra',16),8)
  assert.equal(run('ultra',32),8)
})
test('material reads keep their original format without borrowing a replacing renderer',async()=>{
  const part=(a,b)=>{
    const i=runtime.indexOf(a),j=runtime.indexOf(b,i)
    assert(i>=0&&j>i)
    return runtime.slice(i,j)
  }
  const pending=[],sent=[],errors=[],jobs=new Map()
  const context={
    activeLoads:0,reading:[],detailJobs:new Set(),complete:[],levelPrefix:'levels/a/',
    streamAbort:{signal:{}},loadGeneration:1,nextTile:0,
    blockFormat:()=>7,asset:()=>new Promise(done=>pending.push(done)),
    message:String,recordDetailFailure:(key,failure)=>errors.push(failure.reason),
    decoders:[{jobs,worker:{postMessage(data){
      sent.push(data)
      jobs.get(data.id).resolve(data.bytes)
      jobs.delete(data.id)
    }}}]
  }
  const {request,prepare}=vm.runInNewContext(
    part('function prepare(bytes','// Virtual material pages')+
    part('function loadMaterial(','const isPage=')+';({request:loadMaterial,prepare})',context)
  const flush=()=>new Promise(resolve=>setImmediate(resolve))
  request({slot:0,edge:256,file:512})
  context.blockFormat=()=>{throw Error('level admission is in progress')}
  pending.shift()(new Uint8Array(8))
  await flush()
  assert.deepEqual(errors,[])
  assert.equal(sent[0].format,7)
  assert.equal(sent[0].edge,256)
  assert.equal(context.complete.length,1)
  await prepare(new Uint8Array(4),true)
  await prepare(new Uint8Array(4),false,{mask:1,format:2})
  assert.equal(sent[2].virtual.format,2)
  context.blockFormat=()=>3
  request({slot:1,edge:256,extra:true})
  context.loadGeneration++
  pending.shift()(new Uint8Array(8))
  await flush()
  assert.equal(sent.length,3,'retired reads do not consume decode jobs')
  assert.equal(context.complete.length,1)
  assert.equal(context.activeLoads,0)
  assert.equal(context.reading.length,0)
})
test('startup pipelines compile together and come back in creation order',async()=>{
  const pending=[],sync=[]
  const proto={
    createRenderPipeline(d){sync.push(d.label);return 'sync '+d.label},
    createComputePipeline(d){sync.push(d.label);return 'sync '+d.label},
    createRenderPipelineAsync:d=>new Promise((yes,no)=>pending.push({d,yes,no})),
    createComputePipelineAsync:d=>new Promise((yes,no)=>pending.push({d,yes,no}))
  }
  const own=[proto.createRenderPipeline,proto.createComputePipeline],restored=()=>
    assert.deepEqual([proto.createRenderPipeline,proto.createComputePipeline],own)
  const device=Object.create(proto),build=()=>[device.createRenderPipeline({label:'sky'}),
    device.createComputePipeline({label:'cull'}),device.createRenderPipeline({label:'bad'})]
  const batch=pipelineBatch(proto)
  batch.collect()
  build()
  // Every compilation starts before any has finished, none of them in sequence.
  assert.deepEqual(pending.map(p=>p.d.label),['sky','cull','bad'])
  const compiled=batch.compile()
  restored()
  pending[2].no(Error('invalid shader'))
  pending[1].yes('cull ready');pending[0].yes('sky ready')
  await compiled
  assert.deepEqual(sync,[])
  // The failed pipeline is created again, so the renderer still sees its error.
  batch.replay()
  assert.deepEqual(build(),['sky ready','cull ready','sync bad'])
  // A pipeline the first pass did not make is an ordinary one.
  assert.equal(device.createComputePipeline({label:'late'}),'sync late')
  batch.finish()
  restored()
  // A debug view opened later gets a group of its own.
  const later=batch.again()
  later.collect()
  device.createRenderPipeline({label:'view'})
  later.finish()
  restored()
  pending[3].yes('view ready')
  await later.compile()
  later.replay()
  assert.equal(device.createRenderPipeline({label:'view'}),'view ready')
  later.finish()
  // Without asynchronous creation the renderer builds as before.
  assert.equal(pipelineBatch({createRenderPipeline(){},createComputePipeline(){}}),undefined)
})
test('a renderer that loses its device ends its own attempt before another starts',async()=>{
  const begin=runtime.indexOf('let graphics=null')
  let tick,clock=0,stopped=0
  const sent=[],warned=[]
  const make=connect=>{
    const context={
      streamPolicy,
      GpuPolicy,self:{},pipelineBatch:()=>undefined,quality:'standard',rendererOptions:undefined,manifest:{},scenery:{},opened:false,output:{},g:{},now:()=>clock,
      send:(type,data)=>sent.push({type,...data}),console:{warn:text=>warned.push(text)},message:e=>String(e?.message||e),
      setTimeout,setInterval:f=>{tick=f;return 1},clearInterval(){stopped++},Renderer:{connect},
      base:0,width:1,height:1,scale:1,fixedProducts:true,resolveWidth:0,resolveHeight:0,reduced:()=>false,connectOptions:()=>undefined,
      renderer:null,suspended:false,work:Promise.resolve()
    }
    return vm.runInNewContext(runtime.slice(begin,runtime.indexOf('async function connect('))+';({watchDevices,createRenderer})',context)
  }
  let lose
  const lost=new Promise(resolve=>{lose=resolve})
  const adapter={requestDevice:async()=>device},gpu={createBuffer(d){
    if(d.mappedAtCreation)throw RangeError('too large to map')
    return {size:d.size}
  }}
  const device=Object.assign(Object.create(gpu),{lost})
  // A buffer the dead device cannot map still takes the caller's bytes, and
  // the loss is what the attempt reports.
  let freed=0
  const run=make(async()=>{
    await adapter.requestDevice()
    const buffer=device.createBuffer({size:16,usage:1,mappedAtCreation:true})
    assert.equal(buffer.getMappedRange(4).byteLength,12)
    buffer.unmap()
    lose({reason:'unknown',message:'GPU process gone'})
    return {free(){freed++}}
  })
  run.watchDevices(adapter,gpu)
  await assert.rejects(run.createRenderer(),{message:'device_lost: unknown GPU process gone'})
  assert.deepEqual([freed,stopped],[1,1])
  // Before there is a device there is nothing to be lost.
  const none=make(async()=>{throw Error('no adapter')})
  await assert.rejects(none.createRenderer(),{message:'no adapter',unavailable:true})
  // An attempt that never ends is not followed by another.
  const hung=make(async()=>{await adapter.requestDevice();return new Promise(()=>{})})
  const dead=({lost:Promise.resolve({reason:'unknown',message:'gone'})})
  adapter.requestDevice=async()=>dead
  hung.watchDevices(adapter,gpu)
  const ending=hung.createRenderer()
  await new Promise(resolve=>setTimeout(resolve))
  tick()
  assert.equal(sent.length,0)
  clock=59999;tick()
  await assert.rejects(ending,{message:'device_lost: unknown gone',final:true})
  // A long wait says so, once per change, and the first caption comes back.
  let finish
  const slow=make(()=>new Promise(resolve=>{finish=resolve}))
  clock=0
  const waiting=slow.createRenderer()
  clock=59000;tick();assert.equal(sent.length,0)
  clock=60000;tick();clock=61000;tick()
  assert.deepEqual(sent.map(m=>[m.type,m.slow]),[['load',true]])
  assert.equal(warned.length,1)
  finish({free(){}})
  await waiting
  assert.deepEqual(sent.map(m=>m.slow),[true,false])
})
test('the loss of a device starts one recovery, and none for a device that was given up',async()=>{
  const begin=runtime.indexOf('let graphics=null'),recovered=[]
  const context={renderer:{},suspended:false,work:Promise.resolve(),now:()=>0,recover:(e,{op})=>recovered.push([e.message,op])}
  const {open,lose}=vm.runInNewContext(runtime.slice(begin,runtime.indexOf('// Chrome throws from createBuffer',begin))+
    ';({open:()=>graphics={lost:null,since:0},lose:deviceLost})',context)
  const first=open()
  lose(first,'unknown crashed')
  lose(first,'unknown again')
  await context.work
  assert.deepEqual(recovered.splice(0),[['device_lost: unknown crashed','frame']])
  // A change of quality has opened another device before the old one ends.
  const second=open(),third=open()
  lose(second,'destroyed')
  await context.work
  // It opens before the queue comes to the loss.
  lose(third,'unknown')
  const fourth=open()
  await context.work
  assert.deepEqual(recovered,[])
  // A connection under way sees the loss itself, and after the end none follows.
  context.suspended=true
  lose(fourth,'unknown')
  await context.work
  assert.deepEqual(recovered,[])
})
test('two failed starts blame the graphics settings only where no adapter was offered',async()=>{
  const none=()=>Object.assign(Error('No suitable graphics adapter found; '),{unavailable:true})
  // What the player reports when it starts, or starts again, with `errors`.
  // `seen` is an adapter from before, `offered` one after the first failure.
  const report=async({errors,seen=false,offered,opened=false})=>{
    let reason
    const context={
      videoSurfaces:new VideoSurfaceManager(),
      streamPolicy,
      self:{navigator:{gpu:{requestAdapter:async()=>{if(offered instanceof Error)throw offered;return offered??null}}}},
      GpuPolicy,performance,g:{tick:()=>0},opened,renderer:null,graphics:null,adapterSeen:seen,recoveryCount:0,lastLoss:-Infinity,suspended:false,quality:'standard',pause:async()=>{},
      message:e=>String(e?.message||e),console:{warn(){}},progress(){},checkpoint(){},saveOpening:{leave(){}},
      send:(type,data)=>{if(type==='error')reason=data.reason},connect:async()=>{throw errors[1]}
    }
    const begin=runtime.indexOf('const secondFailure=')
    assert(begin>=0)
    const recover=vm.runInNewContext(runtime.slice(begin,runtime.indexOf('let work=',begin))+';recover',context)
    await recover(errors[0],{})
    return explainFailure(reason).code
  }
  const lost=Error('device_lost: unknown GPU process gone')
  assert.equal(await report({errors:[none(),none()]}),'adapter')
  assert.equal(await report({errors:[none(),none()],offered:Error('gone')}),'adapter')
  // The page is refused an adapter after its second crash, but had one between.
  assert.equal(await report({errors:[none(),none()],offered:{}}),'lost')
  assert.equal(await report({errors:[lost,none()],seen:true}),'lost')
  assert.equal(await report({errors:[lost,none()],seen:true,opened:true}),'lost')
  assert.equal(await report({errors:[none(),lost]}),'lost')
})
test('a texture pool with room for everything leaves the queue alone',()=>{
  const layers=[{slot:3,flags:32,detailEdge:2048},{slot:5,flags:32,detailEdge:1024}]
  const w=pooled(layers)
  w.reset({3:512,5:512})
  w.follow()
  assert.deepEqual(JSON.parse(w.queue()),[[3,2048,null],[5,1024,null]])
})
test('a small texture pool names what to load, at which edge, and asks again',()=>{
  const layers=[{slot:3,flags:32,detailEdge:2048},{slot:5,flags:32,detailEdge:1024},{slot:7,flags:32,detailEdge:2048},{slot:9,flags:32}]
  const w=pooled(layers)
  w.reset({3:512,5:512,7:512})
  // Slot 3 falls to 1024 and reads the 2048 file. Slot 5 has no place.
  w.goals[3]=1024;w.goals[7]=2048
  w.follow()
  assert.deepEqual(JSON.parse(w.queue()),[[9,512,null],[3,1024,2048],[7,2048,2048]])
  // A slot that is loading, or whose file failed, is not queued twice.
  w.jobs.add(3);w.take(3)
  w.failed.set('mat:7-2048',{});w.take(7)
  w.follow();w.follow()
  assert.deepEqual(JSON.parse(w.queue()),[[9,512,null]])
  // Loaded, then dropped for a closer material, then wanted again.
  w.jobs.delete(3);w.goals[3]=0;w.goals[5]=1024
  w.follow()
  assert.deepEqual(JSON.parse(w.queue()),[[9,512,null],[5,1024,1024]])
  w.goals[3]=2048
  w.follow()
  assert.deepEqual(JSON.parse(w.queue()),[[9,512,null],[5,1024,1024],[3,2048,2048]])
  // A new level forgets what was loading.
  w.jobs.add(3)
  w.reset({3:512,5:512,7:512,9:512})
  assert.equal(w.jobs.size,0)
})
test('startup counts a layer as ready once it holds all a small pool lets it',()=>{
  const w=pooled([{slot:3,flags:32,detailEdge:2048,loadEarly:true},{slot:5,flags:32,detailEdge:2048,loadEarly:true}])
  w.goals[5]=2048
  w.resident=[0,0,0,1024,0,512]
  assert.deepEqual({...w.early()},{ready:1,total:2})
  w.resident[3]=256
  assert.deepEqual({...w.early()},{ready:0,total:2})
})

test('compiled graphics policy bounds device recovery and the wait for first tiles',()=>{
  assert.equal(GpuPolicy.delay(),1000)
  assert.equal(GpuPolicy.connection(120000,-1,false,120000),240000)
  assert.equal(GpuPolicy.connection(120000,5000,true,0),-2)
  assert.equal(GpuPolicy.recover('device_lost',false,false,true,2,59999),0)
  assert.equal(GpuPolicy.recover('Device was lost',false,false,true,2,60000),2)
  assert.equal(GpuPolicy.recover('adapter',true,true,false,0,0),0)
  assert.equal(GpuPolicy.later(2),false)
  assert.equal(GpuPolicy.later(3),true)
  assert.equal(GpuPolicy.hold(false,false,2001,-2),-1)
  const deadline=GpuPolicy.hold(true,false,1800,-2)
  assert.equal(deadline,2200)
  assert.equal(GpuPolicy.hold(true,false,2000,deadline),deadline)
  assert.equal(GpuPolicy.hold(true,true,2000,deadline),-1)
})
