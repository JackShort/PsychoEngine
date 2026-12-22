import assert from 'node:assert/strict'
import test from 'node:test'
import vm from 'node:vm'
import {initFixture,previewFiles} from '../runtime/harness.mjs'

// Exercise the browser-side reader passed to page.evaluate without a GPU.
function reader(fetch,previewRanges=true){
  const code=String(initFixture)
  const start=code.indexOf('const fetchItem='),end=code.indexOf('const start=performance',start)
  assert(start>=0&&end>start)
  return vm.runInNewContext(code.slice(start,end)+'\nfetchItem',
    {content:'app',fetch,previewRanges,TextDecoder,Uint8Array})
}
function request(deliver,name,headers={}){
  return deliver({
    request:()=>({headers:()=>headers}),
    abort:()=>{throw Error('aborted')},
    fulfill:reply=>reply
  },name,'application/octet-stream')
}
const range=start=>({'x-preview-ranges':'1',range:'bytes='+start+'-'})

test('private preview reconstructs concurrent large files from one verified read per file',async()=>{
  const text='xx🌲 — woods',mesh=Buffer.from([0,1,2,3,0,248,255,18,99,0,4,27,51])
  const files={'app/mesh':mesh,'app/world':Buffer.from(text)}
  const reads=[],sizes=[]
  const deliver=previewFiles(name=>{reads.push(name);return files[name]},4)
  const fetchItem=reader(async(name,{headers})=>{
    const {body,status,headers:reply}=await request(deliver,name,Object.fromEntries(new Headers(headers)))
    assert.equal(status,206)
    sizes.push(body.length)
    return new Response(body,{status,headers:reply})
  })
  const [data,world]=await Promise.all([fetchItem('mesh'),fetchItem('world',true)])
  assert.deepEqual(Buffer.from(data),mesh)
  assert.equal(world,text)
  assert.deepEqual(reads,['app/mesh','app/world'])
  assert(sizes.length>2&&sizes.every(n=>n>0&&n<=4))
  await fetchItem('mesh')
  assert.equal(reads.length,3)
})

test('non-participating clients and small files get a whole response',async()=>{
  const deliver=previewFiles(name=>Buffer.from(name),4)
  for(const [name,headers] of [['player.wasm',{}],['audio.wav',{range:'bytes=0-'}],['meta',range(0)]]){
    const {status=200,body}=await request(deliver,name,headers)
    assert.equal(status,200)
    assert.equal(body.toString(),name)
  }
  assert.equal(await reader((url,options)=>{
    assert.equal(options,undefined)
    return new Response('whole')
  },false)('regular',true),'whole')
})

test('preview refuses out-of-order requests and malformed or truncated replies',async()=>{
  const deliver=previewFiles(()=>Buffer.alloc(8),4)
  await assert.rejects(request(deliver,'mesh',range(4)),/aborted/)
  await request(deliver,'mesh',range(0))
  await assert.rejects(request(deliver,'mesh',range(5)),/aborted/)
  await request(deliver,'mesh',range(4))
  await assert.rejects(request(deliver,'mesh',range(4)),/aborted/)
  for(const value of ['bytes 0-3/8','bytes 4-7/9','bytes 4-6/8','bad']){
    let first=true
    const fetchItem=reader(()=>{
      const headers={'Content-Range':first?'bytes 0-3/8':value}
      first=false
      return new Response('abcd',{status:206,headers})
    })
    await assert.rejects(fetchItem('mesh'),/Invalid preview range/)
  }
})
