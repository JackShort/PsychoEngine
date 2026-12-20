// Export fault injection. No project controls or special game code. An
// external Playwright observer destroys the first GPUDevice on this page.
import {serve,openGPU,delay} from '../runtime/harness.mjs'
import assert from 'node:assert/strict'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
const root=process.argv[2],manifest=JSON.parse(await readFile(path.join(root,'manifest.json')))
const report={build:manifest.build,missingAttempts:0,external:[],sockets:[],uncaught:[]}
const browser=await openGPU(),server=await serve(root)
async function open(){
 const p=await browser.newPage({viewport:{width:1000,height:640}})
 p.on('pageerror',e=>report.uncaught.push(e.message))
 p.on('console',e=>{if(e.type()==='error')console.log('browser',e.text().slice(0,220))})
 p.on('request',r=>{if(!r.url().startsWith(server.url)&&!r.url().startsWith('data:'))report.external.push(r.url())})
 p.on('websocket',s=>report.sockets.push(s.url()))
 return p
}
const read=async p=>p.evaluate(async()=>(await import(document.querySelector('script[type=module]').src)).inspect())
async function wait(p,condition,caption){
 const end=Date.now()+25000
 let s={}
 while(Date.now()<end){
   s=await read(p)
   if(condition(s))return s
   if(s.failure)throw Error(s.failure)
   await delay(42)
 }
 throw Error(caption+' '+JSON.stringify({tick:s.tick,phase:s.phase,focus:s.ui?.focus,errors:s.errors,recovery:s.metrics?.recoveries}))
}
const phase=(p,name)=>wait(p,s=>s.phase===name,name)
async function click(p,id){
 const s=await wait(p,s=>s.ui.semantics.some(n=>n.id===id&&n.interactive),'button '+id)
 const a=s.ui.semantics.find(n=>n.id===id).bounds
 await p.mouse.click(a.x+a.width/2,a.y+a.height/2)
}
async function rejected(p,pattern){
 await p.goto(server.url)
 await phase(p,'failure')
 const status=await p.locator('#startup').innerText()
 assert.match(status,pattern)
 assert(await p.locator('#startup').isVisible())
 await p.close()
 return status
}
try{
 const absent=await open()
 await absent.addInitScript(()=>Object.defineProperty(navigator,'gpu',{value:undefined}))
 report.unsupported=await rejected(absent,/WebGPU/)
 const missing=await open()
 await missing.route('**/world.json',r=>{report.missingAttempts++;return r.fulfill({status:404,body:''})})
 report.missing=await rejected(missing,/world.json/)
 assert.equal(report.missingAttempts,2)
 const p=await open()
 await p.addInitScript(()=>{
   Storage.prototype.setItem=()=>{throw new DOMException('Storage not available for this game','QuotaExceededError')}
 })
 let rig
 p.on('worker',w=>{
    if(w.url().endsWith('/runtime.mjs'))rig=w.evaluate(()=>{
       const create=GPUAdapter.prototype.requestDevice
       GPUAdapter.prototype.requestDevice=async function(...args){
          const device=await create.call(this,...args)
          globalThis.__devicesForLossTest??=[]
          globalThis.__devicesForLossTest.push(device)
          return device
       }
    })
 })
 await p.goto(server.url)
 await phase(p,'menu')
 assert(rig)
 await rig
 const w=p.workers().find(w=>w.url().endsWith('/runtime.mjs'))
 await click(p,'begin')
 const start=await wait(p,s=>s.tick>=25&&s.phase==='playing','play')
 report.before={tick:start.tick,frame:start.metrics.frames}
 const lost=await w.evaluate(async()=>{
    const d=globalThis.__devicesForLossTest?.[0]
    if(!d)throw Error('observer did not see the WebGPU device')
    d.destroy()
    const info=await d.lost
    return {reason:info.reason,message:info.message}
 })
 report.loss=lost
 console.log('Destroyed device',lost.reason)
 const after=await wait(p,s=>s.metrics.recoveries.length>=2&&s.tick>start.tick+20,'device replacement')
 assert.equal(after.phase,'playing')
 report.after={tick:after.tick,frame:after.metrics.frames,events:after.metrics.recoveries}
 report.devices=await w.evaluate(()=>globalThis.__devicesForLossTest.length)
 assert.equal(report.devices,2)
 assert.deepEqual(report.after.events.map(e=>e.event),['lost','recovered'])
 assert.equal(report.after.events[1].tick,report.after.events[0].tick)
 assert(report.after.events[0].tick>=report.before.tick&&report.after.events[0].tick<report.after.tick)
 if(process.argv[4]){
    const live=await wait(p,s=>s.tick>after.tick+60&&s.metrics.presented?.frame>after.metrics.frames,'post-recovery presentation')
    const file=process.argv[4]
    await p.screenshot({path:file})
    const latest=await read(p)
    assert.equal(latest.build,start.build)
    assert.equal(latest.phase,'playing')
    report.presentation={build:latest.build,screenshot:file,first:live.metrics.presented,last:latest.metrics.presented,
        profile:latest.metrics.graphics?.profile,device:latest.metrics.graphics?.renderer,hud:latest.hud?.play}
 }
 await p.keyboard.press('Escape')
 await phase(p,'paused')
 await click(p,'save')
 const saved=await wait(p,s=>s.persistence?.mode==='memory','temporary storage')
 report.fallback=saved.persistence
 const warning=(await wait(p,s=>s.ui.semantics.some(n=>n.id==='storage'),'visible temporary-save warning')).ui.semantics.find(n=>n.id==='storage')
 assert.match(warning.name,/tab only/)
 const [download]=await Promise.all([p.waitForEvent('download',{timeout:8000}),click(p,'exportRecording')])
 const exported=await readFile(await download.path())
 const recording=JSON.parse(exported)
 assert.equal(recording.ticks,saved.tick)
 assert(!recording.interface&&!recording.camera&&recording.integrity)
 report.recording={name:download.suggestedFilename(),bytes:exported.length,tick:recording.ticks}
 await click(p,'resume')
 await wait(p,s=>s.tick>saved.tick+60,'advance')
 await p.keyboard.press('Escape')
 await phase(p,'paused')
 await click(p,'load')
 const resumed=await phase(p,'playing')
 assert(resumed.tick>=saved.tick&&resumed.tick<saved.tick+40)
 report.restored=resumed.tick
 await wait(p,s=>s.tick>saved.tick+28,'second advance')
 await p.keyboard.press('Escape')
 const held=await phase(p,'paused')
 const choose=async bytes=>{
   const [chooser]=await Promise.all([p.waitForEvent('filechooser',{timeout:7000}),click(p,'importRecording')])
   await chooser.setFiles({name:download.suggestedFilename(),mimeType:'application/json',buffer:bytes})
 }
 await choose(Buffer.from(JSON.stringify({...recording,simulation:'incompatible'})))
 const visibleError=(s,word)=>s.persistence.error?.includes(word)&&s.ui.semantics.some(n=>n.id==='restore-error'&&n.name.includes(word))
 const incompatible=await wait(p,s=>visibleError(s,'compatible'),'reject incompatible game')
 assert.equal(incompatible.tick,held.tick)
 await choose(Buffer.from(JSON.stringify({...recording,digest:'modified'})))
 const mismatched=await wait(p,s=>visibleError(s,'recording_mismatch'),'reject invalid digest')
 assert.equal(mismatched.tick,held.tick)
 await choose(exported)
 const imported=await phase(p,'playing')
 assert(imported.tick>=saved.tick&&imported.tick<saved.tick+22)
 report.import={held:held.tick,incompatible:incompatible.persistence.error,mismatch:mismatched.persistence.error,restored:imported.tick}
 report.errors=imported.errors
 assert.deepEqual([...report.errors,...report.external,...report.sockets,...report.uncaught],[])
 console.log('Exported player recovery verified',report)
}finally{
 await writeFile(process.argv[3],JSON.stringify(report,null,2))
 await browser.close()
 await server.close()
}
