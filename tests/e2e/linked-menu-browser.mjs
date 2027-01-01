// The browser may compile WebAssembly, while script strings are forbidden.
import assert from 'node:assert/strict'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { openGPU, serve, opened } from '../runtime/harness.mjs'

const [root, work] = process.argv.slice(2)
const server = await serve(root)
let browser
try {
  browser = await openGPU({args:['--mute-audio']})
  const page = await browser.newPage({viewport:{width:640,height:400}})
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  await page.route('**/*', async route => {
    if (route.request().resourceType() !== 'document') return route.continue()
    const response = await route.fetch()
    const policy = "script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:"
    await route.fulfill({response,headers:{...response.headers(),'content-security-policy':policy}})
  })
  await page.addInitScript(() => {
    window.denied = []
    addEventListener('securitypolicyviolation', e => denied.push(e.blockedURI))
  })
  await page.goto(server.url)
  await opened(page)
  await page.evaluate(async () => {
    window.report = (await import(document.querySelector('script[type=module]').src)).inspect
  })
  const wait = (fn,arg) => page.waitForFunction(fn,arg,{timeout:45000})
  const click = async (id, button='left') => {
    await wait(id => report().ui.semantics.some(n => n.id===id && n.interactive),id)
    const b = await page.evaluate(id => report().ui.semantics.find(n => n.id===id).bounds,id)
    await page.mouse.click(b.x+b.width/2,b.y+b.height/2,{button})
  }
  try {
    await wait(() => report().phase==='menu' && report().ui.focus==='start')
    await page.setViewportSize({width:800,height:450})
    await page.keyboard.press('Enter')
    await wait(() => report().phase==='playing' && report().tick>=5)
    await click('prefs')
    await wait(() => report().ui.semantics.some(n => n.id==='prefs' && n.name==='Captions on'))
    await page.evaluate(() => {
      window.dispatchEvent(new Event('blur'))
      window.dispatchEvent(new Event('focus'))
    })
    await click('turn')
    await wait(() => report().hud.play.camera.eye[0]===1)
    await click('flight','right')
    await wait(() => report().hud.play.camera.eye[0]===2)
    await click('pause')
    await wait(() => report().phase==='paused')
    await click('save')
    await wait(() => report().ui.semantics.some(n => n.id==='load'))
    await click('resume')
    await wait(() => report().phase==='playing')
    await click('turn')
    await wait(() => report().hud.play.camera.eye[0]===3)
    await click('pause')
    await click('load')
    await wait(() => report().hud.play.camera.eye[0]===2 && report().phase==='playing')
    await click('turn')
    await wait(() => report().hud.play.camera.eye[0]===3)
    assert.deepEqual(errors, [])
    assert.deepEqual(await page.evaluate(() => report().errors),[])
    await wait(() => report().ui.semantics.some(n => n.id==='status' && n.name.startsWith('playing 3 ')))
    assert.deepEqual(await page.evaluate(() => denied),[])
    console.log('Linked Chromium menu, preferences, right click and save/restore passed')
  } finally {
    const state = await page.evaluate(() => ({report:report(),violations:denied}))
    writeFileSync(join(work,'window.json'),JSON.stringify({...state,errors}))
  }
} finally {
  await browser?.close()
  await server.close()
}
