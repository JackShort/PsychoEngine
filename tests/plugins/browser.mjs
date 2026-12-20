import {openGPU,observe,serve,delay} from '../runtime/harness.mjs'
import assert from 'node:assert/strict'
import path from 'node:path'
import fs from 'node:fs'

const root=process.env.GAME||'target/play'
const dir=process.env.FRAMES||'target/browser'
fs.mkdirSync(dir,{recursive:true})
const server=await serve(root)
const browser=await openGPU()
try {
 const page=await browser.newPage({viewport:{width:Number(process.env.W||1360),height:Number(process.env.H||825)},deviceScaleFactor:1})
 page.setDefaultTimeout(8000)
 const errors=observe(page)
 page.on('worker',w=>console.log('worker',new URL(w.url()).pathname))
 const external=[]
 page.on('request',req=>{if(!req.url().startsWith(server.url)&&!req.url().startsWith('data:'))external.push(req.url())})
 const click=selector=>page.locator(selector).first().click()
 const snap=async name=>{await delay(260);await page.screenshot({path:path.join(dir,name+'.png')})}
 await page.goto(server.url)
 await page.waitForFunction(()=>['menu','failure'].includes(document.body.dataset.phase),{},{timeout:17000})
 const state=await page.evaluate(()=>({phase:document.body.dataset.phase,reason:document.getElementById('failure-message').textContent,first:performance.getEntriesByName('first-playable')[0]?.startTime}))
 console.log('ready',state)
 await snap('start')
 assert.equal(state.phase,'menu')
 await delay(250)
 if(!process.env.TITLE_ONLY) {
  await click('#command')
  await snap('deploy')
  await click('#tools [data-action=all]')
  await click('#tools [data-action=advance]')
  await snap('plan')
  await click('#pause')
  await page.waitForFunction(()=>document.getElementById('clock').value!=='0:00')
  await snap('battle')
  await page.keyboard.press('Digit4')
  await page.keyboard.press('KeyF')
  await delay(500)
  await snap('follow')
  await click('#menu')
  await snap('menu')
  await click('dialog button:has-text("Save")')
  await snap('save')
  console.log('saved',await page.locator('dialog').innerText())
  await click('#close-modal')
 }
 console.log('page errors',errors.length,'external',external)
 assert.equal(errors.length,0)
 assert.deepEqual(external,[])
}finally{await browser.close();await server.close()}
