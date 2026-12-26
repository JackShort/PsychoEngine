// scripts/with-env python3 -B scripts/author.py tests/fixtures/bench-courtyard.venom --out target/cache
// scripts/with-env node tests/e2e/shadow-cache.mjs target/cache
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture,initFixture} from '../runtime/harness.mjs'
import {installLiveEdit} from '../../tools/live/edit.mjs'
import {installStudio} from '../../tools/live/studio.mjs'

const {export:root,build}=JSON.parse(await readFile(join(process.argv[2],'author.json')))
const content='app-'+build
const MiB=1048576
const config={root,client:content,content,width:960,height:540,compact:false}
await fixture(async page=>{
  const exercise=async control=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const camera=world.scene.entities.find(e=>e.components.Camera)
    const base={eye:camera.components.Transform.translation,target:camera.components.Camera.target,
      alpha:1,debug:1,jitter:false}
    const sample=async(options,steps=1)=>{
      for(let i=0;i<steps;i++){
        g.advance(1)
        await draw({...base,seconds:g.tick()/60,...options})
      }
      const s=JSON.parse(r.report())
      return {memory:s.memoryEstimate,cache:s.sunCascadeRefresh.staticCache,
        sun:s.shading.sunShadows,targets:Object.fromEntries(s.allocations.map(a=>[a.id,a.bytes]))}
    }
    // Match the entire sequence, including distant refresh turns. A cut
    // would also refresh the staggered cascades, changing the reference.
    const fixed=await sample({shadowCacheMiB:control?0:16},24)
    const held=await r.viewPixels(0,false)
    if(control){
      window.uncached={pixels:held,digest:g.digest()}
      document.querySelector('canvas').replaceWith(document.createElement('canvas'))
      return
    }
    if(!held.length||held.length!==uncached.pixels.length)throw Error('Missing direct-light reference')
    if(g.digest()!==uncached.digest)throw Error('Cache controls mutated the game')
    let error=0
    for(let i=0;i<held.length;i++)error=Math.max(error,Math.abs(held[i]-uncached.pixels[i]))
    const disabled=await sample({shadowCacheMiB:0},4)
    const ample=await sample({gpuBudgetMiB:768},36)
    const tight=await sample({gpuBudgetMiB:1})
    const blur=await sample({debug:0,grade:{motionBlur:{}}},2)
    const dof=await sample({debug:0,optics:{focusMeters:1.4,aperture:1.4}},2)
    const warm=await sample({debug:0})
    r.resize(800,450,1)
    const resized=await sample({debug:0})
    return {fixed,disabled,ample,tight,blur,dof,warm,resized,error}
  }
  await page.evaluate(exercise,true)
  await initFixture(page,config)
  const results=await page.evaluate(exercise,false)
  const {fixed,disabled,ample,tight,blur,dof,warm,resized,error}=results
  for(const s of [fixed,disabled,ample,tight,blur,dof,warm,resized]){
    const c=s.cache
    assert.deepEqual(s.sun.resolution,[2048,2048])
    assert.equal(c.layerBytes,16*MiB)
    assert.equal(c.layers.length*c.layerBytes,c.usedBytes)
    assert.equal(c.usedBytes,s.targets.sunStaticCache)
    assert.equal(c.usedBytes,s.sun.staticCacheBytes)
    assert.equal(s.sun.liveBytes,s.targets.distantSun+s.targets['near sun']+s.targets['far sun'])
    assert.equal(s.sun.bytes,s.sun.liveBytes+c.usedBytes)
    // A draw that names an overall budget counts everything against it.
    // Otherwise only the live maps share the shadow pool.
    if(s===ample||s===tight)assert.equal(c.nonCacheBytes+c.usedBytes,s.memory)
    else assert(c.nonCacheBytes>=s.sun.liveBytes&&c.nonCacheBytes+c.usedBytes<s.memory)
    assert(c.usedBytes<=c.budgetBytes)
    assert(s.targets.distantSun>=48*MiB)
    assert.equal(s.targets['refraction scene'],8)
  }
  assert.equal(fixed.cache.usedBytes,16*MiB)
  assert(fixed.cache.hits>0&&fixed.cache.bypasses>0)
  assert.equal(disabled.cache.usedBytes,0)
  assert.equal(disabled.cache.mode,'off')
  assert(disabled.cache.fullDraws>fixed.cache.fullDraws)
  assert(ample.cache.usedBytes>fixed.cache.usedBytes)
  assert.equal(ample.cache.mode,'auto')
  assert.equal(tight.cache.usedBytes,0)
  assert(tight.cache.evictions>ample.cache.evictions)
  assert(error<.001,'Static reuse changed direct lighting by '+error)
  assert.equal(fixed.targets['motion blur hdr'],8)
  assert.equal(blur.targets['motion blur hdr'],960*540*8)
  assert.equal(dof.targets['dof near bokeh'],480*270*8)
  assert.equal(warm.targets['dof near bokeh'],dof.targets['dof near bokeh'])
  assert.equal(resized.targets['motion blur hdr'],8)
  console.log('Shadow cache and lens targets passed', {error,fixed:fixed.cache,auto:ample.cache})

  // Use the actual exported app and player worker for the development overlay.
  // Provide the same editing bridge as the host without altering sealed files.
  const manifest=JSON.parse(await readFile(join(root,'manifest.json')))
  await page.setViewportSize({width:1360,height:810})
  await page.addInitScript(installLiveEdit,{build,revision:null})
  await page.addInitScript(installStudio)
  await page.goto(new URL('index.html',page.url()).href)
  await page.evaluate(async path=>{
    const player=await import('./'+path)
    globalThis.__studioShadowCache=player.setShadowCacheBudget
    globalThis.readCache=()=>player.inspect().metrics.graphics?.sunCascadeRefresh?.staticCache
  },manifest.files['main.mjs'].path)
  await page.waitForFunction(()=>readCache()?.layerBytes>0,null,{timeout:60000})
  await page.keyboard.press('Enter')
  await page.keyboard.press('F1')
  const studio=page.locator('#__pe-studio-root')
  await studio.locator('[data-action=shadow-cache]').click()
  const panel=studio.locator('[data-panel=shadow-cache]')
  for(const cap of ['0','16','auto']){
    await panel.getByLabel('Sun shadow cache budget').selectOption(cap)
    await page.waitForFunction(cap=>{
      const c=readCache()
      return c&&String(c.requestedMiB??'auto')===cap&&c.usedBytes<=c.budgetBytes&&
        localStorage.getItem('game.renderer.shadowCacheMiB')===cap
    },cap,{timeout:15000})
    assert.match(await panel.innerText(),/bypasses/)
  }
  await panel.getByText('Show in play').click()
  await page.keyboard.press('F1')
  await studio.locator('.badge .cache').waitFor({state:'visible'})
},config)
