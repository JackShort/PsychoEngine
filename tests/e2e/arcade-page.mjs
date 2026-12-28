// Paired with arcade_page.py. Use the public page, its recording store and
// actual worker. The page's detached inspection is the only observation hook.
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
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

  // Keep the recording produced by the worker, but file a copy under a
  // different simulation fingerprint, just as an earlier build would.
  await click('pause')
  await phase('paused')
  await click('home')
  await phase('menu')
  await click('saves')
  const downloading=page.waitForEvent('download')
  await slot.getByText('Download',{exact:true}).click()
  const record=await readFile(await (await downloading).path(),'utf8')
  const family='arcade.'+fresh.game+'.',key=family+'earlier.manual'
  await page.evaluate(({family,key,build,record,ticks})=>{
    const date=Date.now()
    localStorage.setItem(key,JSON.stringify({slot:'manual',record,date,ticks}))
    localStorage.setItem(family+'refused',JSON.stringify({build,saves:['earlier.manual.'+date]}))
  },{family,key,build:fresh.build,record,ticks:end})
  const earlier=page.locator('#slots [data-slot="other"]')
  async function reopen(){
    await page.reload()
    await phase('menu')
    await click('saves')
    await earlier.waitFor()
  }
  await reopen()
  assert.match(await earlier.innerText(),/It does not fit this one/)
  assert.equal(await earlier.getByRole('button',{name:'Continue'}).count(),0)
  assert.equal(await earlier.getByRole('button',{name:'Download'}).count(),1)
  // Replacing this particular recording invalidates the refusal, even
  // without changing the build. A foreign save cannot be replayed directly.
  await page.evaluate(key=>{
    const next=JSON.parse(localStorage.getItem(key))
    ++next.date
    localStorage.setItem(key,JSON.stringify(next))
  },key)
  await reopen()
  assert.doesNotMatch(await earlier.innerText(),/It does not fit this one/)
  assert.equal(await earlier.getByRole('button',{name:'Replay'}).count(),0)
  await earlier.getByRole('button',{name:'Continue'}).click()
  await phase('playing')
  assert.deepEqual(errors,[])
  console.log('PASS original arcade page, graphics recovery, save replacement and replay at tick',end)
  await page.close()
  await interfacePage(browser,process.argv[3])
} finally {
  if(browser)await browser.close()
  await host.close()
}

// Keep the authored interface on this second project. Click the real canvas
// controls, select a downloaded file and reload from the persistent journal.
async function interfacePage(browser,folder){
  const host=await serve(path.resolve(folder))
  const page=await browser.newPage({viewport:{width:1120,height:740}})
  const errors=observe(page)
  let read
  try{
    async function menu(){
      await page.goto(host.url)
      await page.waitForFunction(()=>document.body.dataset.phase==='menu',null,{timeout:45000})
      read=await page.evaluateHandle(async()=> (await import(document.querySelector('script[type=module]').src)).inspect)
    }
    const inspect=()=>read.evaluate(fn=>fn())
    const wait=(test,value)=>page.waitForFunction(test,[read,value],{timeout:30000})
    async function press(id){
      await wait(([fn,id])=>fn().ui.semantics.some(n=>n.id===id&&n.interactive&&!n.disabled),id)
      const s=await inspect()
      const b=s.ui.semantics.find(n=>n.id===id&&n.interactive&&!n.disabled).bounds
      await page.mouse.click(b.x+b.width/2,b.y+b.height/2)
    }
    await menu()
    assert.equal((await inspect()).persistence.mode,'none')
    await press('begin')
    await wait(([fn])=>fn().phase==='playing'&&fn().tick>=60)
    await page.keyboard.press('Escape')
    await wait(([fn])=>fn().phase==='paused')
    const paused=(await inspect()).tick
    await press('save')
    await wait(([fn])=>fn().persistence.mode==='persistent')
    const saved=(await inspect()).persistence
    assert.equal(saved.slot,'local')
    assert(saved.tick>=paused)
    const downloading=page.waitForEvent('download')
    await press('exportRecording')
    const file=await downloading
    const before=await inspect()
    assert.equal(file.suggestedFilename(),before.game+'-'+saved.tick+'.recording.json')
    const choosing=page.waitForEvent('filechooser')
    await press('importRecording')
    await (await choosing).setFiles(await file.path())
    await wait(([fn,tick])=>fn().phase==='playing'&&fn().tick>=tick,saved.tick)
    await menu()
    const kept=(await inspect()).persistence
    assert.equal(kept.mode,'persistent')
    assert.equal(kept.tick,saved.tick)
    assert.equal(kept.generation,saved.generation)
    await press('load')
    await wait(([fn,tick])=>fn().phase==='playing'&&fn().tick>=tick,saved.tick)
    await page.keyboard.press('Escape')
    await wait(([fn])=>fn().phase==='paused')
    await press('replay')
    await wait(([fn])=>fn().phase==='replay')
    assert.deepEqual((await inspect()).errors,[])
    assert.deepEqual(errors,[])
    console.log('PASS authored page, recording round trip, reload, continue and replay at tick',kept.tick)
  }finally{
    await page.close()
    await host.close()
  }
}
