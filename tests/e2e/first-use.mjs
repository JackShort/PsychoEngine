// Run through tests/e2e/first_use.py. The game goes from a plain hall to the
// first level with cloth, hair, 2K and streamed 4K maps, a camera screen and a
// landscape. The hall must stay in motion on screen until their shaders are
// there.
import assert from 'node:assert/strict'
import {writeFile} from 'node:fs/promises'
import {serve,openGPU,delay} from '../runtime/harness.mjs'

const [,,root,out,limit]=process.argv
const server=await serve(root)
const errors=[],gaps=[]
let browser,page,last
const wait=async(check,message,ms=60000)=>{
  const end=performance.now()+ms
  let state
  while(performance.now()<end){
    state=await page.evaluate(()=>window.inspectTrip())
    if(state.failure||errors.length)throw Error(state.failure||errors[0])
    const now=performance.now(),{frames}=state.metrics
    if(last&&frames!==last.frames)gaps.push({ms:Math.round(now-last.at),level:state.metrics.graphics?.level})
    if(last?.frames!==frames)last={frames,at:now}
    if(check(state))return state
    await delay(10)
  }
  throw Error('Timeout waiting for '+message+' in '+state?.hud?.play?.level?.id)
}
try{
  browser=await openGPU()
  page=await browser.newPage({viewport:{width:960,height:540}})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  // A busy machine lowers the automatic resolution, and strands need some width.
  await page.addInitScript(()=>localStorage.setItem('game.renderer.resolution','1'))
  await page.goto(server.url)
  await page.evaluate(async()=>{
    const {inspect}=await import(document.querySelector('script[type=module]').src)
    window.inspectTrip=inspect
  })
  await wait(s=>s.phase==='menu','the menu')
  await page.keyboard.press('Enter')
  await wait(s=>s.phase==='playing'&&s.hud?.play?.level?.id==='hall'&&s.tick>=20&&s.metrics.graphics?.frame>0,'the hall')
  gaps.length=0
  const asked=performance.now()
  const first=await wait(s=>s.hud?.play?.level?.id==='vault'&&s.metrics.graphics?.level==='vault','the vault')
  const vaultAt=performance.now()
  const sims=s=>s.metrics.graphics?.presentationSim
  const vault=await wait(s=>s.tick>first.tick+120&&sims(s)?.activeCloth===1&&sims(s).activeGrooms===1,'moving cloth and hair')
  await page.screenshot({path:out+'/browser.png'})
  assert.ok(vault.metrics.graphics.virtualTexture?.feedback,'the 4K maps are not streamed')
  // The landscape has 64 by 64 cells of two triangles.
  assert.ok(vault.metrics.graphics.overdraw.opaqueBreakdown.staticResident>=8192,'the landscape is not drawn')
  gaps.sort((a,b)=>b.ms-a.ms)
  const result={vaultAfterMs:Math.round(vaultAt-asked),longestMs:gaps.slice(0,4),sim:sims(vault),errors}
  await writeFile(out+'/browser.json',JSON.stringify({...result,graphics:vault.metrics.graphics},null,2))
  console.log('browser',JSON.stringify(result))
  assert.ok(gaps[0].ms<+limit,`the picture stood still for ${gaps[0].ms} ms`)
  assert.deepEqual(errors,[])
}finally{
  await browser?.close()
  await server.close()
}
