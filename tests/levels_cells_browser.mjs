// A real exported player. Navigation cache readiness is never passed to gameplay.
import {serve,openGPU,delay} from './harness.mjs'
import assert from 'node:assert/strict'
import {join} from 'node:path'
import {mkdir} from 'node:fs/promises'

const [root,ridge,kiln,out,streaming]=process.argv.slice(2)
const host=await serve(root)
const errors=[]
const visits=[]
let browser,release,page
const wait=async(test,label)=>{
  const until=performance.now()+40000
  let state
  do{
    state=await page.evaluate(()=>window.cellsGame())
    if(state.failure||errors.length)throw Error(state.failure||errors[0])
    if(test(state))return state
    await delay(20)
  }while(performance.now()<until)
  throw Error('Timeout '+label+' '+JSON.stringify([state.phase,state.tick,state.ui?.focus,state.metrics?.frames,state.hud?.play,state.metrics?.levels]))
}
const capture=async name=>{
  const bytes=await page.screenshot({type:'png',path:out?join(out,name+'.png'):undefined})
  return await page.evaluate(async png=>{
    const frame=await createImageBitmap(new Blob([png],{type:'image/png'}))
    const {width:w,height:h}=frame
    const ctx=new OffscreenCanvas(w,h).getContext('2d')
    ctx.drawImage(frame,0,0)
    frame.close()
    const pixels=ctx.getImageData(w*.2,h*.26,w*.6,h*.42).data
    let red=0,blue=0,green=0
    for(let i=0;i<pixels.length;i+=4){
      const r=pixels[i],g=pixels[i+1],b=pixels[i+2]
      if(r>b+20&&r>g+13)red++
      if(b>r+20&&b>g+9)blue++
      if(g>r+12&&g>b+16)green++
    }
    return {red,blue,green}
  },new Uint8Array(bytes))
}
try{
  if(out)await mkdir(out,{recursive:true})
  browser=await openGPU({args:['--mute-audio']})
  page=await browser.newPage({viewport:{width:880,height:560}})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  const latch=new Promise(resolve=>{release=resolve})
  await page.context().route('**/levels/*/scenery/foundation.mesh',async route=>{
    const url=route.request().url()
    visits.push(url.includes(kiln)?'kiln':url.includes(ridge)?'ridge':'unknown')
    if(url.includes(kiln))await latch
    await route.continue()
  })
  await page.goto(host.url)
  await page.evaluate(async()=>{
    window.cellsGame=(await import(document.querySelector('script[type=module]').src)).inspect
  })
  const ready=await wait(s=>s.phase==='playing'||s.phase==='menu'&&s.metrics.frames>=3,'opening')
  if(ready.phase==='menu')await page.keyboard.press('Enter')
  const warm=await wait(s=>s.metrics.levels.some(e=>e.phase==='prefetched'),'prefetch')
  assert.equal(warm.hud.play.room,'shore')
  assert.equal(warm.hud.play.cart,'unloaded')
  assert.ok(!warm.hud.play.level.pending)
  assert.deepEqual(visits,['ridge'])
  const first=await capture('shore')
  assert.ok(first.red>10000,JSON.stringify(first))
  if(streaming)assert.ok(first.blue>5000,JSON.stringify(first))
  const crossing=await wait(s=>s.hud.play?.room==='ridge'&&s.tick>=74,'crossing')
  const entry=crossing.metrics.levels.find(e=>e.to==='ridge'&&e.phase==='loaded')
  assert.ok(entry?.reused&&entry.at===64&&entry.waitMs===0,JSON.stringify(crossing.metrics.levels))
  assert.equal(crossing.hud.play.reward,19)
  assert.equal(crossing.hud.play.triggered,57)
  assert.equal(crossing.hud.play.offscreen,'unloaded')
  assert.equal(crossing.hud.play.transferred,-16.0625)
  assert.equal(crossing.hud.play.atEntry,9)
  assert.equal(crossing.hud.play.hero,warm.hud.play.hero)
  const held=await wait(s=>s.metrics.levels.at(-1)?.phase==='waiting'&&s.tick===159,'held boundary')
  const second=await capture('ridge')
  assert.ok(second.blue>10000,JSON.stringify(second))
  if(streaming)assert.ok(second.red>5000,JSON.stringify(second))
  await delay(140)
  const waiting=await page.evaluate(()=>window.cellsGame())
  assert.equal(waiting.tick,159)
  assert.equal(waiting.hud.play.room,'ridge')
  assert.equal(waiting.hud.play.cart,'unloaded')
  assert.ok(waiting.metrics.frames>held.metrics.frames)
  release()
  const active=await wait(s=>s.hud.play?.room==='kiln'&&s.tick>=170,'destination')
  assert.equal(active.hud.play.cart,'loaded')
  assert.equal(active.hud.play.reward,19)
  const last=active.metrics.levels.find(e=>e.phase==='loaded'&&e.to==='kiln')
  assert.ok(last.at===160&&last.waitMs>100)
  for(const record of [entry,last]){
    for(const field of ['fetchMs','decodeMs','cpuMs','prepareMs','activateMs','commitMs']){
      assert.ok(Number.isFinite(record[field])&&record[field]>=0,JSON.stringify(record))
    }
    assert.ok(record.bytes>0)
  }
  assert.ok(last.fetchMs>=100)
  const third=await capture('kiln')
  assert.ok(third.green>8000,JSON.stringify(third))
  assert.deepEqual(visits,['ridge','kiln'])
  assert.deepEqual(errors,[])
  console.log(JSON.stringify({visits,first,second,third,entry,last}))
}finally{
  release?.()
  await browser?.close()
  await host.close()
}
