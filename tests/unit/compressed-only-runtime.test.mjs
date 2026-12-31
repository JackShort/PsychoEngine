// Verify compressed-only (.br only) assets load through runtime.mjs even when
// a CDN like Cloudflare Workers responds with Content-Encoding: br on world.json.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import {brotliCompressSync, constants} from 'node:zlib'
import {decoderBytes,unpack} from '../runtime/transfer-player.mjs'

const sha = bytes => createHash('sha256').update(bytes).digest('hex')

function encodeStandalone(plain) {
  return brotliCompressSync(plain, {
    params: {
      [constants.BROTLI_PARAM_QUALITY]: 8,
      [constants.BROTLI_PARAM_LGWIN]: 22,
    },
  })
}

test('worker text reads short and expanded replies from a shared Wasm heap',()=>{
  const source=fs.readFileSync(path.resolve('web/runtime.mjs'),'utf8')
  const strings=source.slice(source.indexOf('const now = () => performance.now()'),source.indexOf('const message = e =>'))
  const reader=source.slice(source.indexOf('function readWasmOutString('),source.indexOf('function disposeAutoVideos()'))
  // Node accepts shared views where the browser's Encoding API rejects them.
  let received
  class BrowserDecoder extends TextDecoder {
    decode(view){
      assert.ok(!(view.buffer instanceof SharedArrayBuffer),'shared text passed to browser decoder')
      received=view
      return super.decode(view)
    }
  }
  const {text,read}=new Function('TextDecoder',strings+reader+';return {text,read:readWasmOutString}')(BrowserDecoder)
  const bytes=new TextEncoder().encode('café → 🐴')
  const memory=new WebAssembly.Memory({initial:1,maximum:1,shared:true})
  const write=(_,at,n)=>{
    new Uint8Array(memory.buffer,at,n).set(bytes.subarray(0,n))
    return bytes.length
  }
  const ex={memory,blood_alloc:n=>n<8?32:128,blood_free(){},value:write,again:write}
  for(const capacity of [64,4]){
    assert.equal(read(ex,'value','again',1n,capacity),'café → 🐴')
    assert.equal(received.buffer.byteLength,bytes.length)
  }
  assert.equal(text(bytes),'café → 🐴')
  assert.equal(received,bytes)
})

function loadRuntimeHelpers(baseUrl, manifest, fetchImpl, entries=[], decoderFetch) {
  const runtimeSource = fs.readFileSync(path.resolve('web/runtime.mjs'), 'utf8')
  const startIdx = runtimeSource.indexOf('let explicitTransfer')
  const endIdx = runtimeSource.indexOf('function nextGeneration()')
  assert.ok(startIdx > 0 && endIdx > startIdx, 'expected transfer/asset block in web/runtime.mjs')
  const snippet = runtimeSource
    .slice(startIdx, endIdx)
    .replaceAll('import.meta.url', JSON.stringify(baseUrl + 'runtime.mjs'))
    .replaceAll('self.location.origin', JSON.stringify(new URL(baseUrl).origin))
    .replaceAll(
      "import('./transfer.mjs')",
      `import(${JSON.stringify(new URL('../../web/transfer.mjs', import.meta.url).href)})`
    )
  const factory = new Function(
    'manifest',
    'performance',
    'fetch',
    `${snippet}\nreturn { transferFor, asset, liesWhole, setKept(v){kept=v}, setExplicit(v){ explicitTransfer = v } }`
  )
  const files = {...manifest.files}
  if (files['transfer.mjs'] && !('transfer.wasm' in files))
    files['transfer.wasm'] = {bytes:decoderBytes.length,sha256:sha(decoderBytes)}
  const request = (url,options) => String(url).endsWith('/transfer.wasm')
    ? decoderFetch ? decoderFetch(url,options) : new Response(decoderBytes)
    : fetchImpl(url,options)
  return factory({...manifest,files}, {getEntriesByName: () => entries}, request)
}

test('runtime loads compressed-only .br asset even when world.json uses Content-Encoding: br', async () => {
  const plain = Buffer.alloc(96 * 1024)
  for (let i = 0; i < plain.length; ++i) plain[i] = ((i * 7) + (i >> 5)) % 47
  const packed = encodeStandalone(plain)
  assert.ok(packed.length < plain.length)
  assert.ok(plain.equals(unpack(new Uint8Array(packed), plain.length)))

  const worldJson = Buffer.from(JSON.stringify({game: {}, scene: {entities: []}}))
  const worldBr = encodeStandalone(worldJson)
  const transferJs = fs.readFileSync(path.resolve('web/transfer.mjs'))

  const manifest = {
    files: {
      'transfer.mjs': {path: 'transfer.mjs', bytes: transferJs.length, sha256: sha(transferJs), startup: true},
      'world.json': {
        path: 'world.json', bytes: worldJson.length, sha256: sha(worldJson), startup: true,
        brotli: {bytes: worldBr.length, sha256: sha(worldBr)},
      },
      'scenery/bunker.mesh': {
        path: 'scenery/bunker.mesh',
        bytes: plain.length,
        transfer: packed.length,
        sha256: sha(plain),
        startup: false,
        brotli: {bytes: packed.length, sha256: sha(packed), direct: 1, only: 1},
      },
    },
  }

  const baseUrl = 'https://psychoengine.ai/app-0123456789abcdef0123/'
  const seen = []
  let tamper = false
  const fakeFetch = async (input) => {
    const url = typeof input === 'string' ? input : input.href
    const pathname = new URL(url).pathname
    seen.push(pathname)
    if (pathname.endsWith('/world.json')) {
      return new Response(worldJson, {
        status: 200,
        headers: {'Content-Type': 'application/json', 'Content-Encoding': 'br'},
      })
    }
    if (pathname.endsWith('/scenery/bunker.mesh.br')) {
      const body = tamper ? Buffer.concat([Buffer.of(packed[0] ^ 1), packed.subarray(1)]) : packed
      return new Response(body, {
        status: 200,
        headers: {'Content-Type': 'application/octet-stream'},
      })
    }
    return new Response('Not found', {status: 404})
  }

  const rt = loadRuntimeHelpers(baseUrl, manifest, fakeFetch)
  const worldRes = await fakeFetch(baseUrl + 'world.json')
  assert.equal(worldRes.headers.get('Content-Encoding'), 'br')
  // On Cloudflare, transferFor returns undefined because world.json arrived with Content-Encoding: br.
  const detected = rt.transferFor(worldRes)
  assert.equal(detected, undefined)
  rt.setExplicit(detected)

  // Compressed-only deferred mesh still loads via .br and decodes byte-for-byte.
  const decoded = await rt.asset('scenery/bunker.mesh')
  assert.equal(decoded.byteLength, plain.length)
  assert.ok(Buffer.from(decoded).equals(plain))
  assert.ok(seen.some(p => p.endsWith('/scenery/bunker.mesh.br')))
  assert.ok(!seen.some(p => p.endsWith('/scenery/bunker.mesh')), 'must not request absent uncompressed file')

  // Tampered .br bytes must fail digest verification without falling back to the absent raw URL.
  tamper = true
  seen.length = 0
  await assert.rejects(() => rt.asset('scenery/bunker.mesh'), /Content has changed/)
  assert.ok(seen.every(p => p.endsWith('/scenery/bunker.mesh.br')))
})

// A model's file goes straight to its place among the others. Not every browser has streams that
// fill the room they are given, so the ordinary ones have to do the same.
test('a file is read into the room that it is given', async () => {
  const plain = new Uint8Array(700_000).map((_, i) => (i * 31 + (i >> 9)) & 255)
  const file = {path: 'scenery/part.mesh', bytes: plain.length, transfer: plain.length, sha256: sha(plain), startup: true}
  const manifest = {files: {'scenery/part.mesh': file}}
  const steps = bytes => new ReadableStream({start(c) {
    for (let at = 0; at < bytes.length; at += 90_001) c.enqueue(bytes.slice(at, at + 90_001))
    c.close()
  }})
  for (const body of [bytes => bytes, steps]) {
    let sent = plain
    const rt = loadRuntimeHelpers('https://psychoengine.ai/app-0123456789abcdef0123/', manifest, async () => new Response(body(sent)))
    const read = into => rt.asset('scenery/part.mesh', false, undefined, null, undefined, into)
    const whole = new Uint8Array(plain.length + 20).fill(7), place = whole.subarray(10, 10 + plain.length)
    assert.equal(await read(place), place)
    assert.ok(Buffer.from(place).equals(plain))
    assert.ok([...whole.subarray(0, 10), ...whole.subarray(-10)].every(v => v === 7), 'nothing beside it is touched')
    for (const [wrong, message] of [[plain.slice(0, -1), /Incomplete/], [new Uint8Array([...plain, 1]), /Oversized/], [plain.slice().fill(3, 9, 12), /Content has changed/]]) {
      sent = wrong
      await assert.rejects(() => read(new Uint8Array(plain.length)), message)
    }
  }
})

test('a dictionary-encoded interface loads once and verifies both identities', async () => {
  const root = 'https://psychoengine.ai/app-0123456789abcdef0123/'
  const plain = Buffer.from('compression algorithm transformation structured dictionary')
  const encoded = Buffer.from('GzkA4KVAyPoQYISBRqpML78UaSyDcpEB', 'base64')
  const wire = {bytes: encoded.length, sha256: sha(encoded), direct: 1}
  const ui = {bytes: plain.length, sha256: sha(plain), startup: true, brotli: wire}
  const manifest = {files: {
    'transfer.mjs': {}, 'world.json': {brotli: {}}, 'interface.pui': ui
  }}
  const seen = []
  const rt = loadRuntimeHelpers(root, manifest, async url => {
    const name = new URL(url).pathname.split('/').at(-1)
    seen.push(name)
    assert.equal(name, 'interface.pui.br')
    return new Response(encoded)
  })
  rt.setExplicit(rt.transferFor(new Response('world')))
  for (const only of [0, 1]) {
    wire.only = only
    seen.length = 0
    assert.ok(plain.equals(await rt.asset('interface.pui')))
    assert.deepEqual(seen, ['interface.pui.br'])
  }
  wire.sha256 = sha(plain)
  await assert.rejects(rt.asset('interface.pui'), /Content has changed • interface\.pui\.br$/)
  wire.sha256 = sha(encoded)
  ui.sha256 = sha(encoded)
  await assert.rejects(rt.asset('interface.pui'), /Content has changed • interface\.pui$/)
})

test('startup probes every host observation before a player is present', async () => {
  const base='https://engine.example/game/'
  for(let bits=0;bits<32;bits++){
    const files={'player.js':{bytes:400, transfer:100, brotli:{}},'world.json':{brotli:bits&8?{}:null}}
    if(bits&1)files['transfer.mjs']={}
    if(bits&2)files['page.mesh']={startup:true,brotli:{direct:1}}
    const timing={encodedBodySize:bits&16?400:0}
    const rt=loadRuntimeHelpers(base,{files},()=>assert.fail('no network probe'),[timing])
    const world=new Response('',{headers:{'Content-Encoding':bits&4?'br':'identity'}})
    const expected=!!(bits&1 && bits&2 && !(bits&4) && bits&24)
    assert.equal(!!(await rt.transferFor(world)),expected,'boot observations '+bits)
    timing.contentEncoding='br'
    assert.equal(rt.transferFor(world),undefined,'already decoded script '+bits)
  }
})

test('optional sidecars can be absent, required ones cannot switch URL',async()=>{
  const base='https://engine.example/game/', name='page.mesh'
  const raw=Buffer.alloc(70000,7), packed=encodeStandalone(raw)
  const sidecar={bytes:packed.length,sha256:sha(packed),direct:1}
  const files={'transfer.mjs':{},[name]:{bytes:raw.length,sha256:sha(raw),brotli:sidecar}}
  for(const only of [0,1])for(const failure of [403,404,406,429,500,'codec','digest']){
    sidecar.only=only
    const seen=[],rt=loadRuntimeHelpers(base,{files},async (url,options)=>{
      const br=String(url).endsWith('.br')
      seen.push([br,options.cache])
      if(seen.length===1){
        if(typeof failure==='number')return new Response(null,{status:failure})
        if(failure==='digest')return new Response(Buffer.alloc(packed.length))
      }
      return new Response(br?packed:raw)
    })
    const reject=()=>{throw Error('decoder unavailable')}
    rt.setExplicit(failure==='codec'?reject:unpack)
    assert.deepEqual(Buffer.from(await rt.asset(name)),raw)
    // Only the packaged decoder is allowed for a required file.
    if(only&&failure==='codec')assert.deepEqual(seen,[[true,'default']])
    else assert.deepEqual(seen,[[true,'default'],[!!only||![403,404,406,'codec'].includes(failure),'reload']])
  }
  sidecar.only=1
  for(const direct of [0,1]){
    sidecar.direct=direct
    const rt=loadRuntimeHelpers(base,{files:{[name]:files[name]}},()=>assert.fail('invalid transfer'))
    await assert.rejects(()=>rt.asset(name),direct?/Missing Brotli decoder/:/Unsupported compressed file/)
  }
})

test('pending reads bypass old storage, bad cached pins drop once and cancellation never retries',async()=>{
  const base='https://engine.example/game/', name='page.mesh', raw=Buffer.from([3,4,1]), sum=sha(raw)
  const files={[name]:{bytes:raw.length,sha256:sum}}
  const events=[],rt=loadRuntimeHelpers(base,{files},async(url,{cache})=>{
    events.push(cache)
    return new Response(raw)
  })
  rt.setKept({
    async read(hash){assert.equal(hash,sum);events.push('keep');return new Response([1,2,3])},
    drop(hash){assert.equal(hash,sum);events.push('drop')},
    add(hash){assert.equal(hash,sum);events.push('add')},
  })
  assert.deepEqual(Buffer.from(await rt.asset(name)),raw)
  assert.deepEqual(events,['keep','drop','default','add'])
  events.length=0
  assert.deepEqual(Buffer.from(await rt.asset(name,false,null,{response:new Response(raw)})),raw)
  assert.deepEqual(events,[])
  rt.setKept(null)
  const abort=new AbortController()
  abort.abort()
  await assert.rejects(()=>rt.asset(name,false,abort.signal),{name:'AbortError'})
  assert.deepEqual(events,[])
})


test('a compressed foundation part is decoded directly into its signed slice', async () => {
  const raw=Buffer.alloc(1024*1024)
  for (let i=0;i<raw.length;i++)raw[i]=((i%7)+((i>>8)&3))*19
  const packed=encodeStandalone(raw), name='scenery/foundation-part.mesh'
  const file={bytes:raw.length,sha256:sha(raw),brotli:{only:1,direct:1,bytes:packed.length,sha256:sha(packed)}}
  const manifest={files:{'transfer.mjs':{},[name]:file}}
  const rt=loadRuntimeHelpers('https://engine.example/game/',manifest,async()=>new Response(packed))
  const all=new Uint8Array(raw.length+107).fill(211), place=all.subarray(8,8+raw.length)
  assert.equal(await rt.asset(name,false,undefined,null,undefined,place),place)
  assert.deepEqual(Buffer.from(place),raw)
  assert.ok(all.subarray(0,8).every(x=>x===211) && all.subarray(-99).every(x=>x===211))
  assert.throws(()=>unpack(packed,raw.length,place.subarray(0,raw.length-1)),/Unsupported/)
  assert.throws(()=>unpack(packed,raw.length,new Uint8Array(raw.length+1)),/Unsupported/)
  const overlapping=new Uint8Array(raw.length)
  overlapping.set(packed)
  assert.throws(()=>unpack(overlapping.subarray(0,packed.length),raw.length,overlapping),/Unsupported/)
  file.sha256='0'.repeat(64)
  await assert.rejects(()=>rt.asset(name,false,undefined,null,undefined,place),/Content has changed/)
})

test('plain static hosts authenticate and share a lazy decoder, including before player start',async()=>{
  const base='https://engine.example/game/'
  const raw=Buffer.from('compression algorithm transformation structured dictionary')
  const packed=Buffer.from('GzkA4KVAyPoQYISBRqpML78UaSyDcpEB','base64')
  const name='player_bg.wasm'
  const file={bytes:raw.length,sha256:sha(raw),brotli:{only:1,direct:1,bytes:packed.length,sha256:sha(packed)}}
  const pin={bytes:decoderBytes.length,sha256:sha(decoderBytes)}
  const files={'transfer.mjs':{},'transfer.wasm':pin,[name]:file}
  const sidecar=url=>{assert.equal(String(url),base+name+'.br');return new Response(packed)}
  let loads=0
  const boot=()=>{loads++;return new Response(decoderBytes)}
  const rt=loadRuntimeHelpers(base,{files},sidecar,[],boot)
  assert.equal(rt.transferFor(null),undefined)
  assert.equal(loads,0)
  for(const out of await Promise.all([rt.asset(name),rt.asset(name)]))assert.deepEqual(Buffer.from(out),raw)
  assert.equal(loads,1)
  for(const bad of [undefined,{...pin,bytes:1048577},{...pin,brotli:{only:1}},{...pin,brotli:{direct:1}}]){
    const badFiles={...files,'transfer.wasm':bad}
    const loader=loadRuntimeHelpers(base,{files:badFiles},sidecar,[],boot)
    await assert.rejects(loader.asset(name),/Missing Brotli decoder/)
  }
  assert.equal(loads,1)
  const wrong={...files,'transfer.wasm':{...pin,sha256:'0'.repeat(64)}}
  await assert.rejects(loadRuntimeHelpers(base,{files:wrong},sidecar,[],boot).asset(name),/Missing Brotli decoder/)
  assert.equal(loads,3)
  const offline=loadRuntimeHelpers(base,{files},sidecar,[],async()=>new Response(null,{status:404}))
  await assert.rejects(offline.asset(name),/Missing Brotli decoder/)
  // Preferred transfers can still use pinned originals. Stop trying the
  // optional sidecars after the helper was definitively unavailable.
  const lazy={...files,'world.json':{brotli:{}},[name]:{...file,startup:true,brotli:{...file.brotli,only:0}}}
  const seen=[]
  const optional=loadRuntimeHelpers(base,{files:lazy},url=>{
    seen.push(String(url))
    return new Response(String(url).endsWith('.br') ? packed : raw)
  },[],async()=>new Response(null,{status:404}))
  optional.setExplicit(optional.transferFor(new Response('')))
  assert.deepEqual(Buffer.from(await optional.asset(name)),raw)
  assert.deepEqual(Buffer.from(await optional.asset(name)),raw)
  assert.deepEqual(seen,[base+name+'.br',base+name,base+name])
})

test('a valid pin cannot make a truncated or stale decoder usable',async()=>{
  const root='https://static.example/game/'
  const file='interface.pui'
  const plain=Buffer.from('compression algorithm transformation structured dictionary')
  const packed=Buffer.from('GzkA4KVAyPoQYISBRqpML78UaSyDcpEB','base64')
  const stale=Buffer.from(decoderBytes)
  const offset=stale.indexOf('pe_decode')
  assert.ok(offset>=0)
  stale.write('zz_decode',offset)
  assert.ok(WebAssembly.validate(stale))
  const pin=bytes=>({bytes:bytes.length,sha256:sha(bytes)})
  for(const decoder of [stale,decoderBytes.subarray(0,-1)]){
    const files={
      'transfer.mjs':{},'transfer.wasm':pin(decoder),
      [file]:{...pin(plain),brotli:{...pin(packed),direct:1,only:1}}
    }
    const rt=loadRuntimeHelpers(root,{files},url=>{
      assert.equal(String(url),root+file+'.br')
      return new Response(packed)
    },[],()=>new Response(decoder))
    await assert.rejects(rt.asset(file),/Missing Brotli decoder/)
  }
})

test('a compressed file over the limit of its host is joined before it is unpacked',async()=>{
  const root='https://static.example/game/',file='scenery/foundation.mesh'
  const plain=Buffer.from('compression algorithm transformation structured dictionary')
  const packed=Buffer.from('GzkA4KVAyPoQYISBRqpML78UaSyDcpEB','base64')
  const pin=bytes=>({bytes:bytes.length,sha256:sha(bytes)})
  const files={
    'transfer.mjs':{},'transfer.wasm':pin(decoderBytes),
    [file]:{...pin(plain),brotli:{...pin(packed),direct:1,only:1,piece:10}},
  }
  const seen=[]
  const rt=loadRuntimeHelpers(root,{files},url=>{
    const name=String(url).slice(root.length+file.length+'.br.'.length)
    seen.push(String(url).slice(root.length))
    return new Response(packed.subarray(name*10,name*10+10))
  },[],()=>new Response(decoderBytes))
  const room=new Uint8Array(plain.length+8).fill(7)
  const bytes=await rt.asset(file,false,undefined,null,undefined,room.subarray(4,4+plain.length))
  assert.deepEqual(Buffer.from(bytes),plain)
  assert.deepEqual([...room.subarray(0,4),...room.subarray(-4)],Array(8).fill(7))
  assert.deepEqual(Buffer.from(await rt.asset(file)),plain)
  assert.deepEqual(seen,[0,1,2,0,1,2].map(i=>file+'.br.'+i))
})

test('the page takes the first answer for the world only where the world lies whole',()=>{
  const {liesWhole}=loadRuntimeHelpers('https://static.example/game/',{files:{}},()=>assert.fail('no request'))
  assert.ok(liesWhole({bytes:9}) && liesWhole({bytes:9,brotli:{bytes:5,direct:1}}))
  assert.ok(!liesWhole({bytes:9,piece:5}) && !liesWhole({bytes:9,brotli:{bytes:5,direct:1,only:1}}) && !liesWhole(undefined))
})
