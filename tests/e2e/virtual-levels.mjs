// Run through tests/e2e/virtual_texturing.py --levels. The sealed player opens a
// hall with no virtual material, then the game changes to a vault whose
// walls stream 4096 tiles. The renderer meets tiles for the first time at
// the change, so it must admit them there: feedback, cache and requests. Their
// pipelines compile behind the game, which may not stand still for them.
import assert from 'node:assert/strict'
import {writeFile} from 'node:fs/promises'
import {serve,openGPU,delay} from '../runtime/harness.mjs'

const [,,root,out]=process.argv
const server=await serve(root)
let browser,page
const errors=[]
// The longest time without a new frame, in ms, from the hall on.
const PAUSE=5000
let last,pause=0
const report=()=>page.evaluate(()=>window.inspectTrip())
const wait=async(check,message,ms=60000)=>{
  const end=performance.now()+ms
  let state
  while(performance.now()<end){
    state=await report()
    if(state.failure||errors.length)throw Error(state.failure||errors[0])
    const now=performance.now()
    const {frames}=state.metrics
    if(last&&frames!==last.frames)pause=Math.max(pause,now-last.at)
    if(last?.frames!==frames)last={frames,at:now}
    if(check(state))return state
    await delay(50)
  }
  throw Error('Timeout waiting for '+message+': '+JSON.stringify(state?.metrics?.graphics?.virtualTexture??null).slice(0,600))
}
// Spread of the wall region's brightness: the 512 array blurs the grid's
// one-texel lines, the tiles keep them.
const contrast=async()=>{
  const png=await page.screenshot({type:'png'})
  return page.evaluate(async bytes=>{
    const frame=await createImageBitmap(new Blob([bytes],{type:'image/png'}))
    const {width:w,height:h}=frame
    const ctx=new OffscreenCanvas(w,h).getContext('2d')
    ctx.drawImage(frame,0,0)
    frame.close()
    const d=ctx.getImageData(w*.1,h*.15,w*.35,h*.5).data
    let sum=0,sq=0,n=0
    for(let i=0;i<d.length;i+=4){const y=.2126*d[i]+.7152*d[i+1]+.0722*d[i+2];sum+=y;sq+=y*y;n++}
    const mean=sum/n
    return {mean,sd:Math.sqrt(Math.max(0,sq/n-mean*mean))}
  },new Uint8Array(png))
}
try{
  browser=await openGPU()
  page=await browser.newPage({viewport:{width:960,height:540}})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  const fetched=[]
  page.on('request',r=>{const u=new URL(r.url());if(/-v\d+-\d+-\d+\.mat$/.test(u.pathname))fetched.push(u.pathname)})
  // A busy machine lowers the automatic resolution, where the 512 array is
  // enough and no tile is wanted.
  await page.addInitScript(()=>localStorage.setItem('game.renderer.resolution','1'))
  const open=async()=>{
    await page.goto(server.url)
    await page.evaluate(async()=>{
      const {inspect}=await import(document.querySelector('script[type=module]').src)
      window.inspectTrip=inspect
    })
  }
  await open()
  await wait(s=>s.phase==='menu','menu')
  await page.keyboard.press('Enter')
  const hall=await wait(s=>s.phase==='playing'&&s.hud?.play?.level?.id==='hall'&&s.tick>=20&&s.metrics.graphics?.frame>0,'the hall')
  assert.equal(hall.metrics.graphics.virtualTexture,undefined,'the hall has no virtual material')
  assert.equal(fetched.length,0,'no page before the vault')
  pause=0
  const first=await wait(s=>s.hud?.play?.level?.id==='vault'&&s.metrics.graphics?.level==='vault'&&
    s.metrics.graphics.virtualTexture?.residentTiles>0,'tiles in the vault')
  // Then let the requests settle: the same count over three reports, 32 frames apart.
  const counts=[]
  const vault=await wait(s=>{
    const v=s.metrics.graphics.virtualTexture
    if(counts.at(-1)?.frame!==s.metrics.graphics.frame)counts.push({frame:s.metrics.graphics.frame,requested:v.requestedTiles})
    const last=counts.slice(-3)
    return s.tick>first.tick+120&&last.length===3&&last.every(c=>c.requested===last[0].requested)&&v.missingTiles<=v.requestedTiles/10
  },'settled tiles in the vault')
  const vt=vault.metrics.graphics.virtualTexture
  assert.ok(vt.enabled&&vt.feedback,JSON.stringify(vt))
  assert.ok(vt.requestedTiles>0&&vt.cacheBytes>0,JSON.stringify(vt))
  assert.ok(fetched.every(p=>p.includes('/levels/')),'pages come from the level package: '+fetched.slice(0,3))
  assert.ok(pause<PAUSE,`the game stood still for ${Math.round(pause)} ms at the level change`)
  const image=await contrast()
  // The first picture after a cold restore has its tiles.
  const press=async id=>{
    const s=await wait(s=>s.ui.semantics.some(n=>n.id===id&&n.interactive),'button '+id)
    const a=s.ui.semantics.find(n=>n.id===id).bounds
    await page.mouse.click(a.x+a.width/2,a.y+a.height/2)
  }
  await press('pause')
  await press('save')
  const saved=await wait(s=>s.persistence?.tick,'the save')
  await open()
  await wait(s=>s.phase==='menu','menu again')
  await press('load')
  const back=await wait(s=>s.phase==='playing'&&s.hud?.play?.level?.id==='vault'&&
    s.metrics.graphics?.virtualTexture?.restored,'the restored vault')
  const {restored}=back.metrics.graphics.virtualTexture
  assert.ok(back.tick>=saved.persistence.tick,JSON.stringify([back.tick,saved.persistence]))
  // A busy machine may still be compiling after the two seconds the player gives it.
  assert.ok(restored.found||restored.ms>2000,JSON.stringify(restored))
  const result={hall:{tick:hall.tick,virtualTexture:hall.metrics.graphics.virtualTexture??null},
    first:{tick:first.tick,requestedTiles:first.metrics.graphics.virtualTexture.requestedTiles,residentTiles:first.metrics.graphics.virtualTexture.residentTiles},
    vault:{tick:vault.tick,entered:vault.hud.play.level.entered,...Object.fromEntries(['format','slots','feedback','requestedTiles','residentTiles','missingTiles','cacheBytes','uploads','pagesReceived','timing'].map(k=>[k,vt[k]]))},
    pagesFetched:fetched.length,pauseMs:Math.round(pause),image,restored,memory:vault.metrics.graphics.memory,errors}
  await writeFile(out,JSON.stringify(result,null,2))
  console.log('browser levels',JSON.stringify({hall:result.hall,vault:{requested:vt.requestedTiles,resident:vt.residentTiles,missing:vt.missingTiles},pages:fetched.length,image,restored}))
  assert.deepEqual(errors,[])
}finally{
  await browser?.close()
  await server.close()
}
