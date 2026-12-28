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
  // The cache keeps its own copy of the compressed bytes.
  assert.notEqual(dec.calls[0].args[0],v.cache.get('materials/3-v0-2-1.mat'))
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
  assert.deepEqual([...v.cache.keys()],['materials/1-v0-2-0.mat','materials/1-v0-1-0.mat'])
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
