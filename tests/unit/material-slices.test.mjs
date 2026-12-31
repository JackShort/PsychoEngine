import {GpuPolicy,StreamPolicy} from '../runtime/display-player.mjs'
const streamPolicy=new StreamPolicy()
import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'

// Exercise the shipping dispatch and cancellation code without WebGPU.
const source=readFileSync(new URL('../../web/runtime.mjs',import.meta.url),'utf8')
function functions(start,end){
  const i=source.indexOf('function '+start+'('),j=source.indexOf('function '+end+'(',i)
  assert(i>=0&&j>i)
  return source.slice(i,j)
}
const settle=()=>new Promise(resolve=>setImmediate(resolve))
const layer=(slot,edge=2048)=>({slot,edge,extra:edge>512})
const decoded=()=>Uint8Array.of(77,76,86,49,0)
// `slow` spends a loading frame's whole upload time on each upload.
function stream(requests,{pages=0,prepare=decoded,slow=false}={}){
  const events=[],packets=[],warnings=[]
  let clock=0
  const ctx={
    GpuPolicy,streamPolicy,
    now:()=>slow?clock+=100:clock,
    reading:[],activeLoads:0,activePages:0,loadGeneration:1,pageWorker:null,backgroundRequest:false,levelPrefix:'',AbortController,streamAbort:new AbortController(),
    virtualPages:{reset(){}},manifest:{files:{}},
    kept:null,decoders:[],complete:[],held:new Set(),failed:new Set(),failedDetails:new Map(),materialRequests:requests.slice(),
    scenery:{pages:Array.from({length:pages},(_,i)=>({id:i+1,name:'page'+i}))},
    renderer:{
      requests:()=>Uint32Array.from(ctx.scenery.pages,r=>r.id),
      materials:data=>events.push(['full',data]),page:id=>events.push(['page',id]),
      materialSlice(slot,edge,bytes,offset){
        packets.push(bytes)
        events.push(['part',slot,edge,offset])
        return offset===20?0:offset+10
      }
    },
    prepare,
    asset(name){events.push(['get',name]);return Promise.resolve(name)},
    send:(_,warn)=>warnings.push(warn),message:String
  }
  const api=vm.runInNewContext([
    source.match(/^const transferPolicy=.*$/m)[0],
    functions('hasTransfer','loadTransfer'),
    functions('nextGeneration','selectLevel'),
    functions('lostPage','queueMaterials'),
    functions('nextMaterial','connectOptions'),
    functions('backgroundError','state'),
    ';({pageFile,fetchPages,tick:stream,unseen:streamUnseen,reset:nextGeneration,status:earlyMaterials})'
  ].join('\n'),ctx)
  return {ctx,...api,events,packets,warnings}
}

test('one staged packet yields to pages and prevents further large downloads until committed',async()=>{
  const t=stream([layer(9),layer(6,1024)],{pages:100})
  const {ctx,events,packets}=t
  let peak=0
  for(let i=0;i<35;i++){
    const n=packets.length
    t.tick()
    assert(packets.length-n<=1)
    assert(ctx.activeLoads<=2)
    peak=Math.max(peak,ctx.activeLoads+ctx.complete.filter(i=>!(i.id>=0)).length)
    await settle()
  }
  assert(peak<=3)
  assert.deepEqual(events.filter(e=>e[0]==='part'),[
    ['part',9,2048,0],['part',9,2048,10],['part',9,2048,20],
    ['part',6,1024,0],['part',6,1024,10],['part',6,1024,20]
  ])
  const first=events.findIndex(e=>e[0]==='part')
  const committed=events.findIndex(e=>e[0]==='part'&&e[3]===20)
  assert(events.slice(first,committed).some(e=>e[0]==='page'))
  assert(events.findIndex(e=>e[1]==='materials/6-1024.mat')>committed)
  assert.equal(events.filter(e=>e[0]==='page').length,100)
  assert.equal(packets[0],packets[2])
  assert.notEqual(packets[0],packets[3])
  assert.equal(ctx.complete.length+ctx.activeLoads+ctx.materialRequests.length,0)
  assert.deepEqual(t.warnings,[])
})

test('replacing a generation discards a partial packet, including reuse of the same logical slot',async()=>{
  const t=stream([layer(3)])
  t.tick()
  await settle()
  t.tick()
  assert.equal(t.ctx.complete[0].offset,10)
  t.reset()
  assert.equal(t.ctx.complete.length,0)
  t.ctx.materialRequests.push(layer(3))
  t.tick()
  await settle()
  t.tick();t.tick();t.tick()
  assert.deepEqual(t.events.filter(e=>e[0]==='part').map(e=>e[3]),[0,0,10,20])
  assert.notEqual(t.packets[0],t.packets[1])
  assert.equal(t.ctx.complete.length,0)
  assert.deepEqual(t.warnings,[])
})

test('decoder completion from an old generation cannot advance the replacement',async()=>{
  let ready
  const t=stream([layer(7)],{prepare:()=>new Promise(r=>{ready=r})})
  t.tick()
  await settle()
  t.reset()
  ready(decoded())
  await settle()
  t.tick()
  assert.equal(t.ctx.complete.length+t.ctx.activeLoads+t.packets.length,0)
  assert.deepEqual(t.warnings,[])
})

test('ordinary maps, MAT1 fallback and older players keep the complete upload path',async()=>{
  for(const [edge,magic,old] of [[512,decoded(),false],[2048,Uint8Array.of(77,65,84,49),false],[1024,decoded(),true]]){
    const t=stream([layer(3,edge)],{prepare:()=>magic})
    if(old)delete t.ctx.renderer.materialSlice
    t.tick()
    await settle()
    t.tick()
    assert.deepEqual(t.events.at(-1),['full',magic])
    assert.equal(t.ctx.complete.length,0)
    assert.deepEqual(t.warnings,[])
  }
})

test('two large maps that arrive as blocks load at a time, beside a base map',async()=>{
  const blocks=()=>Uint8Array.of(77,76,66,49,0)
  const t=stream([layer(1),layer(2),layer(3)],{prepare:blocks})
  const {ctx,events}=t
  ctx.renderer.virtualFormat=()=>1
  const got=()=>events.filter(e=>e[0]==='get').map(e=>e[1])
  t.tick()
  assert.equal(got().length,2)
  ctx.materialRequests.push(layer(4,512))
  t.tick()
  assert.deepEqual(got().slice(2),['materials/4-512.mat'])
  for(let i=0;i<12;i++){await settle();t.tick()}
  assert.equal(new Set(got()).size,4)
  assert.equal(ctx.complete.length+ctx.activeLoads+ctx.materialRequests.length,0)
  assert.deepEqual(t.warnings,[])
})

test('maps that arrive as blocks upload several a frame, and detail waits only for its own base map',async()=>{
  const blocks=()=>Uint8Array.of(77,76,66,49,0)
  const t=stream([layer(1,512),layer(2,512),layer(3,512),layer(4,512),layer(4),layer(2,1024),layer(5,1024)],{prepare:blocks,pages:2})
  const {ctx,events}=t
  ctx.renderer.virtualFormat=()=>1
  const demand=new Float32Array(8)
  demand[2]=.5;demand[4]=.4
  ctx.renderer.materialDemand=()=>demand
  t.tick()
  // Both visible base maps and one more, but no detail of theirs, and the pages.
  const got=()=>events.filter(e=>e[0]==='get').map(e=>e[1])
  assert.deepEqual(got(),['materials/2-512.mat','materials/4-512.mat','materials/1-512.mat','scenery/page0.mesh','scenery/page1.mesh'])
  await settle()
  const before=events.length
  t.tick()
  // Every page and every staged map.
  assert.deepEqual(events.slice(before).filter(e=>e[0]!=='get').map(e=>e[0]),['page','page','full','full','full'])
  assert.deepEqual(got().slice(5,8),['materials/3-512.mat','materials/2-1024.mat','materials/4-2048.mat'])
  for(let i=0;i<12;i++){await settle();t.tick()}
  assert.equal(events.filter(e=>e[0]==='page').length,2)
  assert.equal(events.filter(e=>e[0]==='full').length,4)
  assert.equal(events.filter(e=>e[0]==='part'&&e[3]===20).length,3)
  assert.equal(ctx.complete.length+ctx.activeLoads+ctx.materialRequests.length,0)
  assert.deepEqual(t.warnings,[])
})

test('geometry pages load many at a time and share the upload time of a frame',async()=>{
  for(const slow of [false,true]){
    const t=stream([],{pages:100,slow})
    const count=kind=>t.events.filter(e=>e[0]===kind).length
    t.tick()
    assert.equal(count('get'),64)
    await settle()
    t.tick()
    // A slow upload ends the frame's share after one page, and one more is asked for.
    assert.deepEqual([count('page'),count('get')],slow?[1,65]:[64,100])
    for(let i=0;i<110;i++){await settle();t.tick()}
    assert.deepEqual([count('page'),count('get')],[100,100])
    assert.equal(t.ctx.complete.length+t.ctx.activePages,0)
  }
})

test('a failed partial upload leaves no dangling job and the next packet can proceed',async()=>{
  const t=stream([layer(2),layer(5,1024)])
  const part=t.ctx.renderer.materialSlice
  t.ctx.renderer.materialSlice=(slot,...rest)=>{
    if(slot===2&&rest.at(-1)>0)throw Error('stale')
    return part(slot,...rest)
  }
  for(let i=0;i<10;i++){t.tick();await settle()}
  assert.equal(t.warnings.length,1)
  assert(t.ctx.failed.has(-3))
  const entry=t.ctx.failedDetails.get('mat:2-2048')
  assert.deepEqual([entry.id,entry.edge,entry.extra],[2,2048,true])
  assert.deepEqual(t.events.at(-1),['part',5,1024,20])
  assert.equal(t.ctx.complete.length+t.ctx.activeLoads,0)
})
test('a sky waits for all staged material rows and only the active level receives the image',async()=>{
  const t=stream([layer(11)])
  const {ctx,events}=t
  ctx.levelPrefix='levels/1234567890abcdef0123/'
  ctx.backgroundRequest=true
  ctx.renderer.backgroundSlice=(packet,row)=>{
    events.push(['sky',row])
    return row===64?0:64
  }
  for(let frame=0;frame<5;frame++){t.tick();await settle()}
  const path=ctx.levelPrefix+'background.sky'
  const loaded=events.findIndex(e=>e[1]===path)
  const finished=events.findIndex(e=>e[0]==='part'&&e[3]===20)
  assert(finished>=0&&loaded>finished)
  assert.equal(ctx.complete.length,1)
  assert.equal(ctx.complete[0].offset,64)
  t.reset()
  assert.equal(ctx.complete.length,0)
  assert.equal(ctx.backgroundRequest,false)
  ctx.levelPrefix=''
  ctx.backgroundRequest=true
  t.tick();await settle()
  t.tick();t.tick()
  assert.deepEqual(events.filter(e=>e[0]==='sky'),[['sky',0],['sky',0],['sky',64]])
  assert.equal(ctx.complete.length,0)
  assert.equal(ctx.failed.size,0)
  assert.deepEqual(t.warnings,[])
})

test('a late sky decoder and a failed optional transfer cannot poison a new scene',async()=>{
  let ready
  const t=stream([],{prepare:(packet,isSky)=>{
    assert.equal(isSky,true)
    return new Promise(r=>{ready=r})
  }})
  t.ctx.backgroundRequest=true
  t.tick()
  await settle()
  t.reset()
  ready(decoded())
  await settle()
  assert.equal(t.ctx.complete.length,0)
  t.ctx.asset=async()=>{throw Error('missing background.sky')}
  t.ctx.backgroundRequest=true
  t.tick()
  await settle()
  t.tick()
  assert.equal(t.warnings.length,1)
  assert.match(t.warnings[0].reason,/missing background/)
  assert.equal(t.ctx.failed.size,0)
  assert.equal(t.ctx.activeLoads,0)
  assert.equal(t.ctx.backgroundRequest,false)
})

test('camera priority cannot interleave two sliced uploads behind an offscreen base',async()=>{
  const t=stream([layer(40,512),layer(16,1024),layer(17,2048)].map(r=>({...r,flags:32})))
  t.ctx.renderer.materialDemand=()=>({16:1,17:.75})
  for(let i=0;i<16;i++){t.tick();await settle()}
  const parts=t.events.filter(e=>e[0]==='part')
  assert.deepEqual(parts.map(e=>[e[1],e[3]]),[
    [16,0],[16,10],[16,20],[17,0],[17,10],[17,20]
  ])
  const committed=t.events.findIndex(e=>e[0]==='part'&&e[1]===16&&e[3]===20)
  assert.ok(t.events.findIndex(e=>e[1]==='materials/17-2048.mat')>committed)
  assert.equal(t.events.filter(e=>e[0]==='full').length,1)
  assert.equal(t.ctx.complete.length+t.ctx.activeLoads+t.ctx.materialRequests.length,0)
})

test('failed priority download remembers the selected upgrade for retry',async()=>{
  const t=stream([layer(40,512),layer(16,1024)].map(r=>({...r,flags:32})))
  t.ctx.renderer.materialDemand=()=>({16:1})
  t.ctx.asset=async()=>{throw Error('missing')}
  t.tick()
  await settle()
  const entry=t.ctx.failedDetails.get('mat:16-1024')
  assert.deepEqual([entry.id,entry.edge,entry.extra],[16,1024,true])
})

test('startup waits for the last row of hinted detail and leaves ordinary work queued',async()=>{
  const t=stream([layer(7,512),{...layer(1,512),early:true},{...layer(1),early:true}],{pages:1,slow:true})
  const {ctx}=t
  ctx.quality='standard'
  ctx.scenery.materials=[{slot:7},{slot:1,loadEarly:true,detailEdge:2048}]
  const edges=[64,64]
  ctx.renderer.residentMaterials=()=>edges
  ctx.renderer.materials=()=>{edges[1]=512}
  const part=ctx.renderer.materialSlice
  ctx.renderer.materialSlice=(slot,edge,...args)=>{
    const offset=part(slot,edge,...args)
    if(!offset)edges[slot]=edge
    return offset
  }
  for(let i=0;i<5;i++){
    assert.equal(t.status().ready,0)
    t.tick(true)
    await settle()
  }
  assert.deepEqual({...t.status()},{ready:1,total:1})
  const gets=()=>t.events.filter(e=>e[0]==='get').map(e=>e[1])
  assert.deepEqual(gets(),['materials/1-512.mat','materials/1-2048.mat'])
  t.tick()
  assert.deepEqual(gets().slice(2),['materials/7-512.mat','scenery/page0.mesh'])
})

test('a loading frame uploads for its time, reads ahead within a bound and keeps base maps first',async()=>{
  const early=(slot,edge)=>({...layer(slot,edge),early:true})
  const base=[1,2,3,4,5].map(slot=>early(slot,512))
  const t=stream([layer(7,512),...base,early(1,1024),early(2,2048),early(3,2048),early(4,2048),early(5,2048),early(6,2048),early(8,2048)],{pages:1})
  const {ctx,events}=t
  const gets=()=>events.filter(e=>e[0]==='get').map(e=>e[1].slice(10,-4))
  t.tick(true)
  assert.deepEqual(gets(),['1-512','2-512','3-512','4-512'])
  await settle()
  // Every staged base map lands in one frame. Detail waits for the last one.
  t.tick(true)
  assert.equal(events.filter(e=>e[0]==='full').length,4)
  assert.deepEqual(gets().slice(4),['5-512'])
  await settle()
  // Up to the 256 MiB startup bound fits in one read-ahead batch; the overflow waits.
  t.tick(true)
  const batch=gets().slice(5)
  assert.ok(batch.length>=2&&batch.length<7,`expected bounded startup batch, got ${batch.length}`)
  assert.equal(batch[0],'1-1024')
  assert.equal(batch[1],'2-2048')
  await settle()
  // Each packet's rows are finished before the next packet's begin.
  t.tick(true)
  const parts=events.filter(e=>e[0]==='part').map(e=>e.slice(1))
  assert.deepEqual(parts.slice(0,6),[
    [1,1024,0],[1,1024,10],[1,1024,20],[2,2048,0],[2,2048,10],[2,2048,20]
  ])
  for(let i=0;i<16&&ctx.complete.length+ctx.activeLoads+ctx.reading.length>0;i++){
    await settle()
    t.tick(true)
  }
  assert.equal(ctx.complete.length+ctx.activeLoads+ctx.reading.length,0)
  assert.deepEqual(ctx.materialRequests.map(r=>r.slot),[7])
  assert.deepEqual(t.warnings,[])
})

test('packets staged by a startup that timed out still upload one after another',async()=>{
  const t=stream([{...layer(1,1024),early:true},{...layer(2,1024),early:true}],{slow:true})
  t.tick(true)
  await settle()
  for(let i=0;i<6;i++)t.tick()
  assert.deepEqual(t.events.filter(e=>e[0]==='part').map(e=>e.slice(1)),[
    [1,1024,0],[1,1024,10],[1,1024,20],[2,1024,0],[2,1024,10],[2,1024,20]
  ])
  assert.deepEqual(t.warnings,[])
})

test('startup counts resident profile edges and only terminal failures',()=>{
  const t=stream([]),{ctx}=t
  ctx.scenery.materials=[{slot:1,loadEarly:true,detailEdge:2048},{slot:2,loadEarly:true},{slot:3}]
  const edges=[0,256,512]
  ctx.renderer.residentMaterials=()=>edges
  for(const quality of ['compact','mobile']){
    ctx.quality=quality
    assert.deepEqual({...t.status()},{ready:2,total:2})
  }
  ctx.quality='standard'
  ctx.failedDetails.set('mat:1-512',{})
  assert.deepEqual({...t.status()},{ready:1,total:2})
  ctx.failedDetails.set('mat:1-2048',{})
  assert.deepEqual({...t.status()},{ready:1,total:2,failed:1})
  edges[1]=2048
  assert.deepEqual({...t.status()},{ready:2,total:2})
})

test('a hidden tab goes on loading what the menu waits for, until it is seen or done',async()=>{
  const t=stream([{...layer(1,512),early:true},{...layer(2,512),early:true},layer(3,512)]),{ctx,events}=t
  const resident=[0,0,0,0],timers=new Map()
  let id=0
  ctx.suspended=false;ctx.quality='standard';ctx.reduced=()=>false
  ctx.self={onmessage:({data})=>t.unseen(data)}
  ctx.setTimeout=f=>(timers.set(++id,f),id);ctx.clearTimeout=n=>timers.delete(n)
  ctx.scenery.materials=[1,2,3].map(slot=>({slot,loadEarly:slot<3}))
  ctx.renderer.residentMaterials=()=>resident
  t.unseen({op:'unseen',on:true})
  assert.equal(events.filter(e=>e[0]==='get').length,2)
  assert.equal(timers.size,1)
  // Seen again: the frames take over.
  t.unseen({op:'unseen',on:false})
  assert.equal(timers.size,0)
  t.unseen({op:'unseen',on:true})
  await settle()
  resident[1]=resident[2]=512
  const [next]=timers.values();timers.clear();next()
  assert.equal(timers.size,0,'it stops once the menu has its maps')
  assert.equal(events.filter(e=>e[0]==='full').length,2)
  assert.equal(events.filter(e=>e[0]==='get').length,2,'other maps wait for a camera')
})

test('mesh requests index sparse IDs once per catalogue and follow live switches',()=>{
  const {ctx,pageFile}=stream([])
  const a={id:73090,name:'facade'},b={id:73090,name:'rooftop'}
  let scans=0
  const first=ctx.scenery.pages=[a,{id:0,name:'start'},b]
  first[Symbol.iterator]=function(){scans++;return Array.prototype[Symbol.iterator].call(this)}
  assert.equal(pageFile(0).name,'start')
  assert.equal(pageFile(1),undefined)
  assert.equal(pageFile(a.id),a)
  ctx.scenery.pages=[b]
  assert.equal(pageFile(a.id),b)
  ctx.scenery.pages=first
  assert.equal(pageFile(a.id),a)
  assert.equal(scans,1)
})

test('a threaded reader retains page order, drops stale results and falls back after a worker error',()=>{
  const t=stream([])
  const {ctx,events}=t
  const page=id=>({id,bytes:new Uint8Array([id])})
  let ready=false
  ctx.pageWorker={}
  ctx.renderer.preparePage=id=>({id,free:()=>events.push(['free',id])})
  ctx.renderer.uploadPage=job=>{
    if(!ready)return false
    events.push(['staged',job.id])
    return true
  }
  ctx.complete.push(page(1),page(2))
  t.tick()
  assert.deepEqual(ctx.complete.map(p=>p.id),[1,2])
  assert.deepEqual(events,[])
  ready=true
  t.tick()
  assert.deepEqual(events,[['staged',1],['free',1],['staged',2],['free',2]])
  ready=false
  ctx.complete.push(page(3))
  t.tick()
  t.reset()
  assert.deepEqual(events.at(-1),['free',3])
  ctx.complete.push(page(4))
  t.tick()
  ctx.pageWorker=null
  t.tick()
  assert.deepEqual(events.slice(-2),[['page',4],['free',4]])
})

function threaded(pages){
  const lab=stream([],{pages}),workers=[],saves=[]
  const {ctx}=lab
  Object.assign(ctx,{
    readerURL:'runtime.mjs?geometry-reads',pageWorker:{},explicitTransfer:null,
    manifest:{files:Object.fromEntries(ctx.scenery.pages.map(p=>['scenery/'+p.name+'.mesh',{sha256:'sig'+p.id}]))},
    kept:{add:(...a)=>saves.push(a),write(){}},
    Worker:class{
      constructor(url){assert.equal(url,ctx.readerURL);workers.push(this)}
      postMessage(request){this.request=request}
      terminate(){this.stopped=true}
    }
  })
  return {...lab,workers,saves}
}

test('geometry readers receive a pinned raw bootstrap only when usable',()=>{
  for (const direct of [false,true]) {
    const {ctx,workers,tick}=threaded(2)
    const pin={bytes:190000,sha256:'f'.repeat(64)}
    if (direct) pin.brotli={direct:1}
    ctx.manifest.files['transfer.mjs']={}
    ctx.manifest.files['transfer.wasm']=pin
    tick()
    assert.equal(workers[0].request.decoder,direct?false:pin)
  }
})

test('page reads are bounded and the next scene cannot receive even a queued reply from the previous worker',()=>{
  const {ctx,workers,tick,reset,saves,events}=threaded(80)
  tick()
  const old=workers[0]
  assert.equal(old.request.store,true)
  assert.equal(old.request.files.length,64)
  assert.equal(old.request.files[0].pin.sha256,'sig1')
  tick()
  assert.equal(ctx.activePages,64)
  old.onmessage({data:[{sum:'sig1',url:'page1'}, {id:1,bytes:Uint8Array.of(11)}, {id:2,error:'mismatch'}]})
  assert.equal(ctx.activePages,62)
  assert(ctx.failed.has(2))
  assert.deepEqual(saves,[['sig1','page1']])
  assert.equal(ctx.complete.length,1)
  reset()
  assert(old.stopped)
  assert.equal(ctx.activePages,0)
  ctx.held.clear()
  ctx.failed.clear()
  tick()
  assert.equal(workers.length,2)
  old.onmessage({data:[{id:3,bytes:Uint8Array.of(0)}, {id:4,error:'stale'}]})
  assert.equal(ctx.failed.size,0)
  assert.equal(ctx.activePages,64)
  assert.equal(ctx.complete.length,0)
  workers[1].onmessage({data:[{id:3,bytes:Uint8Array.of(1)}]})
  tick()
  assert.deepEqual(events,[['page',3]])
})

test('a stopped page worker reissues only outstanding reads and never leaks a slot',async()=>{
  const {ctx,workers,tick,events}=threaded(3)
  tick()
  const reader=workers[0]
  reader.onmessage({data:[{id:2,bytes:Uint8Array.of(9)}]})
  reader.onerror({})
  assert(reader.stopped)
  assert.deepEqual(events,[['get','scenery/page0.mesh'],['get','scenery/page2.mesh']])
  assert.equal(ctx.activePages,2)
  await settle()
  reader.onmessage({data:[{id:1,error:'late'}]})
  assert.equal(ctx.activePages,0)
  assert.equal(ctx.complete.length,3)
  tick()
  assert.deepEqual(events.slice(-3),[['page',2],['page',1],['page',3]])
  assert.equal(ctx.failed.size,0)
})

test('the geometry reader uses the original per-file pin, batches transfers and leaves cached writes with the owner',async()=>{
  const {ctx,fetchPages}=stream([])
  const sent=[],seen=[],queued=[]
  let opens=0
  Object.assign(ctx,{
    manifest:null,kept:null,explicitTransfer:null,
    openPageStore:async()=>{opens++;return {}},
    setTimeout:cb=>queued.push(cb),
    postMessage:(batch,transfer)=>sent.push([batch,transfer]),
    asset:async url=>{
      const sig=ctx.manifest.files[url].sha256
      seen.push(sig)
      if(sig==='wrong')throw Error('Mismatch')
      ctx.kept.add(sig,url)
      return Uint8Array.of(11)
    }
  })
  const read=(id,sha256)=>fetchPages({files:[{id,url:'scenery/'+id,pin:{sha256}}],store:true})
  await Promise.all([read(3,'good'),read(1,'wrong')])
  await settle()
  assert.equal(opens,1)
  assert.deepEqual(seen,['good','wrong'])
  assert.equal(queued.length,1)
  queued.shift()()
  const [[batch,buffers]]=sent
  assert.equal(batch.length,3)
  assert.equal(batch.find(x=>x.id===1).error,'Error: Mismatch')
  assert.equal(batch.find(x=>x.sum).sum,'good')
  assert.equal(buffers.length,1)
  assert.equal(buffers[0],batch.find(x=>x.id===3).bytes.buffer)
  assert.equal(Object.keys(ctx.manifest.files).length,0)
})
