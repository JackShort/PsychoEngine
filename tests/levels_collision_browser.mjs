// Hold the destination geometry response. The actor must already be on the
// far deck and against the far wall while gameplay still belongs to the west.
import assert from 'node:assert/strict'
import {delay,openGPU,serve} from './harness.mjs'
import {mkdir} from 'node:fs/promises'
import {join} from 'node:path'

const [root,folder,expected,report]=process.argv.slice(2)
const target=JSON.parse(expected)
const server=await serve(root)
let browser,page,release
const errors=[]
const wait=async(label,test)=>{
  const deadline=performance.now()+45000
  let state
  do{
    state=await page.evaluate(()=>window.bridge())
    if(state.failure||errors.length)throw Error(state.failure||errors[0])
    if(test(state))return state
    await delay(20)
  }while(performance.now()<deadline)
  throw Error(label+" timeout "+JSON.stringify([state.phase,state.tick,state.hud?.play,state.metrics?.levels]))
}
try{
  if(report)await mkdir(report,{recursive:true})
  browser=await openGPU({args:['--mute-audio']})
  page=await browser.newPage({viewport:{width:800,height:480}})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  const held=new Promise(resolve=>{release=resolve})
  let requested=false
  await page.context().route('**/levels/*/scenery/foundation.mesh',async route=>{
    if(route.request().url().includes(folder)){
      requested=true
      await held
    }
    await route.continue()
  })
  await page.goto(server.url)
  await page.evaluate(async()=>{
    window.bridge=(await import(document.querySelector('script[type=module]').src)).inspect
  })
  const initial=await wait("opening",s=>s.phase==='playing'||s.phase==='menu'&&s.metrics.frames>=2)
  if(initial.phase==='menu')await page.keyboard.press('Enter')
  const first=await wait("barrier",s=>s.metrics.levels.at(-1)?.phase==='waiting'&&s.tick===120)
  assert.ok(requested)
  const proof=first.hud.play
  assert.equal(proof.room,'west')
  assert.equal(proof.wall,'unloaded')
  assert.equal(proof.x,target.stop)
  assert.equal(proof.support,'deckR')
  assert.ok(proof.blocked>0)
  assert.equal(proof.unsupported,0)
  await delay(180)
  const before=await wait('held frames',s=>s.metrics.frames>=first.metrics.frames+2)
  assert.equal(before.tick,120)
  assert.equal(before.hud.play.x,proof.x)
  assert.ok(before.metrics.frames>first.metrics.frames)
  if(report)await page.screenshot({path:join(report,'waiting.png')})
  release()
  const east=await wait("east",s=>s.hud.play?.room==="east"&&s.tick>=123)
  assert.equal(east.hud.play.wall,"loaded")
  assert.deepEqual(east.hud.play.entries,[target.entries[0]])
  const home=await wait("home",s=>s.hud.play?.room==="west"&&s.tick>=240)
  const final=home.hud.play
  assert.equal(final.support,"deckL")
  assert.equal(final.x,target.x)
  assert.equal(final.blocked,target.blocked)
  assert.equal(final.unsupported,0)
  assert.deepEqual(final.entries,target.entries)
  const loaded=home.metrics.levels.filter(e=>e.phase==="loaded"&&e.at>0)
  assert.deepEqual(loaded.map(e=>[e.to,e.at]),[["east",121],["west",191]])
  assert.ok(loaded[0].waitMs>0)
  if(report)await page.screenshot({path:join(report,'home.png')})
  assert.deepEqual(errors,[])
  console.log(JSON.stringify({chromium:browser.version(),build:home.build,waitAt:first.tick,
    retainedFrames:before.metrics.frames-first.metrics.frames,loaded,final}))
}finally{
  release?.()
  await browser?.close()
  await server.close()
}
