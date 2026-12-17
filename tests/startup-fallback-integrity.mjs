// Local response faults against the direct path. No archive changes.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {openGPU,serve} from './harness.mjs'

const [root,out]=process.argv.slice(2)
if (!out) throw Error('node tests/startup-fallback-integrity.mjs EXPORT OUTPUT.json')
const manifest=JSON.parse(fs.readFileSync(path.join(root,'manifest.json')))
const pin=manifest.files['player_bg.wasm']
assert.equal(pin.brotli.direct,1)
const location=path.resolve(root,pin.path+'.br')
assert.ok(location.startsWith(path.resolve(root)+path.sep))
const packed=fs.readFileSync(location)
const altered=Buffer.from(packed)
altered[Math.floor(altered.length/2)]^=1
const server=await serve(root,{brotli:false,cache:false})
let browser
const results={build:manifest.build,scenarios:[]}
// Test just the direct decoder in a fresh realm that has no capability to
// compile WebAssembly or call native decompression. Gameplay needs Wasm.
async function independent() {
  const page=await browser.newPage({serviceWorkers:'block'})
  try {
    await page.route(server.url,r=>r.fulfill({
      contentType:'text/html',body:'<!doctype html><title>Delivery test</title>',
      headers:{'Content-Security-Policy':"default-src 'self'; script-src 'self'"}
    }))
    await page.goto(server.url)
    results.independent=await page.evaluate(async()=>{
      Object.defineProperty(globalThis,'WebAssembly',{value:undefined})
      Object.defineProperty(globalThis,'DecompressionStream',{value:undefined})
      const response=await fetch('manifest.json')
      const m=await response.json()
      const local=path=>{
        const url=new URL(path,document.baseURI)
        if(url.origin!==location.origin)throw Error('nonlocal transfer')
        return url.href
      }
      const {unpack}=await import(local(m.files['transfer.mjs'].path))
      const digest=async value=>[...new Uint8Array(await crypto.subtle.digest('SHA-256',value))]
        .map(b=>b.toString(16).padStart(2,'0')).join('')
      const rows=[]
      for(const [path,f] of Object.entries(m.files)) {
        if(f.brotli?.direct!==1)continue
        const r=await fetch(local(f.path+'.br'))
        if(!r.ok||r.headers.get('Content-Encoding'))throw Error('expected raw copy')
        const data=new Uint8Array(await r.arrayBuffer())
        if(data.length!==f.brotli.bytes||await digest(data)!==f.brotli.sha256)throw Error(path)
        const start=performance.now()
        const raw=unpack(data,f.bytes)
        const decodeMs=performance.now()-start
        const sha256=await digest(raw)
        if(raw.length!==f.bytes||sha256!==f.sha256)throw Error(path)
        rows.push({path,sha256,bytes:f.bytes,encoded:data.length,decodeMs})
      }
      return {wasm:typeof WebAssembly,decoder:typeof DecompressionStream,rows}
    })
    assert.equal(results.independent.wasm,'undefined')
    assert.equal(results.independent.decoder,'undefined')
    assert.equal(results.independent.rows.length,Object.values(manifest.files).filter(f=>f.brotli?.direct===1).length)
    console.log('unpacked without Wasm or DecompressionStream',results.independent.rows.length)
  } finally {await page.close()}
}
async function scenario(name,phase,direct,canonical) {
  const page=await browser.newPage({viewport:{width:960,height:540},serviceWorkers:'block'})
  const result={name,direct:0,canonical:0,errors:[]}
  results.scenarios.push(result)
  try {
    page.on('request',r=>{
      if(r.url().endsWith('/player_bg.wasm')) result.canonical++
      if(/^https?:/i.test(r.url()) && !r.url().startsWith(server.url)) result.errors.push('external request')
    })
    page.on('pageerror',e=>result.errors.push(e.message))
    await page.addInitScript(()=>localStorage.setItem('game.renderer.profile','compact'))
    if (name==='altered original pin') {
      const copy=structuredClone(manifest)
      copy.files['player_bg.wasm'].sha256='0'.repeat(64)
      await page.route('**/manifest.json',r=>r.fulfill({json:copy}))
    }
    await page.route('**/player_bg.wasm.br',r=>{
      const attempt=++result.direct
      const body=bytes=>r.fulfill({status:200,body:bytes,contentType:'application/octet-stream'})
      if(name==='altered packed body')return body(altered)
      if(name==='short first response' && attempt===1)return body(packed.subarray(0,122))
      if(name==='oversize response')return body(Buffer.concat([packed,Buffer.of(0)]))
      if(name==='hidden copy')return r.fulfill({status:404,body:''})
      return r.continue()
    })
    await page.goto(server.url)
    await page.waitForFunction(()=>['failure','menu'].includes(document.body.dataset.phase),null,{timeout:10000})
    result.phase=await page.evaluate(()=>document.body.dataset.phase)
    result.message=result.phase==='failure'?await page.locator('#startup').innerText():null
    assert.equal(result.phase,phase,result.message??name)
    if(phase==='failure') {
      assert.match(result.message,/player_bg\.wasm/)
      assert.match(result.message,name==='oversize response'?/Oversized file/:/Content has changed/)
    }
    assert.equal(result.direct,direct,name)
    assert.equal(result.canonical,canonical,name)
    assert.deepEqual(result.errors,[])
    console.log(result.name,result.phase,result.direct,result.canonical)
  }finally{await page.close()}
}
try{
  browser=await openGPU()
  results.browser=browser.version()
  await independent()
  await scenario('altered packed body','failure',2,0)
  await scenario('altered original pin','failure',2,0)
  await scenario('oversize response','failure',2,0)
  await scenario('short first response','menu',2,0)
  await scenario('hidden copy','menu',1,1)
}finally{
  fs.writeFileSync(out,JSON.stringify(results,null,2)+'\n')
  await browser?.close()
  await server.close()
}
