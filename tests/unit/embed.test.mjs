import {FrameClock,GpuPolicy} from '../runtime/display-player.mjs'
import test from 'node:test'
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {gameControls, mount} from '../../web/embed.mjs'

const build = '0123456789abcdef0123'
const manifest = {build, schema: 1, kind: 'local-webgpu', files: {'runtime.mjs': {path: 'app-' + build + '/runtime.mjs'}}}
// The inline worker runs from a data URL. Use the real module as the base
// for relative imports and the geometry reader's worker URL.
async function workerSource(){
  const url=new URL('../../web/runtime.mjs',import.meta.url)
  return (await readFile(url,'utf8')).replaceAll('import.meta.url',JSON.stringify(url.href))
}
const settle = () => new Promise(resolve => setImmediate(resolve))

test('direct and worker Game controls share the ABI and preserve rejected input', async () => {
  const calls = []
  const game = {
    describe_params: () => '{"params":{"fuse":"float"}}',
    set_param(name, json) {
      if (name !== 'fuse') throw Error('unknown parameter')
      calls.push([name, json])
      return 81
    },
    set_param_preview(name, json) { calls.push(['preview',name,json]) },
    clear_param_preview(name) { calls.push(['clear',name]) },
    trigger(name, json) { calls.push([name, json]); return 82 }
  }
  const control = gameControls(game)
  assert.equal((await control.describeParams()).params.fuse,'float')
  assert.equal(await control.setParam('fuse',0.125),81)
  await assert.rejects(control.setParam('fuse', NaN), /finite/)
  await assert.rejects(control.setParam('fuse', undefined), /JSON/)
  await assert.rejects(control.setParam('other',1), /unknown parameter/)
  await assert.rejects(gameControls({}).describeParams(), /does not support/)
  assert.equal(await control.trigger('flash'),82)
  assert.deepEqual(calls, [['fuse','0.125'], ['flash','null']])
  await control.setParamPreview('fuse',0.6)
  await control.clearParamPreview('fuse')
  await control.clearParamPreview()
  assert.deepEqual(calls.slice(-3), [['preview','fuse','0.6'],['clear','fuse'],['clear','']])

  const runtime = await workerSource()
  const source = [
    'const self={},messages=[],postMessage=d=>messages.push(d)',
    runtime.replace("'./embed.mjs'",JSON.stringify(new URL('../../web/embed.mjs',import.meta.url).href)),
    'export async function request(game,data){g=game;self.onmessage({data});await work;return messages.pop()}'
  ].join('\n')
  const {request} = await import('data:text/javascript;base64,' + Buffer.from(source).toString('base64'))
  const ask=(method,...args)=>request(game,{op:'embed',id:4,method,args})
  assert.deepEqual(await ask('setParam','fuse',0.4), {type:'embedResult',id:4,value:81})
  assert.match((await ask('constructor')).error,/Unsupported/)
  assert.match((await ask('setParam','other',2)).error,/unknown parameter/)
  assert.equal((await ask('setParamPreview','fuse',0.8)).type, 'embedResult')
  assert.deepEqual(calls.at(-1), ['preview','fuse','0.8'])
  assert.equal((await ask('clearParamPreview')).error, undefined)
  assert.deepEqual(calls.at(-1), ['clear',''])
  assert.equal((await ask('trigger','flash',{n:1})).value,82)
  assert.deepEqual(calls.at(-1), ['flash','{"n":1}'])
  assert.match((await ask('sequence',{op:'status'})).error,/sequence_status/)
})

test('sequence requests call the corresponding Wasm exports with typed arguments', async () => {
  // Only record the ABI calls. Timing and interpolation belong to Wasm.
  const calls=[]
  const api=gameControls(new Proxy({}, {get:(_,method)=>(...args)=>{
    calls.push([method,...args])
    return '{"native":true}'
  }}))
  const doc={version:1,shots:[{id:'opening',range:[0,24]}]}
  for(const request of [
    {op:'load',sequence:doc},{op:'play'},{op:'pause'},{op:'status'},
    {op:'seek',frame:2.5},{op:'seek',seconds:.25},{op:'speed',rate:-1},
    {op:'loop',looping:true},{op:'step',seconds:.5},{op:'clear'}
  ])assert.deepEqual(await api.sequence(request),{native:true})
  assert.deepEqual(calls,[
    ['load_sequence',JSON.stringify(doc)],['sequence_play'],['sequence_pause'],['sequence_status'],
    ['sequence_seek_frame',2.5],['sequence_seek',.25],['sequence_set_speed',-1],
    ['sequence_set_looping',true],['sequence_step',.5],['sequence_clear'],['sequence_status']
  ])
  await assert.rejects(api.sequence({op:'seek',frame:1,seconds:.2}),/exactly one/)
  await assert.rejects(api.sequence({op:'seek'}),/exactly one/)
  await assert.rejects(api.sequence({op:'step',seconds:NaN}),/finite/)
  await assert.rejects(api.sequence({op:'loop',looping:1}),/boolean/)
  await assert.rejects(api.sequence({op:'reset'}),/Unknown/)
})

async function renderWorker(id){
  const runtime=await workerSource()
  const source=[
    '// worker-'+id,
    'const self={},messages=[],postMessage=data=>messages.push(data)',
    runtime,
    'export {syncSequence,messages,render,handle}',
    'export function setClock(clock,policy){frameClock=clock;GpuPolicy=policy}',
    'export function attach(queue){ticks=queue;tickRuntime={pe_cpu_async:()=>true}}',
    'export function setup(game,draw){',
    '  const timings=()=>new Float32Array(4)',
    '  g={timings,...game}; renderer={draw,timings,matrix:()=>new Float32Array(16),cpu:()=>[],report:()=>JSON.stringify({lighting:{}}),frame_number:()=>1}',
    '  source={game:{play:true}};width=320;height=180;scale=1',
    '  wasm={memory:{buffer:new ArrayBuffer(0)}}',
    '}'
  ].join('\n')
  const worker=await import('data:text/javascript;base64,'+Buffer.from(source).toString('base64'))
  const clock=new FrameClock()
  // The fixture supplies its own game, outside the Wasm handle table.
  clock.feedback=(game,_refresh,all)=>({hud:JSON.parse(game.hud()),events:[],all})
  worker.setClock(clock,GpuPolicy)
  return worker
}

test('snapshots retire predicted work without dropping elapsed time or delaying the next input',async()=>{
  const worker=await renderWorker('resume')
  const samples=[],published=[]
  // A run that has not begun owes no time after an interruption.
  let tick=1
  worker.setup({
    tick:()=>tick,ended:()=>false,advance_profiled:n=>tick+=n,
    controls:raw=>{samples.push([tick+1,JSON.parse(raw)]);return tick+1},
    save:()=>String(tick),hud:()=>JSON.stringify({tick})
  },()=>false)
  worker.attach({
    can_predict:()=>true,spare:()=>0,stop(){},start(){return true},
    publish_live(_g,n){published.push(n);return tick+=Math.min(n,1)},
    advance_live(){assert.fail('the interactive queue publishes an already started prefix')},
    queue_live(){return tick+1}
  })
  const frame=(sequence,n,turn)=>worker.handle({op:'frame',sequence,speed:1,elapsed:n/60,
    width:320,height:180,scale:1,camera:{fov:90},input:{turn}})
  const save=()=>worker.handle({op:'save',id:'recovery'})
  await save()
  worker.messages.length=0
  await frame(1,1,1)
  await save()
  await frame(2,4,0)
  await save()
  await frame(3,14,1)
  await save()
  assert.deepEqual(worker.messages.filter(x=>x.type==='snapshot').map(x=>x.tick),[2,6,20])
  assert.deepEqual(samples,[[2,{turn:1}],[3,{turn:0}],[7,{turn:1}]])
  assert.deepEqual(published,[])
  await frame(4,1,0)
  await frame(5,1,0)
  assert.deepEqual(published,[1])
  assert.equal(tick,22)
})

test('a match plays the ticks that were made ready behind its menu',async()=>{
  const worker=await renderWorker('opening')
  let tick=0,seed=1,live=false,stops=0
  const started=[],published=[]
  worker.setup({
    tick:()=>tick,ended:()=>false,advance_profiled(){assert.fail('no picture waits for a tick of the game')},
    controls(){assert.fail('the queue owns the controls')},hud:()=>JSON.stringify({tick}),
    reset(next){if(next!==seed){seed=next;live=false}}
  },()=>false)
  worker.attach({
    can_predict:()=>true,spare:()=>live?2:0,has_live:()=>live,drained:false,
    stop(){stops++;live=false},start(_g,n){started.push(n);live=true;return true},
    publish_live(_g,n){published.push(n);return tick+=n},
    advance_live(){assert.fail('the interactive queue publishes')},queue_live:()=>3
  },{pe_cpu_async:()=>true})
  let sequence=0
  // The page stops the clock behind a menu.
  const frame=menu=>worker.handle({op:'frame',sequence:++sequence,speed:menu?0:1,elapsed:1/60,menu,
    width:320,height:180,scale:1,camera:{fov:90},input:{}})
  await frame(true)
  await frame(true)
  assert.deepEqual(started,[2,2])
  assert.equal(stops,0)
  await worker.handle({op:'reset',id:'start',seed:1,seat:0})
  assert.equal(stops,0)
  await frame(false)
  assert.deepEqual([tick,published],[0,[]])
  await frame(false)
  assert.deepEqual([tick,published],[1,[1]])
  // Another game drops what was made ready for the old one, and its first picture waits for nothing either.
  tick=0
  await worker.handle({op:'reset',id:'start',seed:2,seat:0})
  assert.equal(stops,1)
  await frame(false)
  assert.equal(tick,0)
})

test('skipped draws acknowledge only the simulation ticks that consumed input', async () => {
  const worker=await renderWorker('skip')
  const controls=[]
  let tick=0
  const frame=(sequence,elapsed)=>worker.render({sequence,camera:{fov:90},speed:1,elapsed,
    width:320,height:180,scale:1,input:{lookX:-.4},pulse:{lookDX:.5}})
  await frame(1,1/60)
  assert.deepEqual(worker.messages.pop(),{type:'skip'})
  worker.setup({
    advance_profiled:n=>tick+=n,ended:()=>false,tick:()=>tick,
    controls:raw=>controls.push(JSON.parse(raw))
  },()=>false)
  await frame(2,0)
  assert.deepEqual(worker.messages.pop(),{type:'skip',sequence:2,tick:0})
  assert.deepEqual(controls,[])
  await frame(3,3/60)
  assert.deepEqual(worker.messages.pop(),{type:'skip',sequence:3,tick:3,inputTick:1})
  assert.deepEqual(controls,[{lookX:-.4,lookDX:.5},{lookX:-.4}])
})

test('linked games commit input on the owning thread when prediction is unavailable',async()=>{
  const worker=await renderWorker('linked')
  const controls=[],checks=[]
  let tick=0,stopped=0
  worker.setup({
    advance_profiled:n=>tick+=n,ended:()=>false,tick:()=>tick,
    game_camera:()=>JSON.stringify({fov:65}),
    controls:raw=>controls.push([tick+1,JSON.parse(raw)])
  },()=>false)
  worker.attach({
    can_predict(g){checks.push(g.tick());return false},spare:()=>0,
    stop(){stopped++},
    start(){assert.fail('an attached worker cannot predict linked gameplay')},
    queue_live(){assert.fail('linked controls belong to the owner')},
    publish_live(){assert.fail('a worker must never publish simulated linked ticks')}
  })
  await worker.render({sequence:1,speed:1,elapsed:3/60,width:320,height:180,scale:1,
    input:{pressed:1},pulse:{lookDX:.5}})
  assert.deepEqual(checks,[0])
  assert.equal(stopped,1)
  assert.deepEqual(controls,[[1,{pressed:1,lookDX:.5}],[2,{pressed:1}]])
  assert.deepEqual(worker.messages.pop(),{type:'skip',sequence:1,tick:3,inputTick:1})
})

test('threaded mouse samples follow started ticks and preview only pending look', async () => {
  const worker=await renderWorker('pointer')
  const rows=[],draws=[]
  let tick=0,until=0,stalled=false
  worker.setup({tick:()=>tick,ended:()=>false,game_camera:()=>JSON.stringify({fov:65}),
    advance_profiled:n=>tick+=n,save:()=>String(tick),hud:()=>JSON.stringify({tick})},(_,raw)=>{
    draws.push(JSON.parse(raw))
    return false
  })
  worker.attach({
    can_predict:g=>g.tick()===tick,spare:()=>0,
    start(g,depth){until=Math.max(until,tick+depth)},
    stop(){until=tick},
    queue_live(g,raw,after){const at=Math.max(until,after)+1;rows.push([at,JSON.parse(raw)]);return at},
    publish_live(g,n){
      if(!stalled)tick+=Math.min(n,Math.max(1,until-tick))
      until=Math.max(tick,until)
    }
  })
  let sequence=0
  async function frame(frames,x,pressed=1){
    const pulse=x?{lookDX:x,uiEvents:[{action:'drag',x}]}:undefined
    await worker.render({sequence:++sequence,speed:1,elapsed:frames/60,
      width:320,height:180,scale:1,input:{pressed},pulse,lookPreview:{yawRad:.1}})
    return worker.messages.pop()
  }
  const first=await frame(1,2)
  assert.equal(first.tick,1)
  assert.equal(first.inputTick,2)
  assert.equal(draws.at(-1).lookPreview.yaw,.2)
  stalled=true
  assert.deepEqual(await frame(1,3),{type:'skip',sequence:2,tick:1})
  assert.equal(rows.length,1)
  assert.equal(draws.at(-1).lookPreview.yaw,.5)
  stalled=false
  // The pending sample gets sent once. The extra step receives held input.
  assert.equal((await frame(0,3)).inputTick,3)
  assert.equal((await frame(1,0,0)).inputTick,4)
  assert.deepEqual(rows.map(([at,r])=>[at,r.lookDX,r.pressed]),[[2,2,1],[3,3,1],[4,undefined,0]])
  await frame(1,0,0)
  assert.equal(draws.at(-1).lookPreview,undefined)
  // Catch-up must never repeat the drag for every step.
  await frame(4,1)
  const n=rows.length
  assert.equal(rows[n-2][1].lookDX,1)
  assert.deepEqual(rows[n-1],[rows[n-2][0]+1,{pressed:1}])
  const through=until
  const sampled=await frame(1,4)
  assert.equal(sampled.inputTick,through+1)
  assert.ok(sampled.inputTick>sampled.tick)
  // Saves and menu changes drop speculative work. A new input must land
  // after the controls already sent, even with a cold queue.
  until=tick
  assert.equal((await frame(1,5)).inputTick,sampled.inputTick+1)
  await worker.handle({op:'save',id:'recovery'})
  const snapshot=worker.messages.pop()
  const next=await frame(8,6)
  assert.equal(next.tick,snapshot.tick+8)
  assert.equal(next.inputTick,sampled.inputTick+2)
  assert.equal(rows.at(-2)[1].lookDX,6)
  assert.deepEqual(rows.at(-1),[next.inputTick+1,{pressed:1}])
})

test('worker draws native samples, advances only one clock, and emits crossed cues once', async () => {
  const worker=await renderWorker('sequence')
  const sample={alpha:.25,seconds:3.2,frame:76.8,shot:'opening',camera:{fov:45},
    lighting:{fog:.02},cues:[{cue:'impact'}],markers:[],triggers:[]}
  const calls=[], draws=[]
  const status={loaded:true,playing:false,sample}
  worker.setup({
    sequence_step:dt=>calls.push(['step',dt]),sequence_status:()=>JSON.stringify(status),
    advance_profiled:n=>calls.push(['advance',n]),ended:()=>false,tick:()=>1,
    hud:()=>'{"play":true}',events:()=>'[]',takeProgress(){}
  },(_,raw)=>{draws.push(JSON.parse(raw));return true})
  const frame=(speed=1,clip)=>worker.render({sequence:1,camera:{fov:90},clip,time:99,menu:true,
    speed,elapsed:.125,width:320,height:180,scale:1,deferDetail:true})
  worker.syncSequence('load',status)
  await frame()
  assert.equal(draws[0].fov,45)
  assert.equal(draws[0].seconds,3.2)
  assert.equal(draws[0].alpha,.25)
  assert.equal(draws[0].fog,.02)
  assert.equal('clip' in draws[0],false)
  worker.syncSequence('play',{...status,playing:true})
  await frame(0)
  assert.deepEqual(calls,[])
  await frame(2)
  await frame()
  assert.deepEqual(calls,[['step',.25]])
  const events=worker.messages.filter(d=>d.type==='sequence')
  assert.equal(events.length,1)
  assert.equal(events[0].finished,true)
  assert.deepEqual(events[0].cues,sample.cues)
  worker.syncSequence('clear',{loaded:false})
  await frame(1,[12,1600])
  assert.deepEqual(draws.at(-1).clip,[12,1600])
  assert.equal(draws.at(-1).fov,90)
  assert.deepEqual(calls.at(-1),['advance',7])
})

function browser(t) {
  const callbacks = new Map()
  const log = []
  let worker, observer, key = 0
  const host = {clientWidth:400, clientHeight:225,append(canvas){this.child=canvas}}
  const globals = {
    document: {baseURI:'https://local.test/',createElement(){
      return {style:{},transferControlToOffscreen(){return {}},remove(){delete host.child}}
    }},
    fetch: async url => {
      assert.equal(url.href, 'https://local.test/game/manifest.json')
      return {ok:true,json:async()=>manifest}
    },
    Worker: class {
      constructor(url) { worker=this; this.url=url }
      postMessage(data) { log.push(data) }
      terminate() { this.closed=true }
    },
    devicePixelRatio:2,
    ResizeObserver: class {
      constructor(cb) { observer=this; this.notify=cb }
      observe(el) { assert.equal(el,host) }
      disconnect() { this.closed=true }
    },
    requestAnimationFrame(cb) { callbacks.set(++key,cb);return key },
    cancelAnimationFrame(id) { callbacks.delete(id) }
  }
  for (const [name,value] of Object.entries(globals)) {
    const saved = Object.getOwnPropertyDescriptor(globalThis,name)
    Object.defineProperty(globalThis,name,{configurable:true,value})
    t.after(()=>saved ? Object.defineProperty(globalThis,name,saved) : delete globalThis[name])
  }
  return {
    host,log,callbacks,
    get worker(){return worker},get observer(){return observer},
    send(type,fields={}) { worker.onmessage({data:{type,...fields}}) },
    draw(time=10) {
      assert.equal(callbacks.size,1)
      const [id,cb] = callbacks.entries().next().value
      callbacks.delete(id)
      cb(time)
      return log.at(-1)
    }
  }
}

test('frame clip takes precedence over the mount default for that draw alone', async t => {
  const b=browser(t)
  let i=0
  const player=mount(b.host,{url:'/game',clip:[12,1600],frame:()=>++i===2?{clip:[1,120]}:{}})
  t.after(()=>player.destroy())
  await settle()
  b.send('ready',{embed:1,build,device:'gpu'})
  assert.deepEqual(b.draw().clip,[12,1600])
  b.send('frame',{frame:1,tick:0})
  await player.ready
  assert.deepEqual(b.draw().clip,[1,120])
  b.send('frame',{frame:2,tick:0})
  assert.deepEqual(b.draw().clip,[12,1600])
})

test('rendered readiness, bounded frame queue, quality, resize, device recovery and teardown', async t => {
  const b=browser(t)
  const lost=[]
  const player=mount(b.host,{url:'/game',readyWhen:'detail',speed:0,onDeviceLost:e=>lost.push(e.tick)})
  t.after(()=>player.destroy())
  let ready=false
  player.ready.then(()=>{ready=true})
  await settle()
  assert.equal(b.worker.url.href,'https://local.test/game/app-'+build+'/runtime.mjs')
  assert.equal(b.log[0].width,800)
  assert.equal(b.log[0].quality,'standard')
  b.send('ready',{embed:1,build,device:'gpu'})
  assert.equal(b.draw().speed,0)
  assert.equal(b.callbacks.size,0)
  b.send('skip')
  b.draw()
  b.send('frame',{frame:1,detail:false})
  await settle()
  assert.equal(ready,false)
  b.draw()
  b.send('frame',{frame:2,detail:true,tick:0})
  assert.deepEqual(await player.ready,{build,device:'gpu',quality:'standard',frame:2,tick:0})
  const quality=player.setQuality('compact')
  await settle()
  const {id}=b.log.at(-1)
  b.send('recovered',{quality:'compact',id})
  assert.equal(await quality,'compact')
  await assert.rejects(player.setQuality('invalid'),/ultra/)
  assert.equal(player.resize(1000,500).width,1366)
  b.observer.notify()
  assert.equal(b.draw().height,683)
  // High and Ultra tiers are accepted and NOT clamped to 1366x1280 or 8192.
  for(const tier of ['high','ultra']){
    const p=player.setQuality(tier)
    await settle()
    b.send('recovered',{quality:tier,id:b.log.at(-1).id})
    assert.equal(await p,tier)
    assert.deepEqual(player.resize(1920,1080),{width:3840,height:2160})
    assert.deepEqual(player.resize(8192,4320),{width:16384,height:8640})
  }
  const back=player.setQuality('compact')
  await settle()
  b.send('recovered',{quality:'compact',id:b.log.at(-1).id})
  assert.equal(await back,'compact')
  b.send('recovering',{tick:7})
  assert.deepEqual(lost,[7])
  assert.equal(b.callbacks.size,0)
  b.send('recovered',{quality:'compact'})
  // A picture asked for before the loss is answered after it. That does not
  // make room for another one.
  const {sequence}=b.draw()
  b.send('frame',{sequence:sequence-1})
  b.send('skip',{sequence:sequence-1})
  assert.equal(b.callbacks.size,0)
  b.send('frame',{sequence})
  assert.equal(b.callbacks.size,1)
  player.resize()
  b.host.clientWidth=350
  b.observer.notify()
  player.setSpeed(16)
  assert.throws(()=>player.setSpeed(17),/16/)
  player.setSpeed(1)
  const frame=b.draw(3000)
  assert.equal(frame.width,700)
  assert.equal(frame.speed,1)
  assert.equal(frame.elapsed,0)
  player.setActive(false)
  b.send('frame')
  assert.equal(b.callbacks.size,0)
  player.setActive(true)
  const a=player.setParam('fuse',0.2), c=player.trigger('flash')
  await settle()
  const [first,second]=b.log.slice(-2)
  assert.deepEqual(first.args,['fuse',0.2])
  assert.equal(second.method,'trigger')
  b.send('embedResult',{id:second.id,value:512})
  b.send('embedResult',{id:first.id,error:'unbound'})
  assert.equal(await c,512)
  await assert.rejects(a,/unbound/)
  const unresolved=player.sequence({op:'status'})
  await settle()
  player.destroy()
  player.destroy()
  await assert.rejects(unresolved,/destroyed/)
  await assert.rejects(player.describeParams(),/destroyed/)
  assert.ok(b.worker.closed && b.observer.closed)
  assert.equal(b.callbacks.size,0)
  assert.equal(b.host.child,undefined)
})

test('cancellation while fetching, fatal worker error, and remounting', async t => {
  const b=browser(t)
  const canceled=mount(b.host,{url:'/game'})
  canceled.destroy()
  await assert.rejects(canceled.ready,/destroyed/)
  assert.equal(b.worker,undefined)
  const fail=mount(b.host,{url:'/game'})
  await settle()
  b.send('error',{reason:'device_lost'})
  await assert.rejects(fail.ready,/device_lost/)
  assert.ok(b.worker.closed && b.observer.closed)
  assert.equal(b.host.child,undefined)
  const next=mount(b.host,{url:'/game'})
  await settle()
  b.send('ready',{build})
  b.draw()
  b.send('frame',{tick:1,frame:1})
  await next.ready
  await assert.rejects(next.describeParams(),/does not support/)
  next.destroy()
})

test('a long shader compile outlasts the startup limit, and a silent start does not', async t => {
  t.mock.timers.enable({apis:['setTimeout']})
  const b=browser(t)
  const wait=seconds=>t.mock.timers.tick(seconds*1000)
  const compiling=ready=>b.send('load',{amount:.66,slow:true,caption:`Still compiling shaders (${ready} of 9)`})
  const connecting=async options=>{
    const player=mount(b.host,{url:'/game',...options})
    let failed
    player.ready.catch(e=>{failed=e.message})
    await settle()
    b.send('load',{amount:.12})
    wait(5)
    b.send('load',{amount:.66})
    return {player,failed:async()=>{await settle();return failed}}
  }
  // The runtime speaks up 60 to 61 s after it began to connect.
  const slow=await connecting()
  wait(61);compiling(3)
  wait(300);compiling(4)
  wait(300)
  b.send('load',{amount:.66,slow:false})
  b.send('ready',{embed:1,build,device:'gpu'})
  b.draw()
  b.send('frame',{frame:1,tick:0})
  assert.equal((await slow.player.ready).frame,1)
  wait(3600)
  assert.equal(await slow.failed(),undefined,'no limit once a frame was drawn')
  slow.player.destroy()
  // Silence ends a start: before the runtime runs, while it connects, and
  // after a driver has stopped compiling.
  const mounted=mount(b.host,{url:'/game'})
  const refused=assert.rejects(mounted.ready,/Timed out/)
  wait(60)
  await refused
  const hung=await connecting()
  wait(74);assert.equal(await hung.failed(),undefined)
  wait(1);assert.match(await hung.failed(),/Timed out/)
  const stopped=await connecting()
  wait(61);compiling(3)
  wait(600);assert.match(await stopped.failed(),/Timed out/)
  // A limit from the host covers the whole start.
  const limited=await connecting({timeout:70000})
  wait(61);compiling(3)
  assert.equal(await limited.failed(),undefined)
  wait(4);assert.match(await limited.failed(),/Timed out/)
})

test('detail readiness reports failed pages, supports strict mode, and exposes retryDetail', async t => {
  const b=browser(t)
  const failed=[{kind:'mesh',id:2,name:'models-2.mesh',url:'scenery/models-2.mesh',reason:'404'}]
  const lenient=mount(b.host,{url:'/game',readyWhen:'detail'})
  t.after(()=>lenient.destroy())
  await settle()
  b.send('ready',{embed:1,build,device:'gpu'})
  b.draw()
  b.send('frame',{frame:1,tick:0,detail:true,detailComplete:false,failedDetail:failed})
  const info=await lenient.ready
  assert.deepEqual(info.failedDetail,failed)
  const retry=lenient.retryDetail()
  await settle()
  const req=b.log.at(-1)
  assert.equal(req.op,'retryDetail')
  b.send('embedResult',{id:req.id,value:{retried:1,pages:['models-2.mesh']}})
  assert.deepEqual(await retry,{retried:1,pages:['models-2.mesh']})
  lenient.destroy()

  const strict=mount(b.host,{url:'/game',readyWhen:'detail-strict'})
  t.after(()=>strict.destroy())
  await settle()
  b.send('ready',{embed:1,build,device:'gpu'})
  b.draw()
  b.send('frame',{frame:1,tick:0,detail:true,detailComplete:false,failedDetail:failed})
  await assert.rejects(strict.ready,/Detail readiness failed: models-2\.mesh/)

  const strictFlag=mount(b.host,{url:'/game',readyWhen:'detail',strictDetail:true})
  t.after(()=>strictFlag.destroy())
  await settle()
  b.send('ready',{embed:1,build,device:'gpu'})
  b.draw()
  b.send('frame',{frame:1,tick:0,detail:true,detailComplete:false,failedDetail:failed})
  await assert.rejects(strictFlag.ready,/Detail readiness failed: models-2\.mesh/)
})
