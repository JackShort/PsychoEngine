import assert from 'node:assert/strict'
import test from 'node:test'
import {createHash} from 'node:crypto'
import {LevelStream} from '../../web/levels.mjs'

const checksum=bytes=>createHash('sha256').update(bytes).digest('hex')
const utf8=text=>new TextEncoder().encode(text)
const model='scenery/foundation.mesh'
const part='scenery/foundation-extra.mesh'
const sky='world.sky'
const coarse='materials/coarse.mat'
const meta='scenery.json'
const cursor=id=>({
  id,levelStatus(){return JSON.stringify({id:this.id})},
  navigationCopy(){return cursor(this.id)},tick:()=>0,ended:()=>false,
  free(){this.done=true}
})
function fixture({ids='abc',limit,enabled=true,stream=false,cells=false}={}){
  const data={},files={},reads=[],checks=[],events=[]
  const scenes=Object.fromEntries([...ids].map(id=>[id,id==='a'?'':'levels/'+id.repeat(20)+'/']))
  const pin=(name,bytes)=>{
    files[name]={bytes:bytes.length,sha256:checksum(bytes)}
    data[name]=bytes
  }
  for(const [id,prefix] of Object.entries(scenes)){
    pin(prefix+meta,utf8(JSON.stringify({id})))
    pin(prefix+model,utf8(id+'1'))
    pin(prefix+part,utf8(id+'2'))
    pin(prefix+coarse,utf8(id+'3'))
    pin(prefix+sky,utf8(id+'4'))
  }
  const checked=async(name,bytes,file)=>{
    checks.push(name)
    assert.equal(bytes.byteLength,file.bytes)
    assert.equal(checksum(bytes),file.sha256)
  }
  const initial={
    prefix:'',meta:data[meta].slice(),base:utf8('a1a2'),
    materials:data[coarse].slice(),sky:data[sky].slice(),scenery:{id:'a'},
  }
  const state={game:cursor('a'),active:initial}
  const levels=new LevelStream({version:1,initial:'a',scenes,stream,cells},files,{
    sealed:enabled?{meta:initial.meta,checked,limit}:null,
    policy:{pe_level_observe:()=>0},timeoutMs:5000,now:Date.now,
    resident:()=>state.active,publish(bundle){if(bundle)state.active=bundle},
    send(_name,e){events.push(e)},
    async asset(name,_,signal,__idx,__end,into){
      assert(!signal.aborted)
      reads.push(name)
      if(!into)return data[name].slice()
      into.set(data[name])
      return into
    }
  })
  const render={
    async prepareLevel(_g,id,raw){assert.equal(JSON.parse(raw).id,id);return {free(){}}},
    commitLevel(){if(state.reject)throw Error('rejected');return false}
  }
  const visit=async(id,opening=id)=>{
    reads.length=checks.length=events.length=0
    state.game=await levels.navigate(state.game,render,next=>{next.id=id},null,opening)
    assert.equal(state.game.id,id)
    assert.equal(state.active.scenery.id,id)
    assert.equal(state.active.prefix,scenes[id])
    return !!events.at(-1)?.reused
  }
  return {levels,state,visit,pin,initial,scenes,checks,reads}
}

test('sealed bytes avoid repeated reads on A → B → C → A, preserving split parts and fresh metadata',async()=>{
  const {visit,initial,state,checks,reads}=fixture()
  assert(!await visit('b'))
  assert(!await visit('c'))
  initial.scenery.id='edited'
  assert(await visit('a'))
  assert.deepEqual(reads,[])
  assert.deepEqual(checks,[meta,model,part,coarse,sky])
  assert.equal(state.active.base,initial.base)
  assert.equal(state.active.materials,initial.materials)
  assert.equal(state.active.sky,initial.sky)
  assert.notEqual(state.active.scenery,initial.scenery)
  assert(await visit('b'))
  assert(await visit('c'))
})

test('a rejected replacement preserves owner and bytes, a retry can reuse both',async()=>{
  const {visit,state}=fixture()
  await visit('b')
  const before=state.game,active=state.active
  state.reject=true
  await assert.rejects(visit('a'),/rejected/)
  assert.equal(state.game,before)
  assert.equal(before.done,undefined)
  assert.equal(state.active,active)
  state.reject=false
  assert(await visit('a'))
  assert(await visit('b'))
})

test('current pins are checked again for metadata, both foundation parts, materials and sky',async()=>{
  for(const file of [meta,model,part,coarse,sky]){
    const {visit,initial,reads}=fixture()
    await visit('b')
    const bytes=file===meta?initial.meta:file===coarse?initial.materials:file===sky?initial.sky:initial.base
    bytes[file===part?2:0]^=1
    assert(!await visit('a'),file)
    assert(reads.includes(file),file)
  }
  const {visit,pin,reads,state}=fixture()
  await visit('b')
  pin(part,utf8('a9'))
  assert(!await visit('a'))
  assert(reads.includes(part))
  assert.deepEqual(state.active.base,utf8('a1a9'))
})

test('detached or oversized backing stores miss safely and cancellation skips fallback reads',async()=>{
  for(const mode of ['detached','large']){
    const {visit,initial,reads}=fixture()
    if(mode==='large')initial.base=new Uint8Array(5000).subarray(0,4)
    await visit('b')
    if(mode==='detached')structuredClone(initial.base,{transfer:[initial.base.buffer]})
    assert(!await visit('a'))
    assert(reads.includes(model))
  }
  const {levels,visit,reads}=fixture()
  await visit('b')
  reads.length=0
  const abort=new AbortController()
  abort.abort()
  await assert.rejects(levels.fetch('a',abort,{},true),/cancel|timed out/)
  assert.deepEqual(reads,[])
  assert(await visit('a'))
})

test('two cold slots charge actual bytes and active metadata, eviction drops the oldest',async()=>{
  // Production opts in on high-memory desktops only. A caller can reduce
  // this budget, never raise it by requesting a larger private cache.
  assert.equal(fixture().levels.bundles.limit,168*1024*1024)
  assert.equal(fixture({limit:Infinity}).levels.bundles.limit,168*1024*1024)
  const {visit}=fixture({ids:'abcd'})
  for(const id of ['b','c','d'])assert(!await visit(id))
  assert(!await visit('a'))
  assert(await visit('c'))
  // Each package is 18 bytes including 10 metadata bytes.
  const tight=fixture({limit:45})
  await tight.visit('b')
  await tight.visit('c')
  assert(!await tight.visit('a'))
  const exact=fixture({limit:46})
  await exact.visit('b')
  await exact.visit('c')
  assert(await exact.visit('a'))
})

test('single, streamed, authored cell and unsealed games do not retain bundles, restores use normal reads',async()=>{
  for(const options of [{ids:'a'},{stream:true},{cells:{}},{enabled:false}]){
    assert.equal(fixture(options).levels.bundles,undefined)
  }
  const {visit,reads}=fixture()
  await visit('b')
  assert(!await visit('a',null))
  assert(reads.length>0)
  assert(!await visit('b'))
})
