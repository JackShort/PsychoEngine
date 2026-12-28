// Check an unmodified linked export with and without HTTP Brotli.
import assert from 'node:assert/strict'
import { openGPU, serve } from '../runtime/harness.mjs'
const root = process.argv[2]
const browser = await openGPU({args:['--mute-audio']})
try {
  for (const brotli of [true,false]) {
    const server = await serve(root, {brotli})
    const page = await browser.newPage({viewport:{width:640,height:400}})
    try {
      await check(page, server, brotli)
    } finally {
      await page.close()
      await server.close()
    }
  }
} finally {
  await browser.close()
}

async function check(page, server, brotli) {
  const responses = [], errors = []
  page.on('pageerror', e=>errors.push(e.message))
  page.on('response', res=>{
    const name = new URL(res.url()).pathname.split('/').pop()
    if (res.status() >= 400) errors.push(name+' '+res.status())
    responses.push([name, res.headers()['content-encoding'] || 'identity'])
  })
  await page.route('**/*', async route => {
    if (route.request().resourceType() !== 'document') return route.continue()
    const response = await route.fetch()
    const policy = "script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:"
    await route.fulfill({response,headers:{...response.headers(),'content-security-policy':policy}})
  })
  await page.goto(server.url)
  await page.evaluate(async () => {
    window.report = (await import(document.querySelector('script[type=module]').src)).inspect
  })
  try {
    await page.waitForFunction(()=>['menu','playing','error'].includes(report().phase),null,{timeout:45000})
    if (await page.evaluate(()=>report().phase==='menu')) await page.keyboard.press('Enter')
    await page.waitForFunction(()=>report().phase==='playing' && report().tick >= 6,null,{timeout:45000})
  } catch (error) {
    console.error(await page.evaluate(()=>[report().phase,report().tick,report().error]),responses,errors)
    throw error
  }
  assert.deepEqual(errors,[])
  for (const file of ['player_bg.wasm','interface.pui','scenery.json']) {
    const got = responses.filter(([n])=>n===file || n===file+'.br')
    assert.deepEqual(got, brotli ? [[file,'br']] : [[file+'.br','identity']])
  }
  for (const file of ['transfer.mjs','transfer.wasm']) {
    assert.equal(responses.filter(([n])=>n===file).length,brotli ? 0 : 1)
    assert.equal(responses.filter(([n])=>n===file+'.br').length,0)
  }
  console.log('Linked game reached play with', brotli ? 'HTTP Brotli' : 'direct Brotli')
}
