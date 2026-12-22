// Verify the sealed player has no development bridge, including its worker.
import {serve,openGPU} from '../runtime/harness.mjs'
import {strict as assert} from 'node:assert'
import fs from 'node:fs/promises'
import path from 'node:path'
const root=process.argv[2]
const m=JSON.parse(await fs.readFile(path.join(root,'manifest.json')))
const names=['__surfaceSession','__inspectUI','__observeFrame','__controlNode','__watchEntities','__observePage']
for(const [name,item] of Object.entries(m.files)){
  if(!/\.(js|mjs|html)$/.test(name))continue
  const data=await fs.readFile(path.join(root,item.path),'utf8')
  for(const key of names)assert(!data.includes(key),name+' includes '+key)
}
const browser=await openGPU(),server=await serve(root)
try{
 const p=await browser.newPage()
 const sockets=[],errors=[]
 p.on('pageerror',e=>errors.push(e.message))
 p.on('websocket',s=>sockets.push(s.url()))
 await p.goto(server.url)
 await p.waitForFunction(()=>document.body.dataset.phase==='menu',null,{timeout:150000})
 const summary=()=>p.evaluate(async()=>{
    const s=(await import(document.querySelector('script[type=module]').src)).inspect()
    return {phase:s.phase,tick:s.tick,frames:s.metrics.frames,focus:s.ui.focus,stack:s.ui.stack,
      active:document.activeElement.id,visible:document.visibilityState,failure:s.failure,errors:s.errors}
 })
 const before=await summary()
 assert(before.focus, 'The first menu must accept a key immediately. '+JSON.stringify(before))
 await p.keyboard.press('Enter')
 await p.waitForFunction(()=>document.body.dataset.phase==='playing',null,{timeout:10000}).catch(async e=>{
   console.error({before,after:await summary(),errors})
   throw e
 })
 const worker=p.workers().find(w=>w.url().endsWith('runtime.mjs'))
 assert(worker)
 for(const context of [p,worker])assert.equal(await context.evaluate(keys=>keys.some(k=>k in globalThis),names),false)
 assert.equal(sockets.length,0)
 for(const url of ['runtime.list','__inspect','runtime.attach'])assert.equal((await p.request.get(server.url+url)).status(),404)
 assert.deepEqual(errors,[])
 console.log('Standalone player passed',m.build,'first focus',before.focus,'at frame',before.frames)
}finally{await browser.close();await server.close()}
