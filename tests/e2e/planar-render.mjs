// A real exported page and its dedicated GPU worker.
import assert from 'node:assert/strict'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { openGPU, serve } from '../runtime/harness.mjs'

const [root, work] = process.argv.slice(2)
const server = await serve(root)
let browser
try {
  browser = await openGPU({args:['--mute-audio']})
  const page = await browser.newPage({viewport:{width:640,height:360},deviceScaleFactor:1})
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  page.on('console', msg => {
    if (['warning','error'].includes(msg.type())) console.error(msg.text().slice(0,500))
  })
  await page.goto(server.url)
  await page.evaluate(async () => {
    window.report = (await import(document.querySelector('script[type=module]').src)).inspect
  })
  const wait = fn => page.waitForFunction(fn,undefined,{timeout:45000})
  const capture = async name => {
    const state = await page.evaluate(async () => {
      for(let i=0;i<6;i++) await new Promise(requestAnimationFrame)
      return report()
    })
    state.captureCanvas=await page.evaluate(()=>Array.from(document.querySelectorAll('canvas'), c=>({width:c.width,height:c.height,rect:c.getBoundingClientRect().toJSON(),filter:getComputedStyle(c).filter})))
    writeFileSync(join(work,name+'.json'),JSON.stringify(state))
    await page.screenshot({path:join(work,name+'.png')})
  }
  try {
    await wait(() => report().phase==='menu' && report().ui.semantics.some(n => n.id==='begin'))
    const b=await page.evaluate(()=>report().ui.semantics.find(n=>n.id==='begin').bounds)
    await page.mouse.click(b.x+b.width/2,b.y+b.height/2)
    await wait(() => report().phase==='playing' && report().tick>=30 && report().metrics.graphics?.plane)
    await capture('game')
    await page.mouse.click(320,180)
    await page.mouse.move(40,40)
    await wait(() => report().ui.semantics.some(n => n.id==='picked'))
    await capture('picked')
    // Resize the backing resource while the UI view is cached. The marker
    // must follow the orthographic camera on both resized outputs.
    for (const [width,height,name] of [[800,450,'expanded'],[640,360,'restored']]) {
      await page.setViewportSize({width,height})
      await page.waitForFunction(([w,h]) => {
        const p=report().metrics.graphics?.plane?.sprites.at(-1)?.at
        const shift = w===800 ? 0.5 : 0
        return p && p[0]===w/2+shift && p[1]===h/2+shift
      }, [width,height], {timeout:15000})
      await capture(name)
    }
    assert.deepEqual(errors,[])
  } catch (err) {
    console.error(errors)
    await capture('failure')
    throw err
  }
} finally {
  await browser?.close()
  await server.close()
}
