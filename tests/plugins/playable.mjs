// Real browser inputs against a sealed build or export. No test hooks into the VM.
import {serve,openGPU,observe} from '../runtime/harness.mjs'
import {mkdir,writeFile,readFile} from 'node:fs/promises'
import {strict as assert} from 'node:assert'
import path from 'node:path'

const {GAME,FRAMES='target/playable',W=1350,H=810,REPORT,INPUTS,SHORT}=process.env
const root=GAME||JSON.parse(await readFile(REPORT+'/author.json')).export
const server=await serve(root),browser=await openGPU()
const page=await browser.newPage({viewport:{width:+W,height:+H},deviceScaleFactor:1})
const errors=observe(page)
page.on('response',r=>{if(r.status()>=400)errors.push(r.status()+' '+r.url())})
await mkdir(FRAMES,{recursive:true})
const inspect=()=>page.evaluate(async()=>{const mod=await import(document.querySelector('script[type=module]').src);return mod.inspect()})
async function capture(name){
  const file=path.join(FRAMES,name)
  await page.screenshot({path:file+'.png',timeout:12000})
  const report=await inspect()
  await writeFile(file+'.json',JSON.stringify(report,null,2))
  console.log(name,report.game,report.phase,report.tick,report.audio?.files,report.metrics?.frameMs,report.camera?.eye)
  return report
}
async function phase(name){
  await page.waitForFunction(expected=>[expected,'failure'].includes(document.body.dataset.phase),name,{timeout:150000})
  const state=await inspect()
  if(state.phase!==name)throw Error((await page.locator('body').innerText()).slice(-1000))
}
async function advance(tick){
  const entry=await page.evaluateHandle(async()=> (await import(document.querySelector('script[type=module]').src)).inspect)
  try{
    await page.waitForFunction(([fn,target])=>{
      const {tick,phase}=fn()
      return tick>=target||phase==='result'||phase==='failure'
    },[entry,tick],{timeout:25000,polling:20})
  }finally{await entry.dispose()}
}
async function sequence(list){
  const held=new Set()
  for(const [tick,keys,label] of list){
    await advance(tick)
    if(label)await capture(label)
    const next=new Set(keys)
    for(const key of held)if(!next.has(key)){await page.keyboard.up(key);held.delete(key)}
    for(const key of next)if(!held.has(key)){await page.keyboard.down(key);held.add(key)}
  }
  for(const key of held)await page.keyboard.up(key)
}
try{
  await page.goto(server.url,{waitUntil:'load'})
  await phase('menu')
  await page.waitForTimeout(1100)
  const opening=await capture('start')
  if(SHORT!=='menu'){
    if(opening.ui?.backend==='wgpu')await page.keyboard.press('Enter')
    else await page.locator('#begin').click()
    await phase('playing')
    const inputs=INPUTS?JSON.parse(INPUTS):[
      [26,[],'play'],[35,['w']],[95,[],'moving'],[121,[],'after']
    ]
    await sequence(inputs)
    const state=await inspect()
    assert(state.tick>0 && ['playing','result'].includes(state.phase),JSON.stringify(state).slice(0,320))
    if(!SHORT&&state.phase==='playing'){
      await page.keyboard.press('Escape')
      await phase('paused')
      await capture('paused')
      if(opening.ui?.backend==='wgpu'){
        await page.keyboard.press('Tab')
        await page.keyboard.press('Enter')
      }else await page.locator('#save').click()
      await page.waitForTimeout(330)
      if(opening.ui?.backend==='wgpu')await page.keyboard.press('Escape')
      else await page.locator('#resume').click()
      await phase('playing')
      await advance(state.tick+15)
      await capture('resumed')
    }
  }
  const last=await inspect()
  const problems=[...(last.errors||[]),...(last.audio?.errors||[])]
  assert.equal(problems.length,0,JSON.stringify(problems).slice(-1300))
  assert.equal(errors.length,0,errors.join(' ').slice(-1300))
  console.log('Verified',opening.game)
} catch(e){
  console.log('Failure',await page.locator('body').innerText({timeout:1500}).catch(()=>'no body'))
  await page.screenshot({path:path.join(FRAMES,'failure.png'),timeout:4000}).catch(()=>{})
  throw e
}finally{await browser.close();await server.close()}
