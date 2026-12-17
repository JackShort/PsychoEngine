// Smoke-test the generated read-only review, independent of the renderer.
// The same checks apply to a short contact sheet and to a delivered movie.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath,pathToFileURL} from 'node:url'
import {openGPU,observe} from './harness.mjs'

async function inspect(browser,file,prefix){
  const page=await browser.newPage({viewport:{width:1320,height:922}})
  const errors=observe(page)
  try{
    await page.route(/^https?:/,route=>route.abort())
    await page.goto(pathToFileURL(path.resolve(file)).href)
    const data=await page.locator('#data').evaluate(e=>JSON.parse(e.textContent))
    const {rows,sound,markers}=data
    const q=id=>page.locator('#'+id)
    const report={plan:data.plan,frames:rows.length,played:[],masks:[],cues:[],guides:[],screenshots:[]}
    const shot=async tag=>{
      if(!prefix)return
      const output=prefix+'-'+tag+'.png'
      await page.screenshot({path:output})
      report.screenshots.push(output)
    }
    const index=async()=>Number(await q('frame').inputValue())
    const position=async i=>{
      assert.equal(await index(),i)
      assert.equal(Number(await q('index').textContent()),rows[i].i)
      assert.equal(await q('shot').textContent(),rows[i].shot)
      assert.equal(await q('timecode').textContent(),rows[i].timecode)
      if(data.png&&await q('photo').isVisible()){
        await q('photo').evaluate(img=>img.decode())
        assert((await q('photo').getAttribute('src')).endsWith('/'+String(rows[i].i).padStart(6,'0')+'.png'))
      }
    }
    const scrub=async i=>{
      await q('frame').evaluate((slider,i)=>{
        slider.value=String(i)
        slider.dispatchEvent(new Event('input'))
      },i)
      await position(i)
    }
    const layout=async()=>{
      const [scroll,viewport]=await page.evaluate(()=>[document.documentElement.scrollWidth,innerWidth])
      assert.equal(scroll,viewport,'Review is wider than viewport')
    }
    await layout()
    const playable=await q('source').locator('option:enabled').evaluateAll(nodes=>nodes.map(n=>n.value).filter(v=>/^\d+$/.test(v)))
    for(const choice of playable){
      await q('source').selectOption(choice)
      await scrub(0)
      await page.waitForFunction(()=>document.querySelector('video').readyState>=2,null,{timeout:12000})
      const played=await q('movie').evaluate(async v=>{
        v.muted=true
        await v.play()
        await new Promise(resolve=>setTimeout(resolve,360))
        v.pause()
        return {name:v.currentSrc.split('/').at(-1),time:v.currentTime,width:v.videoWidth,height:v.videoHeight}
      })
      const reference=data.movies[Number(choice)]
      assert(played.time>0)
      assert.deepEqual([played.name,played.width,played.height],[reference.file,reference.width,reference.height])
      report.played.push(played)
    }
    if(data.png)await q('source').selectOption('png')
    await scrub(0)
    if(rows.length>1){
      await q('next').click();await position(1)
      await q('prev').click();await position(0)
    }
    const cuts=await q('cuts').locator('button').count()
    assert(cuts>0)
    for(const i of [...new Set([0,cuts-1])]){
      const button=q('cuts').locator('button').nth(i)
      const marker=Number(await button.locator('span').textContent())
      await button.click()
      await position(rows.findIndex(r=>r.i===marker))
    }
    if(sound?.cues.length){
      await page.waitForFunction(()=>document.querySelector('audio').readyState>=1)
      const events=sound.cues
      const nearby=events.find((e,i)=>i&&events[i-1].index===e.index&&events[i-1].cue===e.cue)
      const name=(nearby||events[0]).cue
      const group=events.filter(e=>e.cue===name)
      const first=nearby?group.indexOf(nearby)-1:0
      await scrub(group[first].index)
      await q('cueType').selectOption(name)
      const found=group.findIndex(e=>e.index===group[first].index)
      const event=async i=>{
        const e=group[i]
        await position(e.index)
        assert((await q('cueDetails').textContent()).includes(e.id))
        const sample=await q('audio').evaluate(el=>el.currentTime)*sound.rate+sound.origin
        assert(Math.abs(sample-e.sample)<=1,'WAV cue drift')
        report.cues.push({id:e.id,sample:e.sample,frame:rows[e.index].i})
      }
      await event(found)
      if(group[found+1]){
        await q('nextCue').click();await event(found+1)
        await q('priorCue').click();await event(found)
      }
      await q('fromFrame').click()
      const offset=await q('audio').evaluate(el=>el.currentTime)*sound.rate
      assert(Math.abs(offset-rows[group[found].index].start+sound.origin)<=1)
    }
    if(await q('tracking').isVisible()){
      await q('framing').check()
      const options=await q('subject').locator('option').allTextContents()
      for(const subject of options){
        await q('subject').selectOption(subject)
        const at=row=>row.targets?.filter(t=>t.id===subject).reduce((a,b)=>a&&a.weight>b.weight?a:b,null)
        let i=rows.findIndex((r,j)=>j>0&&!r.cut&&at(r)?.anchor&&at(rows[j-1])?.anchor)
        if(i<0)i=rows.findIndex(r=>at(r)?.anchor)
        if(await q('lowest').isVisible()&&await q('lowest').isEnabled()){
          await q('lowest').click()
          i=await index()
          await position(i)
          const mask=rows[i].masks.find(m=>m.id===subject&&m.shot===at(rows[i]).shot)
          assert(Number.isFinite(mask.visible))
          assert((await q('maskLink').getAttribute('href')).endsWith('/'+mask.file))
          if(data.png){
            await q('mask').evaluate(img=>img.decode())
            await q('overlay').uncheck();assert(!await q('mask').isVisible())
            await q('overlay').check();assert(await q('mask').isVisible())
          }
          report.masks.push({subject,minimum:mask.visible,frame:rows[i].i})
        }
        if(i<0||!at(rows[i])?.anchor)continue
        await scrub(i)
        assert(await q('guides').isVisible())
        const projected=at(rows[i])
        const point=await q('guideAnchor').evaluate(a=>[a.cx.baseVal.value,a.cy.baseVal.value])
        for(const [axis,size] of [data.width,data.height].entries()){
          const ideal=projected.anchor[axis]*size
          assert(Math.abs(ideal-point[axis])<Math.max(.001,Math.abs(ideal)*1e-5))
        }
        const count=await q('guideTrail').evaluate(poly=>poly.points.numberOfItems)
        assert(count>=1&&count<=Math.ceil(data.fps[0]/data.fps[1]/2)+1)
        if(!i||rows[i].cut||rows[i-1].i+1!==rows[i].i)assert.equal(count,1)
        report.guides.push({subject,frame:rows[i].i,point,count})
      }
      await page.evaluate(()=>scrollTo(0,0))
      await shot('guides')
      await q('framing').uncheck()
      assert(!await q('guides').isVisible())
    }
    if(markers.length){
      await q('marks').locator('button').first().click()
      await position(markers[0].index)
    }
    await page.evaluate(()=>scrollTo(0,0))
    await shot('desktop')
    await page.setViewportSize({width:390,height:844})
    await layout()
    await shot('mobile')
    await q('plot').locator('canvas').first().click({position:{x:2,y:12}})
    await position(await index())
    const images=q('gallery').locator('img')
    if(await images.count())await images.evaluateAll(imgs=>Promise.all(imgs.map(img=>{img.loading='eager';return img.decode()})))
    const links=await page.evaluate(()=>[...document.links].map(a=>a.href))
    for(const url of links){
      assert(url.startsWith('file:')&&fs.existsSync(new URL(url)),'Missing local link '+url)
    }
    report.links=links.length
    assert.deepEqual(errors,[])
    return report
  }finally{await page.close()}
}
export async function checkReview(file,prefix){
  const browser=await openGPU()
  try{return await inspect(browser,file,prefix)}finally{await browser.close()}
}
if(path.resolve(process.argv[1]||'')===fileURLToPath(import.meta.url)){
  const [file,prefix]=process.argv.slice(2)
  if(!file)throw Error('Use node tests/cinema-review-check.mjs REVIEW.html [SCREENSHOT_PREFIX]')
  console.log(JSON.stringify(await checkReview(file,prefix),null,2))
}
