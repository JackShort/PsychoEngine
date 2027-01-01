// Capture the shipped page. ui_renderer_swap.py compares real text pixels on both players.
import assert from 'node:assert/strict'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { openGPU, serve, opened } from '../runtime/harness.mjs'

const [root, work] = process.argv.slice(2)
const server = await serve(root)
let browser
try {
  browser = await openGPU({args:['--mute-audio']})
  const page = await browser.newPage({viewport:{width:640,height:400},deviceScaleFactor:1})
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  await page.goto(server.url)
  await opened(page)
  await page.evaluate(async () => {
    window.report = (await import(document.querySelector('script[type=module]').src)).inspect
  })
  const wait = (fn,arg) => page.waitForFunction(fn,arg,{timeout:45000})
  const click = async id => {
    await wait(id => report().ui.semantics.some(n => n.id===id && n.interactive),id)
    const b = await page.evaluate(id => report().ui.semantics.find(n => n.id===id).bounds,id)
    await page.mouse.click(b.x+b.width/2,b.y+b.height/2)
    await page.mouse.move(500,300)
  }
  const capture = async (phase,name) => {
    await wait(phase => report().phase===phase && report().ui.semantics.some(n => n.name==='Resume'),phase)
    const state = await page.evaluate(async () => {
      for(let i=0;i<6;i++) await new Promise(requestAnimationFrame)
      return report()
    })
    writeFileSync(join(work,name+'.json'),JSON.stringify(state))
    await page.screenshot({path:join(work,name+'.png')})
  }
  try {
    await capture('menu','menu')
    await click('start')
    await wait(() => report().phase==='playing' && report().tick>=30)
    await click('pause')
    await capture('paused','paused')
    await click('resume')
    await wait(() => report().phase==='playing')
    await click('pause')
    await capture('paused','again')
    assert.deepEqual(errors,[])
  } finally {
    const last = await page.evaluate(() => report())
    writeFileSync(join(work,'last.json'),JSON.stringify({last,errors}))
  }
} finally {
  await browser?.close()
  await server.close()
}
