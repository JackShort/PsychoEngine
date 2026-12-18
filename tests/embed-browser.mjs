// Run against the root of a spatial web export. The page owns only its host element.
import assert from 'node:assert/strict'
import {openGPU, serve} from './harness.mjs'

const root = process.argv[2]
assert.ok(root, 'Provide an exported game directory')
const browser = await openGPU({args: ['--enable-unsafe-webgpu']})
const server = await serve(root, {fixture:true, gzip:false})
try {
  const page = await browser.newPage({viewport:{width:512,height:288}})
  const errors = []
  page.on('pageerror',error=>{ errors.push(error.message); console.error(error.message) })
  await page.goto(server.url)
  const ready = await page.evaluate(async () => {
    const {files} = await (await fetch('manifest.json')).json()
    const {mount} = await import(new URL('embed.mjs',new URL(files['runtime.mjs'].path,location.href)))
    document.body.replaceChildren()
    document.body.style.height = '100vh'
    window.framesSeen = 0
    window.lost = 0
    window.recoveries = 0
    window.crossings = []
    window.player = mount(document.body, {
      quality:'compact', readyWhen:'detail', speed:0,
      onDeviceLost: () => window.lost++,
      onEvent(e) {
        if (e.type === 'frame') window.framesSeen++
        if (e.type === 'recovered') window.recoveries++
        if (e.type === 'sequence') window.crossings.push(e)
        if (e.type === 'error') throw Error(e.reason)
      }
    })
    return player.ready
  })
  assert.equal(ready.quality,'compact')
  assert.ok(ready.frame >= 1)
  assert.equal(ready.tick,0)
  const worker = page.workers().find(w=>w.url().endsWith('/runtime.mjs'))
  assert.ok(worker)
  // Fail one draw, exercising the real reconnection path on the same Game.
  await worker.evaluate(async()=>{
    const {Renderer} = await import(new URL('player.js',location.href))
    const draw = Renderer.prototype.draw
    Renderer.prototype.draw = function() {
      Renderer.prototype.draw = draw
      throw Error('device_lost: test draw')
    }
  })
  await page.waitForFunction(()=>lost===1 && recoveries===1,null,{timeout:10000}).catch(async error=>{
    console.error(await page.evaluate(()=>({lost,recoveries,framesSeen})))
    throw error
  })
  assert.equal(await page.evaluate(()=>player.setQuality('standard')),'standard')
  const before = await page.evaluate(()=>{
    player.resize(320,180)
    return window.framesSeen
  })
  await page.waitForFunction(n=>window.framesSeen>n+1 && player.canvas.width===320 && player.canvas.height===180,before)
  const atRejection = await page.evaluate(async()=>{
    // Unknown names or older Wasm must reject without killing playback.
    try { await player.setParam('test.nonexistent',0) }
    catch (e) {
      if (!/does not support|unknown|undeclared|missing|nonexistent/i.test(e.message)) throw e
      return window.framesSeen
    }
    throw Error('Unknown parameter was accepted')
  })
  await page.waitForFunction(n=>window.framesSeen>n, atRejection)
  // Exercise a real sequence on the worker. The camera can play over a held tick.
  const sample = await page.evaluate(async()=>{
    await player.sequence({op:'load',sequence:{
      version:1,fps:[24,1],shots:[{id:'hold',camera:'game',range:[0,24],startTick:0,speed:0,muteEvents:true}],
      markers:[{frame:12,label:'half'}]
    }})
    const sample=await player.sequence({op:'seek',frame:6})
    await player.sequence({op:'play'})
    player.setSpeed(1)
    return sample
  })
  assert.equal(sample.frame,6)
  await page.waitForFunction(()=>crossings.some(e=>e.finished),null,{timeout:10000})
  const final=await page.evaluate(async()=>{
    player.setSpeed(0)
    const status=await player.sequence({op:'status'})
    await player.sequence({op:'clear'})
    return [status.playing,status.sample.tick,crossings.flatMap(e=>e.markers.map(m=>m.label))]
  })
  assert.deepEqual(final,[false,0,['half']])
  await page.evaluate(()=>player.destroy())
  assert.equal(await page.locator('canvas').count(),0)
  assert.deepEqual(errors,[])
  console.log('Embedded WebGPU player passed',ready.build,'ready at frame',ready.frame)
} finally {
  await browser.close()
  await server.close()
}
