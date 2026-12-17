// Black-box tests of a blank project authored with examples/programs/lantern.psy.
import assert from 'node:assert/strict'
import path from 'node:path'
import fs from 'node:fs'
import {openGPU,observe,serve,delay} from './harness.mjs'

const width=Number(process.env.W||1140),height=Number(process.env.H||724)
const dir=process.env.FRAMES||'target/journey'
fs.mkdirSync(dir,{recursive:true})
const server=await serve(process.env.GAME||'examples/lantern-road/dist/web')
const browser=await openGPU()
try{
  const page=await browser.newPage({viewport:{width,height},deviceScaleFactor:1,hasTouch:width<700})
  const errors=observe(page)
  const outside=[]
  page.on('request',r=>{if(!r.url().startsWith(server.url)&&!r.url().startsWith('data:'))outside.push(r.url())})
  page.setDefaultTimeout(6200)
  const snap=async name=>{await delay(200);await page.screenshot({path:path.join(dir,name+'.png')})}
  const click=selector=>page.locator(selector).first().click()
  const key=k=>page.keyboard.press(k)
  const phase=name=>page.waitForSelector('body[data-phase='+name+']',{timeout:16000})
  const text=(id,word)=>page.waitForFunction(([id,word])=>document.getElementById(id).textContent.includes(word),[id,word])
  try{
    await page.goto(server.url)
    await page.waitForFunction(()=>['menu','failure'].includes(document.body.dataset.phase),null,{timeout:16000})
    await snap('start')
    if(await page.getAttribute('body','data-phase')!=='menu')throw Error(await page.innerText('#blurb'))
    await click('#audio')
    await text('audio','Sound on')
    await click('#begin')
    await phase('playing')
    await page.waitForSelector('#use')
    await snap('player')
    await key('e')
    await text('line','spark')
    await snap('letter')
    await click('#back')
    await page.waitForSelector('#use')
    await click('#use')
    await page.waitForSelector('#talk')
    await key('2')
    await text('line','lamp')
    await click('#choices button')
    await text('bag','spark')
    await text('bag','map')
    await click('#save')
    await text('status','saved')
    await key('Escape')
    await phase('paused')
    await click('#resume')
    await phase('playing')
    await page.reload()
    await phase('menu')
    await click('#resume')
    await phase('playing')
    await text('bag','spark')
    await page.locator('#world').focus()
    await page.keyboard.down('w')
    await delay(270)
    await key('Space')
    await text('bag','ember')
    await snap('crossing')
    await phase('result')
    await page.keyboard.up('w')
    await text('kicker','Journey complete')
    await snap('end')
    await click('#begin')
    await phase('playing')
    await page.waitForSelector('#use')
    assert.equal(await page.textContent('#bag'),'')
    assert.deepEqual(errors,[])
    assert.deepEqual(outside,[])
    console.log('PASS dialogue, cancellation, save, pause, restore, dash, completion, restart, local-only resources')
  }catch(e){
    console.error((await page.locator('body').innerText()).slice(-390))
    await snap('error')
    throw e
  }
}finally{
  await browser.close()
  await server.close()
}
