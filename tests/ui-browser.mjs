// Inspect the exported game over loopback. No development bridge, injected
// selectors for play, or DOM measurements. Pointer coordinates come from the
// engine tree captured in a separate development session.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createRequire} from 'node:module'
import {createHash} from 'node:crypto'
import {gunzipSync,brotliDecompressSync} from 'node:zlib'
import {serve,openGPU,observe} from './harness.mjs'
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const [game,file]=process.argv.slice(2)
const result=JSON.parse(fs.readFileSync(file,'utf8'))
const root=path.dirname(file)
const manifest=JSON.parse(fs.readFileSync(path.join(game,'manifest.json'),'utf8'))
const sha=bytes=>createHash('sha256').update(bytes).digest('hex')
assert.equal(manifest.build,result.build)
result.delivery={wire:manifest.wire,raw:0,gzip:0,brotli:0}
for(const entry of [manifest.entry,...Object.values(manifest.files)]){
  const file=path.resolve(game,entry.path)
  assert.ok(file.startsWith(path.resolve(game)+path.sep))
  const bytes=fs.readFileSync(file)
  assert.equal(sha(bytes),entry.sha256)
  result.delivery.raw++
  if(entry.gzipSha256){
    const gz=fs.readFileSync(file+'.gz')
    assert.equal(sha(gz),entry.gzipSha256)
    assert.ok(gunzipSync(gz).equals(bytes))
    result.delivery.gzip++
  }
  if(entry.brotli){
    const br=fs.readFileSync(file+'.br')
    assert.equal(sha(br),entry.brotli.sha256)
    assert.ok(brotliDecompressSync(br).equals(bytes))
    result.delivery.brotli++
  }
}
assert.ok(result.delivery.gzip>=3)
const depthImages={}

for(const [name,record] of Object.entries(result.images)){
  const bytes=fs.readFileSync(path.join(root,name+'.png'))
  assert.equal(record.sha256,createHash('sha256').update(bytes).digest('hex'))
  const {width,height,data}=PNG.sync.read(bytes)
  if(name==='occluded'||name==='overlay')depthImages[name]={width,height,data}
  const [tl,tr,br,bl]=record.projected.corners
  assert.ok(Math.abs((bl[1]-tl[1])-(br[1]-tr[1]))>5)
  // The two paths used the same projector and viewport. Sample two button
  // regions away from the glyphs and border, well inside the projected quad.
  const swatches=[]
  for(const u of [.1,.91]){
    const at=axis=>((tl[axis]+bl[axis])*(1-u)+(tr[axis]+br[axis])*u)*.5
    const x=Math.round(at(0)*width/960),y=Math.round(at(1)*height/600)
    const i=(x+y*width)*4, rgb=[...data.subarray(i,i+3)]
    const expected=record.stamps?[47,127,109]:[244,201,132]
    assert.ok(rgb.every((c,i)=>Math.abs(c-expected[i])<=6),JSON.stringify({name,x,y,rgb,expected}))
    swatches.push({x,y,rgb})
  }
  record.swatches=swatches
}
{
  const {overlay,occluded}=result.images
  const poseDrift=Math.max(...overlay.projected.corners.flat().map((v,i)=>Math.abs(v-occluded.projected.corners.flat()[i])))
  assert.ok(poseDrift<.001)
  assert.equal(overlay.projected.depth,'always')
  assert.equal(occluded.projected.depth,'scene')
  const {width,height,data:a}=depthImages.occluded
  const {data:b}=depthImages.overlay
  // Only count the button's known green fill to exclude any temporal change
  // in the world. A large group of these pixels must disappear behind the box.
  let ink=0,hidden=0
  for(let i=0;i<a.length;i+=4){
    if(Math.abs(b[i]-47)+Math.abs(b[i+1]-127)+Math.abs(b[i+2]-109)>6)continue
    ink++
    if(Math.abs(a[i]-b[i])+Math.abs(a[i+1]-b[i+1])+Math.abs(a[i+2]-b[i+2])>30)hidden++
  }
  assert.ok(hidden>700&&ink>hidden+700,JSON.stringify({ink,hidden}))
  result.depth={width,height,fillPixels:ink,occludedPixels:hidden,poseDrift}
}
const server=await serve(game)
let browser
try{
  browser=await openGPU()
  const page=await browser.newPage({viewport:{width:960,height:600},hasTouch:true})
  const errors=observe(page)
  await page.goto(server.url)
  await page.waitForFunction(()=>document.querySelector('#startup').hidden && document.activeElement?.id==='world')
  await page.keyboard.press('Enter')
  await page.waitForFunction(()=>document.querySelector('[data-node="claim"]')?.getAttribute('aria-pressed')==='false')
  const [x,y]=result.images.ticket.hit
  await page.touchscreen.tap(x,y)
  const stamped=count=>page.waitForFunction(n=>document.querySelector('[data-node="total"]')?.textContent===n+(n===1?' stamp':' stamps'),count)
  await stamped(1)
  const tree=await page.locator('body').ariaSnapshot()
  assert.match(tree,/button "Ticket stamped"/)
  assert.match(tree,/status/)
  await page.keyboard.press('Tab')
  await page.waitForFunction(()=>document.activeElement?.id==='composition')
  const field=page.locator('#composition')
  assert.equal(await field.getAttribute('aria-label'),'Visitor name')
  assert.equal(await field.inputValue(),'Voyager')
  // Browser text events with a multi-byte character and an actual keyboard edit.
  await page.keyboard.insertText(' éa')
  await page.waitForFunction(()=>document.querySelector('#composition').value==='Voyager éa')
  await page.keyboard.press('Backspace')
  await page.waitForFunction(()=>document.querySelector('#composition').value==='Voyager é')
  const editing=await page.locator('body').ariaSnapshot()
  assert.equal((editing.match(/textbox "Visitor name"/g)||[]).length,1)
  // Chromium's native IME path. Confirm the preedit, then leave and return
  // to the input so the value comes back from Rust, not the browser editor.
  const cdp=await page.context().newCDPSession(page)
  await cdp.send('Input.imeSetComposition',{text:'ni',selectionStart:2,selectionEnd:2})
  await page.waitForFunction(()=>document.querySelector('#composition').value.endsWith('ni'))
  await cdp.send('Input.insertText',{text:'你'})
  await cdp.detach()
  await page.keyboard.press('Shift+Tab')
  await page.waitForFunction(()=>document.activeElement?.id==='world')
  await page.keyboard.press('Tab')
  await page.waitForFunction(()=>document.activeElement?.id==='composition')
  const composed=await field.inputValue()
  assert.equal(composed,'Voyager é你')
  await page.keyboard.press('Shift+Tab')
  await page.waitForFunction(()=>document.activeElement?.id==='world')
  // Test the separate assistive activation path on the semantic mirror.
  await page.locator('[data-node="claim"]').evaluate(el=>el.click())
  await stamped(2)
  const adapter=await page.evaluate(()=>({
     tabStops:[...document.querySelectorAll('[tabindex]')].filter(n=>n.tabIndex>=0).map(n=>n.id),
     stale:[...document.querySelectorAll('#semantics > [data-node="verb"]')].length,
     hasLiveHost:typeof globalThis.__interfaceTree==='function',
     focused:document.querySelector('canvas').getAttribute('aria-activedescendant')
  }))
  assert.deepEqual(adapter,{tabStops:['world'],stale:0,hasLiveHost:false,focused:'a11y-claim'})
  assert.deepEqual(errors,[])
  result.browser={version:browser.version(),adapter,tree,editing,composed,errors,
    devices:['keyboard start','touch click on projected control','Tab to editor','insert text','Backspace','IME preedit and commit','Shift+Tab','accessibility activation']}
  // Exercise the shipped poller with an in-page virtual controller. A held
  // Accept on attach/reconnect cannot start the game until a neutral sample.
  const padPage=await browser.newPage({viewport:{width:960,height:600}})
  const padErrors=observe(padPage)
  await padPage.addInitScript(()=>{
    const gamepad={connected:true,index:0,id:'test-controller',axes:[0,0,0,0],
      buttons:Array.from({length:16},(_,i)=>({pressed:i===0,value:i===0?1:0}))}
    let polls=0
    Object.defineProperty(navigator,'getGamepads',{value:()=>{polls++;return gamepad.connected?[gamepad]:[]}})
    window.probePad=(connected,pressed)=>{
      gamepad.connected=connected
      gamepad.buttons.forEach((button,i)=>{button.pressed=i===pressed;button.value=button.pressed?1:0})
      return polls
    }
    window.padPollCount=()=>polls
  })
  await padPage.goto(server.url)
  await padPage.waitForFunction(()=>document.querySelector('#startup').hidden && window.padPollCount()>=4)
  const hold=async(button,connected=true)=>{
    const polls=await padPage.evaluate(([button,connected])=>window.probePad(connected,button),[button,connected])
    await padPage.waitForFunction(start=>window.padPollCount()>=start+3,polls)
  }
  const padFocus=async id=>padPage.waitForFunction(id=>document.querySelector('canvas').getAttribute('aria-activedescendant')==='a11y-'+id,id)
  const push=async index=>{await hold(index);await hold(-1)}
  await padFocus('begin')
  await hold(-1)
  await push(13)
  await padFocus('level')
  await push(15)
  const level=await padPage.locator('[data-node="level"]').getAttribute('aria-valuenow')
  assert.equal(level,'6')
  await push(13)
  await padFocus('reading')
  await push(0)
  const checked=await padPage.locator('[data-node="reading"]').getAttribute('aria-checked')
  assert.equal(checked,'true')
  const menu=await padPage.locator('body').ariaSnapshot()
  await push(12)
  await push(12)
  await padFocus('begin')
  await hold(-1,false)
  await hold(0,true)
  await padFocus('begin')
  await hold(-1)
  await push(0)
  await padFocus('claim')
  assert.deepEqual(padErrors,[])
  result.browser.controller={device:'virtual Gamepad API',level,checked,menu,reconnectedHeld:'begin',rearmed:'claim',errors:padErrors}
  fs.writeFileSync(file,JSON.stringify(result,null,2)+'\n')
}finally{
  await browser?.close()
  await server.close()
}
