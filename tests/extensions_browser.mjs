// Run the exported container, including its actual browser game loop and GPU.
import assert from "node:assert/strict"
import {mkdir} from "node:fs/promises"
import {join} from "node:path"
import {delay,openGPU,serve} from "./harness.mjs"

const [root,folder]=process.argv.slice(2)
const server=await serve(root)
let browser
try{
  browser=await openGPU({args:["--mute-audio"]})
  const page=await browser.newPage({viewport:{width:800,height:480}})
  const errors=[]
  page.on("pageerror",e=>errors.push(e.message))
  page.on("console",m=>{if(m.type()==="error")errors.push(m.text())})
  page.on("crash",()=>errors.push("player crash"))
  await page.goto(server.url)
  await page.evaluate(async()=>{
    window.inspectDemo=(await import(document.querySelector("script[type=module]").src)).inspect
  })
  const wait=async predicate=>{
    const deadline=performance.now()+45000
    let state
    do {
      state=await page.evaluate(()=>window.inspectDemo())
      if(errors.length||state.failure)throw new Error(errors[0]||state.failure)
      if(predicate(state))return state
      await delay(25)
    }while(performance.now()<deadline)
    throw new Error(JSON.stringify({phase:state.phase,tick:state.tick,play:state.hud?.play}))
  }
  const initial=await wait(s=>s.phase==="playing"||s.phase==="menu"&&s.metrics.frames>=2)
  if(initial.phase==="menu")await page.keyboard.press("Enter")
  const result=await wait(s=>s.tick>=180)
  const ui=result.hud.play
  assert.equal(ui.samples,8*(result.tick-1))
  assert.ok(ui.height>1 && ui.height<1.15)
  if(folder){
    await mkdir(folder,{recursive:true})
    await page.screenshot({path:join(folder,"springs.png")})
  }
  assert.deepEqual(errors,[])
  console.log(JSON.stringify({chromium:browser.version(),tick:result.tick,frames:result.metrics.frames,ui}))
}finally{
  await browser?.close()
  await server.close()
}
