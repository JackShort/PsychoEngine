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
    const galleries=page.locator('.panels')
    assert.equal(await galleries.count(),2)
    let tests=0
    for(const gallery of await galleries.all()){
      const labels=gallery.locator('label')
      const count=await labels.count()
      assert(count>=3)
      tests+=count
      assert.equal(await gallery.locator('.pair:visible').count(),1)
      assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
      assert.equal(await page.evaluate(()=>[...document.images].every(img=>img.naturalWidth>0)),true)

      for(let j=0;j<count;j++){
        await labels.nth(j).click()
        assert.equal(await gallery.locator('.pair:visible').count(),1)
        assert.equal(await gallery.locator('.pair:visible img').count(),3)
      }
      await labels.first().click()
    }
    const tables=await page.locator('details').all()
    assert.equal(tables.length,2)
    for(const table of tables){
      await table.locator('summary').click()
      assert.equal(await table.locator('tbody tr:visible').count(),12)
      await table.locator('summary').click()
    }
    const movies=await page.locator('video').all()
    assert([0,2].includes(movies.length))
    for(const video of movies){
      await video.evaluate(v=>{v.muted=true;v.currentTime=.9})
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
      assert.deepEqual(clip.slice(0,2),[640,360])
      assert(Math.abs(clip[2]-2.5)<.05 && clip[3])
    }
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
    await page.evaluate(()=>scrollTo(0,0))
    await page.screenshot({path:path.join(directory,'voice-review-'+width+'.png')})
    await page.locator('.panels').first().screenshot({path:path.join(directory,'voice-shots-'+width+'.png')})
    console.log('Checked',tests,'pairs and',movies.length,'movies at',width)
    await page.close()
  }
} finally {await browser.close()}
