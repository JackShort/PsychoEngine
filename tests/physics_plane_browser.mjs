// This check sees ordinary game telemetry and the rendered pixels on screen.
// It issues only the player's standard start action.
import assert from 'node:assert/strict'
import {serve,openGPU,delay} from './harness.mjs'

const [root,axis]=process.argv.slice(2)
const host=await serve(root)
const errors=[]
let browser
try{
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:800,height:480},deviceScaleFactor:1})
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
    let s
    do{
      s=await page.evaluate(()=>window.readGame())
      if(s.failure||errors.length)throw Error(s.failure||errors[0])
      if(check(s))return s
      await delay(40)
    }while(performance.now()<stop)
    throw Error('Timeout '+label+' '+JSON.stringify([s.phase,s.tick,s.hud?.play]))
  }
  await wait(s=>s.phase==='menu'&&s.ui.focus==='begin','title')
  await page.keyboard.press('Enter')
  const s=await wait(s=>s.phase==='playing'&&s.tick>=150&&s.metrics.graphics?.plane?.visible===5,'wall contact')
  assert.equal(s.metrics.graphics.renderer,'planar')
  assert.equal(s.hud.play.entries,1)
  assert.equal(s.hud.play.grounded,axis==='xy')
  assert(Math.abs(s.hud.play.x-1.05)<.0005)
  const sprites=Object.fromEntries(s.metrics.graphics.plane.sprites.map(e=>[e.id,e]))
  assert(Math.abs(sprites.runner.at[0]+sprites.runner.size[0]/2-
    sprites.wall.at[0]+sprites.wall.size[0]/2)<.1)
  assert(Math.abs(sprites.ball.at[1]+sprites.ball.size[1]/2-
    sprites.floor.at[1]+sprites.floor.size[1]/2)<.1)
  const shot=await page.screenshot()
  const pixels=await page.evaluate(async src=>{
    const blob=await (await fetch('data:image/png;base64,'+src)).blob()
    const image=await createImageBitmap(blob)
    const ctx=new OffscreenCanvas(image.width,image.height).getContext('2d',{willReadFrequently:true})
    ctx.drawImage(image,0,0)
    const pixel=(x,y)=>Array.from(ctx.getImageData(x,y,1,1).data).slice(0,3)
    return {runner:pixel(484,212),wall:pixel(520,212),ball:pixel(160,216),floor:pixel(160,248),
      slope:pixel(664,76),outside:pixel(664,124)}
  },shot.toString('base64'))
  assert.deepEqual(pixels,{runner:[237,186,97],wall:[67,134,133],ball:[117,195,237],floor:[67,134,133],
    slope:[67,134,133],outside:[13,24,42]})
  await page.close()
  assert.deepEqual(errors,[])
  console.log(JSON.stringify({stop:s.hud.play.stop,aligned:true,pixels}))
}finally{
  await browser?.close()
  await host.close()
}
