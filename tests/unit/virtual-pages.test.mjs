import {StreamPolicy} from '../runtime/display-player.mjs'
const streamPolicy=new StreamPolicy()
import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'

// Exercise the worker's virtual page streamer without a GPU or network.
const runtime=readFileSync(new URL('../../web/runtime.mjs',import.meta.url),'utf8')
const start=runtime.indexOf('class VirtualPages{')
const end=runtime.indexOf('// End of VirtualPages.',start)
assert(start>=0&&end>start)
const VirtualPages=vm.runInNewContext(runtime.slice(start,end)+';VirtualPages',{performance,streamPolicy})

// Deferred promises the test settles by hand.
function control(){
  const calls=[]
  const call=(...args)=>{let resolve,reject;const p=new Promise((a,b)=>{resolve=a;reject=b});calls.push({args,resolve,reject});return p}
  return {calls,call}
}
const flush=()=>new Promise(r=>setImmediate(r))
const page=(slot,level,x,y,mask)=>[slot,level,x,y,mask]
const requests=(...pages)=>new Uint32Array(pages.flat())

test('fetches two pages at once, decodes one and serves only masked tiles',async()=>{
  const net=control(),dec=control()
  const v=new VirtualPages({fetch:net.call,decode:dec.call})
  assert.equal(v.limit,128*1024*1024)
  const want=requests(page(3,0,2,1,0b1100),page(3,1,1,0,1<<9),page(3,2,0,0,1<<6))
  v.pump(want,1)
  assert.deepEqual(net.calls.map(c=>c.args[0]),['materials/3-v0-2-1.mat','materials/3-v1-1-0.mat'])
  // Repeated requests while in flight start nothing new.
  v.pump(want,1)
  assert.equal(net.calls.length,2)
  net.calls[0].resolve(new Uint8Array(100))
  await flush()
  v.pump(want,1)
  // The third page takes the free fetch. The cached first page decodes.
  assert.equal(net.calls.length,3)
  assert.equal(dec.calls.length,1)
  assert.deepEqual([dec.calls[0].args[1],dec.calls[0].args[2]],[0b1100,1])
  // The request already owns this ticket. Do not duplicate its compressed data.
  assert.equal(dec.calls[0].args[0],v.cache.get('materials/3-v0-2-1.mat'))
  net.calls[1].resolve(new Uint8Array(50))
  await flush()
  v.pump(want,1)
  assert.equal(dec.calls.length,1,'one decode at a time')
  dec.calls[0].resolve(new Uint8Array([7]))
  await flush()
  const item=v.take()
  assert.equal(item.slot,3)
  assert.deepEqual([...item.packet],[7])
  assert.equal(v.take(),null)
  // The renderer stops asking for tiles it holds.
  v.pump(requests(page(3,1,1,0,1<<9),page(3,2,0,0,1<<6)),1)
  assert.equal(dec.calls.length,2)
  assert.equal(dec.calls[1].args[1],1<<9)
})

test('decodes as many pages at once as there are decoders',async()=>{
  const net=control(),dec=control()
  let decoders=1
  const v=new VirtualPages({fetch:net.call,decode:dec.call,fetches:4,decodes:()=>decoders})
  const want=requests(...[0,1,2,3,4].map(x=>page(3,0,x,0,1)))
  v.pump(want,1)
  assert.equal(net.calls.length,4)
  for(const c of net.calls)c.resolve(new Uint8Array(10))
  await flush()
  v.pump(want,1)
  assert.equal(dec.calls.length,1)
  decoders=2
  v.pump(want,1)
  assert.equal(dec.calls.length,2)
  // Every page that is ready can be taken in the same frame.
  for(const c of dec.calls)c.resolve(new Uint8Array(1))
  await flush()
  assert.deepEqual([v.take()?.name,v.take()?.name,v.take()],['materials/3-v0-0-0.mat','materials/3-v0-1-0.mat',null])
})

test('keeps recent compressed pages within the limit and serves a returning camera',async()=>{
  const net=control(),dec=control()
  const v=new VirtualPages({fetch:net.call,decode:dec.call,limit:250,fetches:4})
  v.pump(requests(page(1,0,0,0,1),page(1,0,1,0,1),page(1,0,2,0,1)),1)
  for(const c of net.calls)c.resolve(new Uint8Array(100))
  await flush()
  // Three pages of 100 bytes against 250: the oldest goes.
  assert.equal(v.cached,200)
  assert.deepEqual([...v.cache.keys()],['materials/1-v0-1-0.mat','materials/1-v0-2-0.mat'])
  v.pump(requests(page(1,0,1,0,3)),1)
  assert.equal(net.calls.length,3,'a cached page needs no fetch')
  assert.equal(v.stats.hits,1)
  // A hit promotes the page in compiled policy, independent of Map order.
  v.pump(requests(page(1,0,3,0,1)),1)
  net.calls[3].resolve(new Uint8Array(100))
  await flush()
  assert.deepEqual([...v.cache.keys()],['materials/1-v0-1-0.mat','materials/1-v0-3-0.mat'])
  assert(v.stats.peakCached<=250)
})

test('failures and level changes drop work without retry storms',async()=>{
  const net=control(),dec=control()
  const v=new VirtualPages({fetch:net.call,decode:dec.call,idle:3})
  const want=requests(page(2,0,0,0,1))
  v.pump(want,1)
  net.calls[0].reject(Error('Content has changed'))
  await flush()
  v.pump(want,1)
  v.pump(want,1)
  assert.equal(net.calls.length,1,'a failed page is not fetched again')
  assert.equal(v.report().failedPages,1)
  // A level change forgets the failure and drops late results.
  v.reset()
  v.pump(want,1)
  assert.equal(net.calls.length,2)
  v.reset()
  net.calls[1].resolve(new Uint8Array(10))
  await flush()
  assert.equal(v.cache.size,0)
  assert.equal(v.loading,0)
  // The decoder stays alive while requests keep coming, then may stop.
  const quiet=new VirtualPages({fetch:net.call,decode:dec.call,idle:3,fetches:0})
  assert(!quiet.busy)
  quiet.pump(want,1)
  assert(quiet.busy)
  for(let i=0;i<3;i++)quiet.pump(new Uint32Array(),1)
  assert(!quiet.busy)
})

test('a compressed page larger than the budget bypasses cache once without evicting a hit',async()=>{
  const net=control(),dec=control()
  const v=new VirtualPages({fetch:net.call,decode:dec.call,limit:10,fetches:1})
  const a=requests(page(1,0,2,0,7)),b=requests(page(1,0,3,0,4))
  v.pump(a,1)
  net.calls[0].resolve(new Uint8Array(8))
  await flush()
  v.pump(a,1);v.pump(b,1)
  const single=new Uint8Array(24)
  net.calls[1].resolve(single)
  await flush()
  v.pump(b,1);v.pump(requests(page(1,0,3,0,4),page(1,0,4,0,4)),1)
  assert.equal(net.calls.length,2,'unserved one-shot still owns a read slot')
  assert.equal(dec.calls.length,1)
  assert.equal(v.cached,8)
  dec.calls[0].resolve(new Uint8Array([1]))
  await flush()
  assert.equal(v.take().name,'materials/1-v0-2-0.mat')
  v.pump(b,1)
  assert.equal(dec.calls.length,2)
  assert.equal(dec.calls[1].args[0],single,'no duplicate copy of uncached data')
  assert.equal(dec.calls[1].args[1],4)
  dec.calls[1].resolve(new Uint8Array([2]))
  await flush()
  v.pump(b,1)
  assert.equal(net.calls.length,2,'ready page remains pending until upload')
  assert.equal(v.take().name,'materials/1-v0-3-0.mat')
  v.pump(a,1)
  assert.equal(net.calls.length,2,'oversize did not evict the older hit')
})

test('decode and device rejection suppress repeated work until explicit retry',async()=>{
  const net=control(),dec=control()
  const v=new VirtualPages({fetch:net.call,decode:dec.call})
  const want=requests(page(3,0,2,1,1))
  v.pump(want,1)
  net.calls[0].resolve(new Uint8Array(8))
  await flush()
  v.pump(want,1)
  dec.calls[0].reject(Error('bad payload'))
  await flush()
  v.pump(want,1)
  assert.equal(dec.calls.length,1)
  assert.equal(v.retry(),1)
  assert.equal(v.retry(),0)
  v.pump(want,1)
  dec.calls[1].resolve(new Uint8Array([1]))
  await flush()
  v.uploadFailed(v.take())
  v.pump(want,1)
  assert.equal(dec.calls.length,2)
  assert.equal(v.report().failedPages,1)
  assert.equal(v.report().applied,0)
  assert.equal(v.retry(),1)
  v.pump(want,1)
  v.reset()
  dec.calls[2].resolve(new Uint8Array([2]))
  await flush()
  assert.equal(v.take(),null)
  assert.equal(v.report().failedPages,0)
})

test('borrowed pages return on success and decode failure, never after eviction or reset',async()=>{
  for(const final of ['success','error','lost','evicted','reset']){
    const net=control(),dec=control()
    const v=new VirtualPages({fetch:net.call,decode:dec.call,limit:4})
    const name=VirtualPages.file(1,0,0,0), want=requests(page(1,0,0,0,1))
    const original=Uint8Array.of(1,2,3,4)
    v.pump(want,1)
    net.calls[0].resolve(original)
    await flush()
    v.pump(want,1)
    const job=dec.calls[0], [source,,,restore]=job.args
    const transferred=structuredClone(source,{transfer:[source.buffer]})
    assert.equal(original.byteLength,0)
    assert.equal(v.cached,4)
    v.pump(want,1)
    assert.equal(dec.calls.length,1)
    if(final==='reset')v.reset()
    if(final==='evicted'){
      v.pump(requests(page(1,0,1,0,2)),1)
      net.calls[1].resolve(Uint8Array.of(4,3,2,1))
      await flush()
      assert(!v.cache.has(name))
    }
    if(final!=='lost')restore(structuredClone(transferred,{transfer:[transferred.buffer]}))
    if(final==='error'||final==='lost')job.reject(Error(final))
    else job.resolve(Uint8Array.of(1))
    await flush()
    if(final==='reset'){
      assert.equal(v.cached,0)
      assert.equal(v.take(),null)
    }else if(final==='evicted'){
      assert.equal(v.cached,4)
      assert(!v.cache.has(name))
      assert.equal(v.take().slot,1)
    }else if(final==='lost'){
      assert(!v.cache.has(name))
      assert.equal(v.cached,0)
      assert.equal(v.retry(),1)
      v.pump(want,1)
      assert.equal(net.calls.length,2)
    }else{
      assert.deepEqual([...v.cache.get(name)],[1,2,3,4])
      if(final==='success')assert.equal(v.take().slot,1)
      else assert.equal(v.retry(),1)
      v.pump(want,1)
      assert.equal(net.calls.length,1)
      assert.equal(dec.calls.length,2)
    }
  }
})

test('material worker transfers borrowed input back with either result',()=>{
  const code=readFileSync(new URL('../../web/materials.mjs',import.meta.url),'utf8').replace(/^import .*$/m,'')
  const replies=[]
  const ctx={self:{},initSync:()=>({memory:new WebAssembly.Memory({initial:1})}),
    prepare_virtual_page:(bytes,ok)=>{if(!ok)throw Error('bad tile');return Uint8Array.of(bytes[0])},
    postMessage:(message,transfer)=>replies.push(structuredClone(message,{transfer}))}
  vm.runInNewContext(code,ctx)
  ctx.self.onmessage({data:{module:true}})
  for(const borrowed of [false,true])for(const mask of [0,1]){
    const bytes=Uint8Array.of(17,31)
    ctx.self.onmessage({data:{id:8,virtual:{mask,format:1},bytes,borrowed}})
    const reply=replies.shift()
    if(mask)assert.deepEqual([...reply.tile],[17])
    else assert.match(reply.error,/bad tile/)
    assert.equal(bytes.byteLength,borrowed?0:2)
    if(borrowed)assert.deepEqual([...reply.source],[17,31])
    else assert.equal(reply.source,undefined)
  }
})

test('a compressed page larger than the budget reaches its decoder once without evicting resident data',async()=>{
  for(const limit of [0,32]){
    const net=control(),dec=control()
    const v=new VirtualPages({fetch:net.call,decode:dec.call,limit,fetches:1})
    const want=requests(page(1,0,0,0,1),page(1,0,0,0,1))
    // Seed one resident in the same book that performs admission.
    if(limit){
      v.pump(new Uint32Array(),1)
      const id=v.book.register()
      v.files.set('held',id);v.names[id]='held'
      assert.ok(v.book.store(id,limit))
      v.cache.set('held',new Uint8Array(limit))
      v.stats.peakCached=v.cached
    }
    v.pump(want,1)
    const packet=new Uint8Array(80).fill(91)
    net.calls[0].resolve(packet)
    await flush()
    // The consumer can change its tile mask and format while waiting.
    const changed=requests(page(1,0,0,0,9),page(1,0,0,0,9))
    for(let i=0;i<60;i++)v.pump(changed,2)
    assert.equal(net.calls.length,1)
    assert.equal(dec.calls.length,1)
    assert.equal(dec.calls[0].args[0],packet,'transfer the single-use buffer without another copy')
    assert.deepEqual(dec.calls[0].args.slice(1),[9,2])
    assert.equal(v.cached,limit)
    assert.equal(v.cache.has('held'),!!limit)
    assert.equal(v.stats.hits,0)
    dec.calls[0].resolve(new Uint8Array([19]))
    await flush()
    v.pump(want,1)
    assert.equal(net.calls.length,1)
    assert.deepEqual([...v.take().packet],[19])
    assert.equal(v.take(),null)
    assert.equal(v.report().applied,1)
    assert.equal(v.report().peakCached,limit)
    v.pump(want,1)
    assert.equal(net.calls.length,2,'a later miss requires another transfer')
  }
})

test('compressed arrivals retain bounded ownership through eviction, decoder pressure and withdrawal',async()=>{
  const net=control(),dec=control()
  let count=0
  const v=new VirtualPages({fetch:net.call,decode:dec.call,limit:10,fetches:2,decodes:()=>count})
  const want=requests(...[0,1,2,3].map(x=>page(1,0,x,0,1)))
  v.pump(want,1)
  const first=new Uint8Array(10),second=new Uint8Array(10)
  net.calls[0].resolve(first)
  net.calls[1].resolve(second)
  await flush()
  for(let i=0;i<30;i++)v.pump(want,1)
  assert.equal(net.calls.length,2,'no unbounded queue behind busy decoders')
  assert.equal(dec.calls.length,0)
  assert.equal(v.report().waiting,2)
  assert.equal(v.cached,10)
  count=1
  v.pump(want,1)
  assert.equal(dec.calls[0].args[0],first,'the evicted page is still available to its first consumer')
  assert.equal(net.calls.length,3)
  net.calls[2].resolve(new Uint8Array(20))
  dec.calls[0].resolve(new Uint8Array([1]))
  await flush()
  v.take()
  v.pump(new Uint32Array(),1)
  assert.equal(dec.calls.length,1,'withdrawn requests are never decoded')
  assert.equal(v.report().waiting,0)
  v.pump(requests(page(1,0,2,0,4)),1)
  assert.equal(net.calls.length,4)
  assert.equal(v.cached,10)
  assert.equal(v.report().peakCached,10)
})

test('failed and stale one-shot results respect explicit retry and level changes',async()=>{
  const net=control(),dec=control()
  const v=new VirtualPages({fetch:net.call,decode:dec.call,limit:1})
  const want=requests(page(3,2,1,2,7))
  const submit=async i=>{
    v.pump(want,1)
    net.calls[i].resolve(new Uint8Array([9,i]))
    await flush()
    v.pump(want,1)
    assert.equal(dec.calls.length,i+1)
  }
  await submit(0)
  dec.calls[0].reject(Error('bad payload'))
  await flush()
  v.pump(want,1)
  assert.equal(net.calls.length,1)
  assert.equal(v.report().failedPages,1)
  assert.equal(v.retry(),1)
  await submit(1)
  v.reset()
  await submit(2)
  dec.calls[1].resolve(new Uint8Array([1]))
  await flush()
  assert.equal(v.take(),null)
  assert.equal(v.report().decoding,1)
  dec.calls[2].resolve(new Uint8Array([2]))
  await flush()
  assert.deepEqual([...v.take().packet],[2])
  assert.equal(v.report().decoding,0)
  assert.equal(v.report().cachedBytes,0)
})

test('decoder transfers preserve shared source views and current request priority',async()=>{
  for(const limit of [0,16]){
    const net=control(),dec=control()
    const v=new VirtualPages({fetch:net.call,decode:dec.call,limit,fetches:2})
    const a=page(2,0,0,0,2), b=page(2,0,1,0,4)
    v.pump(requests(a,b),1)
    const joint=Uint8Array.of(1,2,3,4,5,6,7,8)
    net.calls[0].resolve(joint.subarray(0,4))
    net.calls[1].resolve(joint.subarray(4))
    await flush()
    v.pump(requests(b,a),2)
    assert.equal(dec.calls.length,1)
    const [source,mask,format,restore]=dec.calls[0].args
    assert.deepEqual([mask,format],[4,2])
    const moved=structuredClone(source,{transfer:[source.buffer]})
    assert.deepEqual([...moved],[5,6,7,8])
    assert.deepEqual([...joint],[1,2,3,4,5,6,7,8])
    if(limit)restore(moved)
    dec.calls[0].resolve(Uint8Array.of(11))
    await flush()
    assert.equal(v.take().name,VirtualPages.file(2,0,1,0))
    v.pump(requests(a),2)
    assert.deepEqual([...dec.calls[1].args[0]],[1,2,3,4])
  }
})
