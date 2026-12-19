// Play a portable export on an emulated phone with touch alone. Portable
// games draw their own touch buttons when the interface model reports touch.
// Hold two of them and drag a third finger across the open view at the same
// time: the held fingers must not turn the camera, and the free one must.
// Then rotate the phone. Use an export whose interface has Hold buttons for
// `fire` and `moveY`, such as Periastron:
//   node tests/touch-portable.mjs --site=<export folder holding index.html>
import {serve,openGPU,observe,delay} from './harness.mjs'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'

const arg=name=>process.argv.find(a=>a.startsWith('--'+name+'='))?.slice(name.length+3)
const site=arg('site'),out=arg('out')||'target/touch-portable'
if(!site||!fs.existsSync(path.join(site,'index.html')))throw Error('Pass --site=<export folder holding index.html>')
fs.mkdirSync(out,{recursive:true})
const server=await serve(site),browser=await openGPU()
const page=await browser.newPage({viewport:{width:844,height:390},hasTouch:true,isMobile:true,deviceScaleFactor:2})
const errors=observe(page)
const cdp=await page.context().newCDPSession(page)
const inspect=()=>page.evaluate(async()=>(await import(document.querySelector('script[type=module]').src)).inspect())
async function wait(rule,what,seconds=30){
  const deadline=Date.now()+seconds*1000
  let s
  do{
    s=await inspect()
    if(s.failure||s.errors.length)throw Error(what+': '+JSON.stringify([s.failure,s.errors]))
    if(rule(s))return s
    await delay(40)
  }while(Date.now()<deadline)
  throw Error('expected '+what+' at '+s.phase+' tick '+s.tick)
}
// Fingers are {id,x,y}. Each call sends the complete set still touching.
const touch=(type,points)=>cdp.send('Input.dispatchTouchEvent',{type,touchPoints:points.map(p=>({...p,radiusX:4,radiusY:4,force:1}))})
const shot=name=>page.screenshot({path:path.join(out,name+'.png')})
const report={}
try{
  await page.goto(server.url,{waitUntil:'load'})
  const menu=await wait(s=>s.phase==='menu'&&s.ui?.semantics?.some(n=>n.id==='begin'&&n.interactive),'menu')
  const begin=menu.ui.semantics.find(n=>n.id==='begin').bounds
  await page.touchscreen.tap(begin.x+begin.width/2,begin.y+begin.height/2)
  const node=(s,id)=>s.ui.semantics.find(n=>n.id===id&&n.interactive&&!n.disabled)
  const playing=await wait(s=>s.phase==='playing'&&node(s,'fire')&&node(s,'moveY'),'touch buttons during play',12)
  const at=id=>{const b=node(playing,id).bounds;return {x:b.x+b.width/2,y:b.y+b.height/2}}
  await shot('landscape-controls')

  // Two fingers hold the game's own buttons and wiggle on them.
  const fire={id:1,...at('fire')},fly={id:2,...at('moveY')}
  await touch('touchStart',[fire])
  await touch('touchStart',[fire,fly])
  const t0=(await wait(s=>s.input.levels.fire===1&&s.input.levels.moveY===1,'two held buttons',4)).tick
  for(let i=0;i<6;i++){
    await touch('touchMove',[{...fire,x:fire.x+(i%2?-6:6)},{...fly,y:fly.y+(i%2?5:-5)}])
    await delay(40)
  }
  await touch('touchMove',[fire,fly])
  const steady=await wait(s=>s.tick>t0+4,'ticks while holding',4)
  const drift=steady.input.trace.filter(t=>t.tick>t0&&(t.levels.lookX||t.levels.lookY))
  assert.deepEqual(drift,[],'fingers on buttons do not look')
  assert.deepEqual(steady.input.fingers,[{control:true},{control:true}])

  // A third finger drags across the open view while both stay held.
  const look={id:3,x:422,y:150}
  await touch('touchStart',[fire,fly,look])
  for(let i=1;i<=8;i++){
    await touch('touchMove',[fire,fly,{...look,x:look.x+i*14}])
    await delay(30)
  }
  const traced=await wait(s=>s.input.trace.some(t=>t.levels.lookX>0&&t.levels.fire===1&&t.levels.moveY===1),'look while holding two buttons',4)
  report.together=traced.input.trace.find(t=>t.levels.lookX>0&&t.levels.fire===1).levels
  await shot('three-fingers')
  await touch('touchEnd',[fire,fly])
  await touch('touchEnd',[fly])
  await touch('touchEnd',[])
  const released=await wait(s=>!s.input.levels.moveY&&!s.input.levels.fire,'release',4)
  assert.deepEqual(released.input.fingers,[])

  // Rotate to portrait. The renderer receives the new size.
  const before=(await inspect()).metrics.graphics
  await page.setViewportSize({width:390,height:844})
  const turned=await wait(s=>{
    const g=s.metrics.graphics?.internal
    return Array.isArray(g)?g[1]>g[0]:g&&g.height>g.width
  },'portrait render size',8)
  report.internal=[before?.internal,turned.metrics.graphics.internal]
  const portrait=await wait(s=>{const b=node(s,'fire')?.bounds;return b&&b.x+b.width<=390&&b.y+b.height<=844},'buttons inside the portrait view',4)
  report.firePortrait=node(portrait,'fire').bounds
  await shot('portrait-controls')

  const last=await inspect()
  assert.deepEqual([...errors,...last.errors],[])
  fs.writeFileSync(path.join(out,'touch-portable.json'),JSON.stringify({build:last.build,game:last.game,...report},null,2))
  // Without WebGPU the page explains why instead of stopping blank.
  const bare=await browser.newPage({viewport:{width:390,height:844},hasTouch:true,isMobile:true})
  await bare.addInitScript(()=>{delete Navigator.prototype.gpu})
  await bare.goto(server.url)
  await bare.waitForSelector('body[data-phase=failure]',{timeout:8000})
  assert.equal(await bare.getAttribute('body','data-reason'),'webgpu')
  assert.match(await bare.innerText('#startup'),/WebGPU required[\s\S]*Chrome/)
  await bare.screenshot({path:path.join(out,'unsupported.png')})
  await bare.close()
  console.log('PASS touch portable',last.game,JSON.stringify(report))
}catch(e){
  await shot('error').catch(()=>{})
  throw e
}finally{await browser.close();await server.close()}
