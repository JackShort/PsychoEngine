// Exercise the sealed player's normal start action and read-only status surface.
import assert from 'node:assert/strict'
import {serve,openGPU,delay} from './harness.mjs'

const host=await serve(process.argv[2])
const errors=[]
let browser
try {
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:800,height:540}})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  await page.goto(host.url)
  await page.evaluate(async()=>{
    const main=document.querySelector('script[type=module]').src
    window.readGame=(await import(main)).inspect
  })
  const wait=async(check,label)=>{
    const stop=performance.now()+45000
    let state
    do{
      state=await page.evaluate(()=>window.readGame())
      if(state.failure||errors.length)throw Error(state.failure||errors[0])
      if(check(state))return state
      await delay(40)
    }while(performance.now()<stop)
    throw Error('Timeout '+label+' '+JSON.stringify([state.phase,state.tick,state.hud?.play]))
  }
  await wait(s=>s.phase==='menu'&&s.ui.focus==='begin','title')
  await page.keyboard.press('Enter')
  const crossing=await wait(s=>s.phase==='playing'&&s.hud.play?.replans===1,'reroute')
  const end=await wait(s=>s.hud.play?.phase==='arrived','arrival')
  assert.equal(end.hud.play.short,'budget')
  assert.equal(end.hud.play.stepped,true)
  assert.equal(end.hud.play.replans,1)
  assert(crossing.tick>=42)
  await page.close()
  assert.deepEqual(errors,[])
  console.log(JSON.stringify({rerouted:true,arrival:end.hud.play.arrival,stepped:true}))
}finally{
  await browser?.close()
  await host.close()
}
