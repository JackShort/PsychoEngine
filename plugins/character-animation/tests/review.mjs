// Check all local comparisons at desktop and narrow portrait widths.
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import assert from 'node:assert/strict'
const {openGPU}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const directory=path.resolve(process.argv[2])
const browser=await openGPU()
try {
  for(const width of [1170,390]){
    const page=await browser.newPage({viewport:{width,height:880}})
    await page.goto(pathToFileURL(path.join(directory,'review.html')).href)
    const gallery=page.locator('.gallery')
    const labels=gallery.locator('label')
    const count=await labels.count()
    assert(count>=10)
    assert.equal(await page.locator('.shot:visible').count(),1)
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
    assert.equal(await page.evaluate(()=>[...document.images].every(img=>img.naturalWidth>0)),true)
    await page.screenshot({path:path.join(directory,'review-'+width+'.png')})
    for(let j=0;j<count;j++){
      await labels.nth(j).click()
      assert.equal(await gallery.locator('.shot:visible').count(),1)
      assert.equal(await gallery.locator('.shot:visible img').count(),2)
    }
    for(const fold of await page.locator('details').all()){
      await fold.locator('summary').click()
      assert.equal(await fold.locator('table').isVisible(),true)
    }
    const movies=await page.locator('video').all()
    for(const video of movies){
      await video.evaluate(v=>{v.muted=true;v.currentTime=.78})
      await page.waitForFunction(()=>[...document.querySelectorAll('video')].every(v=>v.readyState>=1))
      const clip=await video.evaluate(async v=>{
        await v.play()
        await new Promise((resolve,reject)=>{
          const timer=setTimeout(()=>reject(Error("Movie frame unavailable")),8000)
          v.requestVideoFrameCallback(()=>{clearTimeout(timer);resolve()})
        })
        v.pause()
        return [v.videoWidth,v.videoHeight,v.duration,v.currentSrc.startsWith('data:video/')]
      })
      assert.deepEqual(clip.slice(0,2),[480,270])
      assert(Math.abs(clip[2]-1.5)<.05 && clip[3])
    }
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
    console.log('Checked',count,'pairs and',movies.length,'movies at',width)
    await page.close()
  }
} finally {await browser.close()}
