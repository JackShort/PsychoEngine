// Drive the Camp example in the unmodified standalone export with a real
// mouse, touch, keyboard, IME and an in-page virtual controller. State is
// read from the engine's semantic packet and the ARIA mirror it feeds.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createRequire} from 'node:module'
import {openGPU, serve} from './harness.mjs'
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const [dist,out]=process.argv.slice(2)
const host=await serve(dist)
let browser
try {
  browser=await openGPU({args:['--mute-audio']})
  const context=await browser.newContext({viewport:{width:960,height:600},hasTouch:true})
  const page=await context.newPage()
  const errors=[]
  page.on('pageerror',e=>errors.push(e.message))
  page.on('console',msg=>{if(msg.type()==='error')errors.push(msg.text())})
  await page.addInitScript(()=>{
    const pad={connected:true,index:0,id:'test-controller',axes:[0,0,0,0],
      buttons:Array.from({length:16},()=>({pressed:false,value:0}))}
    let polls=0
    Object.defineProperty(navigator,'getGamepads',{value:()=>{polls++;return [pad]}})
    window.probePad=pressed=>{pad.buttons.forEach((b,i)=>{b.pressed=i===pressed;b.value=b.pressed?1:0});return polls}
    window.padPollCount=()=>polls
  })
  await page.goto(host.url)
  await page.evaluate(async()=>{
    const main=document.querySelector('script[type=module]').src
    window.inspectGame=(await import(main)).inspect
  })
  // Wait for a predicate over the semantic rows, failing with what was there.
  async function until(label,test,arg){
    const handle=await page.waitForFunction(([source,arg])=>{
      const game=window.inspectGame()
      if(game.failure||game.errors.length)throw Error(JSON.stringify([game.failure,game.errors]))
      if(!game.ui?.semantics||!game.metrics.presented)return false
      const rows=Object.fromEntries(game.ui.semantics.map(r=>[r.id,r]))
      const value=new Function('rows','ui','arg','return ('+source+')(rows,ui,arg)')(rows,game.ui,arg)
      return value?{value,rows,focus:game.ui.focus,build:game.build,backend:game.ui.backend,digest:game.ui.digest}:false
    },[test.toString(),arg],{timeout:10000}).catch(async e=>{
      const ui=await page.evaluate(()=>{const g=window.inspectGame();return {focus:g.ui?.focus,errors:g.errors,
        rows:g.ui?.semantics?.map(r=>[r.id,r.role,r.name].join('|'))}})
      throw Error(label+': '+e.message.slice(0,200)+' '+JSON.stringify(ui).slice(0,2400))
    })
    return handle.jsonValue()
  }
  const middle=b=>[b.x+b.width/2,b.y+b.height/2]
  const shot=async name=>{
    const file=path.join(out,name+'.png')
    await page.screenshot({path:file})
    return PNG.sync.read(fs.readFileSync(file))
  }
  const count=(png,box,match)=>{
    let n=0
    const scale=png.width/960
    for(let y=Math.floor(box.y*scale);y<Math.ceil((box.y+box.height)*scale);y++)
      for(let x=Math.floor(box.x*scale);x<Math.ceil((box.x+box.width)*scale);x++){
        const i=(x+y*png.width)*4
        if(match(png.data[i],png.data[i+1],png.data[i+2]))n++
      }
    return n
  }
  // The semantic packet can lead the presented frame, so retry the picture.
  const seen=async(name,box,match,least,label)=>{
    let n=0
    for(let i=0;i<20;i++){
      n=count(await shot(name),box,match)
      if(n>least)return n
      await page.waitForTimeout(100)
    }
    assert.fail(label+': '+n)
  }
  const press=key=>page.keyboard.press(key)
  const result={devices:[]}

  // The pack page renders with its roles, and rich text shows its colours.
  let view=await until('first frame',(rows,ui)=>ui.focus==='tab-pack'&&rows.purse&&rows['bag-0'])
  result.build=view.build
  assert.equal(view.backend,'wgpu')
  assert.equal(view.rows.pages.role,'tablist')
  assert.equal(view.rows['tab-pack'].role,'tab')
  assert.equal(view.rows['tab-pack'].selected,true)
  assert.equal(view.rows.pack.role,'tabpanel')
  assert.match(view.rows.purse.name,/^You carry coins: 30 gold and 5 things\./)
  const gold=await seen('pack',view.rows.purse.bounds,(r,g,b)=>r>200&&g>150&&g<230&&b<140,150,
    'Gold span and coin icon missing from the rendered paragraph')
  const snapshot=await page.locator('body').ariaSnapshot()
  assert.match(snapshot,/tab "Pack" \[selected\]/)
  assert.match(snapshot,/tabpanel "Pack"/)
  result.gold=gold

  // Mouse drag from the bag to the belt. The target lights while hovered.
  const [ax,ay]=middle(view.rows['bag-0'].bounds),[bx,by]=middle(view.rows['belt-1'].bounds)
  await page.mouse.move(ax,ay)
  await page.mouse.down()
  await page.mouse.move((ax+bx)/2,(ay+by)/2,{steps:4})
  await page.mouse.move(bx,by,{steps:4})
  const hover=await until('drag over belt',rows=>rows['belt-1'].dragOver===true&&rows['bag-0'].grabbed===true&&rows['belt-1'].dropEffect)
  assert.equal(hover.value,'move')
  assert.equal(await page.locator('[data-node="bag-0"]').getAttribute('aria-grabbed'),'true')
  await seen('dragging',hover.rows['belt-1'].bounds,(r,g,b)=>r>200&&g>170&&b>100&&b<170,1500,'Drop target highlight missing')
  await page.mouse.up()
  view=await until('mouse drop',rows=>rows.log?.name==='rope moved to the belt'&&rows['belt-1'].name==='rope')
  result.devices.push('mouse drag')

  // Touch drag swaps the lamp and the bread.
  const cdp=await context.newCDPSession(page)
  const touch=(type,x,y)=>cdp.send('Input.dispatchTouchEvent',{type,touchPoints:type==='touchEnd'?[]:[{x,y,id:1}]})
  const [cx,cy]=middle(view.rows['bag-1'].bounds),[dx,dy]=middle(view.rows['bag-3'].bounds)
  await touch('touchStart',cx,cy)
  for(let i=1;i<=6;i++)await touch('touchMove',cx+(dx-cx)*i/6,cy+(dy-cy)*i/6)
  await touch('touchEnd')
  view=await until('touch drop',rows=>rows['bag-1'].name==='bread'&&rows['bag-3'].name==='lamp')
  result.devices.push('touch drag')

  // Controller: D-pad into the grid, X lifts, D-pad carries, A drops.
  const hold=async button=>{
    const polls=await page.evaluate(b=>window.probePad(b),button)
    await page.waitForFunction(from=>window.padPollCount()>=from+3,polls)
  }
  const push=async button=>{await hold(button);await hold(-1)}
  await page.mouse.click(...middle(view.rows['tab-pack'].bounds))
  await until('tab focus',(rows,ui)=>ui.focus==='tab-pack')
  await hold(-1)
  await push(13)
  await until('pad into grid',(rows,ui)=>ui.focus==='bag-0')
  await push(15)
  await push(2)
  await until('pad lift',rows=>rows['bag-1'].grabbed===true)
  await push(13)
  await until('pad carry',(rows,ui)=>ui.focus==='bag-5'&&rows['bag-5'].dragOver===true)
  await push(0)
  view=await until('pad drop',rows=>rows['bag-5'].name==='bread'&&rows['bag-1'].name==='map'&&rows['bag-5'].grabbed===false)
  result.devices.push('controller carry')

  // Keyboard: Enter lifts, arrows carry to the belt, Enter drops.
  await press('Enter')
  await until('key lift',rows=>rows['bag-5'].grabbed===true)
  for(const k of ['ArrowRight','ArrowRight','ArrowRight','ArrowUp'])await press(k)
  await until('key carry',(rows,ui)=>ui.focus==='belt-0')
  await press('Enter')
  view=await until('key drop',rows=>rows['belt-0'].name==='bread'&&rows['bag-5'].name==='knife')
  result.devices.push('keyboard carry')

  // The dialog traps focus, closes on Escape and gives focus back.
  await page.mouse.click(...middle(view.rows.reset.bounds))
  view=await until('dialog',(rows,ui)=>rows.confirm?.modal===true&&ui.focus==='keep'&&!rows.reset)
  assert.equal(view.rows.confirm.role,'dialog')
  await shot('dialog')
  await press('Tab');await press('Tab')
  await until('focus trap',(rows,ui)=>ui.focus==='keep')
  await press('Escape')
  view=await until('escape',(rows,ui)=>!rows.confirm&&ui.focus==='reset')
  await press('Enter')
  await until('dialog again',rows=>rows.confirm)
  await page.mouse.click(12,12)
  view=await until('backdrop',(rows,ui)=>!rows.confirm&&ui.focus==='reset')
  result.devices.push('dialog escape and backdrop')

  // Shoulder key to the journal. The platform text entry becomes multi-line.
  await push(5)
  view=await until('shoulder tab',rows=>rows['tab-journal'].selected===true&&rows.note&&!rows['bag-0'])
  await page.mouse.click(...middle(view.rows.note.bounds))
  await until('editing',(rows,ui)=>ui.focus==='note'&&document.activeElement?.id==='composition')
  assert.equal(await page.locator('#composition').getAttribute('aria-multiline'),'true')
  await press('Control+End')
  await press('Enter')
  await page.keyboard.insertText('Second')
  await cdp.send('Input.imeSetComposition',{text:'ming',selectionStart:4,selectionEnd:4})
  await until('preedit',rows=>rows.note.selection.composing===true)
  await cdp.send('Input.insertText',{text:'明'})
  view=await until('ime commit',rows=>rows.note.value.endsWith('\nSecond明')&&!rows.note.selection.composing)
  await press('ArrowUp')
  await page.keyboard.insertText('!')
  await press('Shift+Home')
  view=await until('line edit',rows=>{
    const v=rows.note.value,s=rows.note.selection
    return v.split('\n').length===3&&v.split('\n')[1].includes('!')&&s.anchor>s.caret&&v
  })
  const entry=await page.evaluate(()=>{const t=document.querySelector('#composition');return [t.value,t.selectionStart,t.selectionEnd,t.selectionDirection]})
  assert.equal(entry[0],view.value)
  assert.equal(entry[3],'backward')
  await press('Control+a')
  await until('select all',rows=>rows.note.selection.anchor===0&&rows.note.selection.caret===rows.note.selection.length)
  await seen('journal',view.rows.note.bounds,(r,g,b)=>b>120&&b>r+60,6000,'Multi-line selection missing from the rendered editor')
  result.note=view.value
  result.devices.push('multi-line keyboard and IME')

  // Options: a select by keyboard, then one by mouse. Text size takes effect.
  const small=view.rows['tab-pack'].bounds.height
  await page.mouse.click(...middle(view.rows['tab-options'].bounds))
  await until('options',rows=>rows.size)
  await press('Tab')
  await until('select focus',(rows,ui)=>ui.focus==='size')
  await press('Enter')
  view=await until('list open',rows=>rows.size.expanded===true&&rows['size/list']&&rows['size/option0'])
  assert.equal(view.rows['size/list'].role,'listbox')
  assert.equal(await page.locator('canvas').getAttribute('aria-activedescendant'),'a11y-'+encodeURIComponent('size/option0'))
  await shot('select')
  await press('ArrowDown')
  await press('Enter')
  view=await until('larger text',(rows,ui,small)=>rows.size.valueText==='Large'&&!rows['size/list']&&rows['tab-pack'].bounds.height>small+4,small)
  await page.mouse.click(...middle(view.rows.theme.bounds))
  view=await until('theme list',rows=>rows['theme/option1'])
  await page.mouse.click(...middle(view.rows['theme/option1'].bounds))
  view=await until('theme chosen',rows=>rows.theme.valueText==='Noon'&&!rows['theme/list'])
  await seen('options',{x:0,y:0,width:60,height:60},(r,g,b)=>r>220&&g>220&&b>200,3000,'Theme did not change the rendered ground')
  result.devices.push('select by keyboard and mouse')

  assert.deepEqual(errors,[])
  console.log(JSON.stringify({...result,version:browser.version(),backend:view.backend,digest:view.digest,
    shots:['pack','dragging','dialog','journal','select','options']}))
} finally {
  await browser?.close()
  await host.close()
}
