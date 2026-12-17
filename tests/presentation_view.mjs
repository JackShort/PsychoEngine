// Optional offline smoke test. Use a full installed Chrome binary in headless mode.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'

const entry=process.env.PSYCHOENGINE_PLAYWRIGHT||
  (process.env.NODE_LIB&&path.join(process.env.NODE_LIB,'playwright','index.mjs'))
const {chromium}=await import(entry?pathToFileURL(entry).href:'playwright')
const root=path.resolve(process.argv[2])
const url=pathToFileURL(path.join(root,'index.html')).href
const data=JSON.parse(fs.readFileSync(path.join(root,'review.json')))
const browser=await chromium.launch({headless:true,executablePath:process.env.CHROMIUM||undefined,
  args:['--disable-gpu','--disable-software-rasterizer','--disable-features=WebGPU,Vulkan','--disable-background-networking']})
try{
  const ctx=await browser.newContext({offline:true,serviceWorkers:'block',viewport:{width:1440,height:900}})
  const page=await ctx.newPage(),errors=[]
  page.on('request',r=>{if(!r.url().startsWith(pathToFileURL(root).href+'/'))errors.push('non-local file')})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text().slice(0,200))})
  page.setDefaultTimeout(5000)
  await page.goto(url)
  await page.locator('#view h1').waitFor()
  assert.equal(await page.locator('#games a').count(),Object.keys(data.games).length)
  assert.equal(await page.locator('header .pending').innerText(),'Human review pending')
  const initial=await page.evaluate(()=>[...document.querySelectorAll('.tile')].map(a=>[a.hash,a.ariaCurrent]))
  if(initial.length>1){
    const next=initial[(initial.findIndex(([,current])=>current==='true')+1)%initial.length][0]
    await page.keyboard.press('ArrowRight')
    await page.waitForFunction(hash=>location.hash===hash,next)
  }
  const pair=data.items.findIndex((i,k)=>i.format==='image'&&data.items.some((j,n)=>k!==n&&
    i.source===j.source&&i.game===j.game&&i.case===j.case&&i.format===j.format&&String(i.size)===String(j.size)))
  if(pair!==-1){
    const i=data.items[pair]
    const other=data.items.findIndex((j,n)=>pair!==n&&i.source===j.source&&i.game===j.game&&
      i.case===j.case&&i.format===j.format&&String(i.size)===String(j.size))
    await page.goto(url+'#compare/'+pair+'/'+other)
    await page.click('#split')
    await page.locator('.wipe input').fill('35')
    assert((await page.locator('#overlay').getAttribute('style')).includes('35%'))
    await page.click('#dual')
  }
  await page.click('#coverageNav')
  await page.locator('table').waitFor()
  assert.equal(await page.locator('tbody tr').count(),Object.values(data.games).reduce((s,g)=>s+Object.keys(g.builds).length,0))
  assert.equal(await page.locator('#alerts div').count(),data.failed.length+data.missing.length)
  await page.setViewportSize({width:390,height:844})
  assert(await page.evaluate(()=>document.body.scrollWidth<=innerWidth))
  if(data.items.length){
    await page.click('#frameNav')
    await page.locator('.caption').waitFor()
    assert(await page.evaluate(()=>document.body.scrollWidth<=innerWidth))
  }
  await page.evaluate(async()=>{
    for(const item of JSON.parse(document.getElementById('data').textContent).items){
      if(item.format==='image'){
        const image=new Image()
        image.src=item.file
        await image.decode()
        if(image.naturalWidth!==item.size[0]||image.naturalHeight!==item.size[1])throw Error('Wrong dimensions')
      }else{
        const element=document.createElement(item.format)
        await new Promise((resolve,reject)=>{
          element.onloadedmetadata=resolve
          element.onerror=()=>reject(Error('Unsupported media '+item.case))
          element.preload='metadata'
          element.src=item.file
        })
        if(!element.paused||!(element.duration>0))throw Error('Unexpected media state')
      }
    }
  })
  assert.deepEqual(errors,[])
  console.log('Offline presentation viewer passed with',data.items.length,'recorded items')
}finally{
  await browser.close()
}
