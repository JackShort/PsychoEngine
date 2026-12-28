// Paired with arcade_page.py. Use the public page, its recording store and
// actual worker. The page's detached inspection is the only observation hook.
import assert from 'node:assert/strict'
import path from 'node:path'
import {serve,openGPU,observe} from '../runtime/harness.mjs'

const host=await serve(path.resolve(process.argv[2]))
let browser
try {
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:1120,height:740}})
  const errors=observe(page)
  await page.goto(host.url)
  const phase=async name=>{
    await page.waitForFunction(want=>[want,'failure'].includes(document.body.dataset.phase),name,{timeout:50000})
    assert.equal(await page.locator('body').getAttribute('data-phase'),name,await page.locator('body').innerText())
  }
  await phase('menu')
  const read=await page.evaluateHandle(async()=> (await import(document.querySelector('script[type=module]').src)).inspect)
  const inspect=()=>read.evaluate(fn=>fn())
  const wait=(test,value)=>page.waitForFunction(test,[read,value],{timeout:45000})
  const click=id=>page.locator('#'+id).click()

  await click('begin')
  await phase('playing')
  await wait(([fn])=>fn().tick>=48)
  await page.keyboard.press('Escape')
  await phase('paused')
  const {tick:paused,quality}=await inspect()
  await click('save')
  await page.getByText('Game saved',{exact:true}).waitFor()
  await click('resume')
  await phase('playing')
  await wait(([fn,at])=>fn().tick>at,paused)
  await click('pause')
  await phase('paused')

  await click('settings')
  const changed=quality==='compact'?'standard':'compact'
  await page.locator('#quality').selectOption(changed)
  await click('close')
  await wait(([fn,want])=>{
    const s=fn()
    return s.quality===want&&s.phase==='paused'&&s.metrics.phases.some(x=>x.mode==='recovering')
  },changed)
  await click('home')
  await phase('menu')
  await click('saves')
  const slot=page.locator('#slots [data-slot="manual"]')
  await slot.getByText('Replay',{exact:true}).click()
  await phase('replay')
  await wait(([fn])=>!fn().replay.seek)
  const {end}=(await inspect()).replay
  assert(end>=paused)

  // Deliver all changes in one turn, before the first seek can finish.
  const target=Math.floor(end/2)
  await page.locator('#scrub').evaluate((range,n)=>{
    for(const x of [1,n+4,0,n]){
      range.value=x
      range.dispatchEvent(new Event('input',{bubbles:true}))
    }
  },target)
  await wait(([fn,n])=>{
    const {tick,replay}=fn()
    return replay.paused&&!replay.seek&&tick===n
  },target)
  await click('playback')
  await wait(([fn])=>{
    const {tick,replay}=fn()
    return replay.paused&&!replay.seek&&tick===replay.end
  })
  await click('playback')
  await wait(([fn,n])=>{
    const {tick,replay}=fn()
    return !replay.paused&&!replay.seek&&tick<n
  },target)

  await click('leaveReplay')
  await phase('menu')
  await click('saves')
  await slot.getByText('Continue',{exact:true}).click()
  await phase('playing')
  assert((await inspect()).tick>=end)
  await click('pause')
  await phase('paused')
  await click('restart')
  await phase('playing')
  const fresh=await inspect()
  assert(fresh.tick<end&&!fresh.replay)
  assert.deepEqual(errors,[])
  console.log('PASS original arcade page, graphics recovery, save and replay at tick',end)
} finally {
  if(browser)await browser.close()
  await host.close()
}
