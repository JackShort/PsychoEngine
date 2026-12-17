// Run through tests/levels.py. This imports the sealed player's ordinary
// inspection entry point, exercises its real controls and checks WebGPU pixels.
import assert from 'node:assert/strict'
import {serve,openGPU,delay} from './harness.mjs'

const root=process.argv[2]
const server=await serve(root)
let browser,page,release
const errors=[],routeLog=[]
const report=()=>page.evaluate(()=>window.inspectTrip())
const wait=async (check,message,ms=30000)=>{
  const end=performance.now()+ms
  while(performance.now()<end){
    const state=await report()
    if(state.failure||errors.length)throw Error(state.failure||errors[0])
    if(check(state))return state
    await delay(40)
  }
  throw Error('Timeout waiting for '+message)
}
const press=id=>page.locator('#a11y-'+id).evaluate(b=>b.click())
const colors=async()=>{
  const png=await page.screenshot({type:'png'})
  return page.evaluate(async bytes=>{
    const frame=await createImageBitmap(new Blob([bytes],{type:'image/png'}))
    const {width:w,height:h}=frame
    const ctx=new OffscreenCanvas(w,h).getContext('2d')
    ctx.drawImage(frame,0,0)
    frame.close()
    const pixels=ctx.getImageData(w*.22,h*.2,w*.56,h*.6).data
    let warm=0,cool=0
    for(let i=0;i<pixels.length;i+=4){
      const r=pixels[i],g=pixels[i+1],b=pixels[i+2]
      if(r>b+20&&r>g+12)warm++
      if(b>r+20&&g>r+10)cool++
    }
    return {warm,cool}
  },new Uint8Array(png))
}
try{
  browser=await openGPU()
  page=await browser.newPage({viewport:{width:900,height:600}})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  let requests=0,breakNext=0,blocked=true,changed
  const latch=new Promise(resolve=>{release=resolve})
  await page.context().route('**/levels/*/scenery/foundation.mesh',async route=>{
    requests++
    routeLog.push([requests,blocked,breakNext,route.request().url()])
    if(blocked){
      await latch
      await route.continue().catch(()=>{}) // Cancelled transitions abort the old request.
    }else if(breakNext>0){
      breakNext--
      if(!changed){
        changed=Buffer.from(await (await route.fetch()).body())
        changed[0]^=1
      }
      const body=breakNext===0?changed:changed.subarray(1)
      await route.fulfill({body,status:200,contentType:'application/octet-stream'})
    }else await route.continue()
  })
  await page.goto(server.url)
  await page.evaluate(async()=>{
    const {inspect}=await import(document.querySelector('script[type=module]').src)
    window.inspectTrip=inspect
  })
  await wait(s=>s.phase==='menu'&&s.ui.focus==='begin','menu')
  await page.keyboard.press('Enter')
  const shore=await wait(s=>s.phase==='playing'&&s.tick>=4,'first room')
  assert.equal(shore.hud.play.room,'shore')
  assert.equal(shore.hud.play.gate,'unloaded')
  assert.equal(shore.hud.play.quote,shore.hud.tick+41)
  assert.equal(requests,0,'next room should be deferred')
  const before=await colors()
  await page.keyboard.press('KeyE')
  const locked=await report()
  await wait(s=>s.tick>locked.tick+8,'locked door')
  assert.equal(requests,0,'locked doors should not start a fetch')
  await page.keyboard.press('Space')
  await wait(s=>s.hud.play.pass,'pass')
  await page.keyboard.press('KeyE')
  const held=await wait(s=>s.metrics.levels.at(-1)?.phase==='waiting'&&s.hud.play.level.pending,'declared boundary')
  assert.equal(held.tick+1,held.hud.play.level.pending.at)
  await delay(250)
  const waiting=await report()
  assert.equal(waiting.tick,held.tick)
  assert.ok(waiting.metrics.frames>held.metrics.frames)
  assert.equal(requests,1)
  await page.keyboard.press('KeyQ')
  const cancelled=await wait(s=>s.hud.play.level.last?.status==='cancelled','cancel')
  assert.equal(cancelled.hud.play.room,'shore')
  assert.equal(cancelled.hud.play.pass,true)
  await wait(s=>!s.hud.play.level.pending&&s.tick>cancelled.tick+3,'idle after cancellation',6000)
  blocked=false
  release()

  breakNext=2
  await page.keyboard.press('KeyE')
  const retry=await wait(s=>s.metrics.levels.some(x=>x.phase==='retrying'),'corrupt file retry',7500)
  assert.equal(retry.hud.play.room,'shore')
  const vault=await wait(s=>s.hud.play.room==='vault'&&s.tick>s.hud.play.level.entered+2,'vault')
  const activation=vault.metrics.levels.find(x=>x.phase==='loaded')
  assert.equal(activation.at,vault.hud.play.level.entered)
  assert.equal(activation.at,retry.hud.play.level.pending.at)
  assert.equal(activation.attempt,2)
  assert.ok(activation.waitMs>0)
  assert.equal(vault.hud.play.pass,true)
  assert.equal(vault.hud.play.gate,'loaded')
  assert.ok(vault.ui.semantics.some(row=>row.id==='location'&&row.name==='vault'),JSON.stringify(vault.ui.semantics))
  assert.equal(vault.hud.play.quote,vault.hud.tick+41)
  const after=await colors()
  assert.ok(before.warm>after.warm+250&&after.cool>before.cool+250,JSON.stringify({before,after}))
  await press('side')
  await wait(s=>s.camera?.fov===66,'level camera')
  await press('save')
  await page.waitForFunction(()=>Object.keys(localStorage).some(k=>k.endsWith('.local')))
  const saved=await page.evaluate(()=>JSON.parse(JSON.parse(localStorage.getItem(Object.keys(localStorage).find(k=>k.endsWith('.local')))).record))
  await press('base')
  await wait(s=>s.camera?.fov===52,'game camera')
  await page.keyboard.press('KeyE')
  const home=await wait(s=>s.hud.play.room==='shore','return')
  assert.equal(home.hud.play.level.serial,3)
  assert.equal(home.hud.play.pass,true)

  breakNext=2
  await press('load')
  // Background retries appear in the notice list. Save and replay
  // failures have a dedicated message so the UI can present recovery.
  const rollback=await wait(s=>s.metrics.levels.at(-1)?.phase==='rollback'&&s.persistence?.error,'rejected restore')
  assert.match(rollback.persistence.error,/Content has changed/)
  assert.equal(rollback.persistence.error,rollback.metrics.levels.at(-1).reason)
  assert.deepEqual(rollback.errors,[rollback.metrics.levels.find(e=>e.phase==='retrying').reason])
  assert.match(rollback.errors[0],/Content has changed/)
  assert.equal(rollback.hud.play.room,'shore')
  assert.ok(rollback.tick>=home.tick)
  assert.equal(rollback.camera.fov,52)
  await press('load')
  const restored=await wait(s=>s.metrics.levels.at(-1)?.phase==='restored'&&s.hud.play.room==='vault','restored')
  assert.equal(restored.persistence.error,null)
  assert.equal(restored.hud.play.level.serial,2)
  assert.equal(restored.hud.play.pass,true)
  await wait(s=>s.camera?.fov===66,'restored camera')
  const beforeRestart=requests
  await page.keyboard.press('KeyR')
  const restart=await wait(s=>s.hud.play.level.serial===3,'restart')
  assert.equal(restart.hud.play.pass,false)
  assert.equal(restart.hud.play.room,'vault')
  assert.equal(requests,beforeRestart)
  await press('replay')
  const replay=await wait(s=>s.phase==='replay'&&s.tick<saved.ticks,'rewind')
  assert.equal(replay.hud.play.level.id,'shore')
  const stopped=await wait(s=>s.phase==='paused'&&s.tick===saved.ticks,'replay horizon')
  assert.equal(stopped.hud.play.level.id,'vault')
  assert.equal(stopped.hud.play.pass,true)
  assert.equal(stopped.hud.play.level.entered,activation.at)
  await press('return')
  const menu=await wait(s=>s.phase==='menu'&&s.tick===0,'opening menu')
  assert.equal(menu.hud.play.level.id,'shore')
  assert.deepEqual(errors,[])
  assert.deepEqual(menu.errors,rollback.errors)
  console.log(JSON.stringify({before,after,activation,requests,replayedTicks:saved.ticks,camera:true,rollback:true,cancelled:true,restart:true}))
}catch(e){
  if(page){
    const state=await report().catch(()=>({}))
    console.error(JSON.stringify({errors,routeLog,phase:state.phase,tick:state.tick,ui:state.ui?.focus,hud:state.hud?.play,
      notices:state.errors,levels:state.metrics?.levels?.slice(-14)}).slice(0,6000))
  }
  throw e
}finally{
  release?.()
  await browser?.close()
  await server.close()
}
