// The exported streamed world in a real browser. The hero crosses many cells
// with no level request. Far ground, cell packages and stand-ins arrive in
// the worker and only change the picture.
import {serve,openGPU,delay} from '../runtime/harness.mjs'
import assert from 'node:assert/strict'
import {join} from 'node:path'
import {mkdir} from 'node:fs/promises'

const [root,out]=process.argv.slice(2)
const host=await serve(root)
const errors=[]
let browser,page,meshes=0
const read=()=>page.evaluate(()=>window.streamGame())
const wait=async(test,label,ms=90000)=>{
  const until=performance.now()+ms
  let state
  do{
    state=await read()
    if(state.failure||errors.length)throw Error(state.failure||errors[0])
    if(test(state))return state
    await delay(50)
  }while(performance.now()<until)
  throw Error('Timeout '+label+' '+JSON.stringify([state.phase,state.tick,state.hud?.play,state.metrics?.levels?.slice(-2)]))
}
// Ground and sky pixels in the upper band of the frame, where only far
// geometry can cover the sky.
const capture=async name=>{
  const bytes=await page.screenshot({type:'png',path:out?join(out,name+'.png'):undefined})
  return await page.evaluate(async png=>{
    const frame=await createImageBitmap(new Blob([png],{type:'image/png'}))
    const {width:w,height:h}=frame
    const ctx=new OffscreenCanvas(w,h).getContext('2d')
    ctx.drawImage(frame,0,0)
    frame.close()
    const band=ctx.getImageData(0,h*.3,w,h*.12).data
    let ground=0,sky=0,pale=0
    for(let i=0;i<band.length;i+=4){
      const r=band[i],g=band[i+1],b=band[i+2]
      if(b>r+18&&b>g+4)sky++
      else if(g>=b&&g>r*0.8)ground++
      if(r>170&&g>165&&b>150)pale++
    }
    return {ground,sky,pale,pixels:band.length/4}
  },new Uint8Array(bytes))
}
const cells=s=>s.metrics.levels.filter(e=>e.phase==='cells').at(-1)
try{
  if(out)await mkdir(out,{recursive:true})
  browser=await openGPU({args:['--mute-audio']})
  page=await browser.newPage({viewport:{width:960,height:600}})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('request',r=>{if(/\/scenery\/(?!foundation)[^/]+\.mesh/.test(r.url()))meshes++})
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  await page.goto(host.url)
  await page.evaluate(async()=>{
    window.streamGame=(await import(document.querySelector('script[type=module]').src)).inspect
  })
  const ready=await wait(s=>s.phase==='playing'||s.phase==='menu'&&s.metrics.frames>=3,'opening')
  if(ready.phase==='menu')await page.keyboard.press('Enter')
  const early=await wait(s=>s.tick>=240&&cells(s)?.installed>=12,'first pages')
  const first=await capture('start')
  const started=performance.now()
  // Eight cells of travel prove continuous crossing in the player. The
  // whole route is checked headless and by the native/Wasm replay.
  const visits=new Set([early.hud.play.cell])
  let last=early,middle=null
  while(visits.size<8&&last.hud.play?.status!=='arrived'){
    last=await wait(s=>s.tick>=last.tick+60||s.hud.play?.status==='arrived','travel',60000)
    visits.add(last.hud.play.cell)
    if(visits.size>=4&&!middle)middle=await capture('travel')
  }
  const end=await capture('end')
  const feed=cells(last)
  const rate=(last.tick-early.tick)/((performance.now()-started)/1000)
  assert.ok(visits.size>=8,JSON.stringify([...visits]))
  assert.ok(last.hud.play.rebases>=3,JSON.stringify(last.hud.play))
  // Travel never waits on or swaps a level package.
  const swaps=last.metrics.levels.filter(e=>e.phase!=='cells'&&(e.to!=null&&e.to!=='start'||['waiting','retrying','rollback','prefetchFailed'].includes(e.phase)))
  assert.deepEqual(swaps,[],JSON.stringify(swaps))
  assert.ok(feed.installed>=20&&feed.failed===0,JSON.stringify(feed))
  assert.ok(feed.instances[1]>100,JSON.stringify(feed))
  // The one model with a file of its own came with the first cells.
  assert.equal(meshes,1,'fetched model files')
  // The far ground covers part of the band above the near patch.
  for(const shot of [first,middle,end])assert.ok(shot.ground>shot.pixels*.05,JSON.stringify(shot))
  console.log(JSON.stringify({ticks:last.tick,ticksPerSecond:Math.round(rate*10)/10,visits:[...visits],rebases:last.hud.play.rebases,
    frameMs:last.metrics.frameMs,workerMs:last.metrics.load?.workerMs,feed,shots:{first,middle,end}}))
}finally{
  await browser?.close()
  await host.close()
}
