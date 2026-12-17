// Exercise the unmodified standalone export. Use the Rust semantic packet
// for state and a screenshot comparison for the actual WebGPU selection.
import assert from 'node:assert/strict'
import path from 'node:path'
import {createRequire} from 'node:module'
import {openGPU, serve} from './harness.mjs'
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const [dist,digest]=process.argv.slice(2)
const host=await serve(dist)
let browser
try {
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:720,height:450}})
  const errors=[]
  page.on('pageerror',e=>errors.push(e.message))
  page.on('console',msg=>{if(msg.type()==='error')errors.push(msg.text())})
  await page.goto(host.url)
  await page.evaluate(async()=>{
    const main=document.querySelector('script[type=module]').src
    window.inspectGame=(await import(main)).inspect
  })
  await page.waitForFunction(()=>window.inspectGame().ui?.focus==='start'&&window.inspectGame().metrics.presented)
  async function field(value,anchor,caret,composing=false) {
    const expected={value,anchor,caret,composing}
    const result=await page.waitForFunction(want=>{
      const game=window.inspectGame()
      if(game.failure||game.errors.length)throw Error(JSON.stringify([game.failure,game.errors]))
      const field=game.ui.semantics.find(e=>e.id==='visitor')
      const node=document.activeElement
      if(node?.id!=='composition'||game.ui.focus!==field?.id||field.value!==want.value)return false
      const s=field.selection
      if(s.anchor!==want.anchor||s.caret!==want.caret||s.composing!==want.composing)return false
      if(!s.composing&&(node.value!==field.value||node.selectionStart!==Math.min(s.utf16.anchor,s.utf16.caret)
          ||node.selectionEnd!==Math.max(s.utf16.anchor,s.utf16.caret)
          ||(s.anchor>s.caret&&node.selectionDirection!=='backward')))return false
      return {field,build:game.build,digest:game.ui.digest,backend:game.ui.backend,frame:game.metrics.presented.frame}
    },expected,{timeout:10000}).catch(async e=>{
      const state=await page.evaluate(()=>{
        const {ui,errors}=window.inspectGame(),t=document.querySelector('#composition')
        return {ui,errors,platform:[t.value,t.selectionStart,t.selectionEnd,t.selectionDirection]}
      })
      throw Error(JSON.stringify({expected,state,errors,reason:e.message}))
    })
    return result.jsonValue()
  }
  const press=key=>page.keyboard.press(key)
  const type=text=>page.keyboard.insertText(text)
  await press('Tab')
  await field('Voyager',7,7)
  await press('Home')
  const home=await field('Voyager',0,0)
  const capture=async()=>PNG.sync.read(await page.screenshot({clip:home.field.bounds}))
  const before=await capture()
  await press('Shift+ArrowRight')
  await press('Shift+ArrowRight')
  const selected=await field('Voyager',0,2)
  const after=await capture()
  let changed=0
  for(let i=0;i<before.data.length;i+=4){
    if(Math.abs(before.data[i+2]-after.data[i+2])>25)changed++
  }
  assert.ok(changed>200,'Selection highlight missing from rendered field: '+changed)
  await type('é')
  await field('éyager',1,1)
  await press('Delete')
  await field('éager',1,1)
  await type('👩🏽‍🚀')
  const emoji=await field('é👩🏽‍🚀ager',2,2)
  assert.equal(emoji.field.selection.utf16.caret,8)
  await press('Backspace')
  await field('éager',1,1)
  await press('End')
  await press('Shift+ArrowLeft')
  await press('Shift+ArrowLeft')
  await field('éager',5,3)
  const cdp=await page.context().newCDPSession(page)
  await cdp.send('Input.imeSetComposition',{text:'ni',selectionStart:2,selectionEnd:2})
  const preedit=await field('éager',5,3,true)
  await cdp.send('Input.insertText',{text:'你'})
  await cdp.detach()
  const committed=await field('éag你',4,4)
  await press('Control+a')
  await field('éag你',0,4)
  await type('cafe\u0301!')
  await field('cafe\u0301!',5,5)
  await press('ArrowLeft')
  await press('Backspace')
  await field('caf!',3,3)
  await press('Enter')
  await page.waitForFunction(()=>window.inspectGame().ui.semantics.some(s=>s.id==='result'&&s.name==='caf!'))
  await press('Tab')
  await page.waitForFunction(()=>window.inspectGame().ui.focus==='start'&&document.activeElement?.id==='world')
  await press('Shift+Tab')
  const final=await field('caf!',3,3)
  assert.equal(final.digest,digest)
  assert.equal(final.backend,'wgpu')
  assert.equal((await page.locator('body').ariaSnapshot()).match(/textbox "Visitor name"/g)?.length,1)
  assert.deepEqual(errors,[])
  console.log(JSON.stringify({build:final.build,version:browser.version(),backend:final.backend,
    digest:final.digest,changedBluePixels:changed,grapheme:emoji.field.selection,
    frames:[home.frame,selected.frame,preedit.frame,committed.frame,final.frame],value:final.field.value}))
} finally {
  await browser?.close()
  await host.close()
}
