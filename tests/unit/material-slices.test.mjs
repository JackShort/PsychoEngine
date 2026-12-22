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
function stream(requests,{pages=0,prepare=decoded}={}){
  const events=[],packets=[],warnings=[]
  const ctx={
    activeLoads:0,loadGeneration:1,backgroundRequest:false,levelPrefix:'',AbortController,streamAbort:new AbortController(),
    virtualPages:{reset(){}},
    decoder:null,complete:[],held:new Set(),failed:new Set(),failedDetails:new Map(),materialRequests:requests.slice(),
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
    functions('nextGeneration','selectLevel'),
    functions('nextMaterial','connectOptions'),
    functions('backgroundError','state'),
    ';({tick:stream,reset:nextGeneration,status:earlyMaterials})'
  ].join('\n'),ctx)
  return {ctx,...api,events,packets,warnings}
}

test('one staged packet yields to pages and prevents further large downloads until committed',async()=>{
  const t=stream([layer(9),layer(6,1024)],{pages:12})
  const {ctx,events,packets}=t
  let peak=0
  for(let i=0;i<35;i++){
    const n=packets.length
    t.tick()
    assert(packets.length-n<=1)
    assert(ctx.activeLoads<=2)
    peak=Math.max(peak,ctx.activeLoads+ctx.complete.length)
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
  assert.equal(events.filter(e=>e[0]==='page').length,12)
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
  const t=stream([layer(7,512),{...layer(1,512),early:true},{...layer(1),early:true}],{pages:1})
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
