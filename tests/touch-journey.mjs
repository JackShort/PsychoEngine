// A journey export on an emulated phone in landscape with a notch: safe-area
// margins, two-finger pinch zoom, one-finger orbit, rotation to portrait and
// the message for a browser without WebGPU.
//   node tests/touch-journey.mjs --site=<journey export folder holding index.html>
import {serve,openGPU,observe,delay} from './harness.mjs'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'

const arg=name=>process.argv.find(a=>a.startsWith('--'+name+'='))?.slice(name.length+3)
const site=arg('site'),out=arg('out')||'target/touch-journey'
if(!site||!fs.existsSync(path.join(site,'index.html')))throw Error('Pass --site=<journey export folder holding index.html>')
fs.mkdirSync(out,{recursive:true})
const server=await serve(site),browser=await openGPU()
const notch={top:0,left:47,right:47,bottom:21}
const report={}
async function phone(init){
  const page=await browser.newPage({viewport:{width:844,height:390},hasTouch:true,isMobile:true,deviceScaleFactor:2})
  const cdp=await page.context().newCDPSession(page)
  // Chromium can report a notch to env(safe-area-inset-*) on request.
  try{await cdp.send('Emulation.setSafeAreaInsetsOverride',{insets:notch});report.safeArea=true}
  catch(e){report.safeArea='not emulated: '+e.message.split('\n')[0]}
  if(init)await page.addInitScript(init)
  return {page,cdp,errors:observe(page)}
}
try{
  const {page,cdp,errors}=await phone()
  const inspect=()=>page.evaluate(async()=>(await import(document.querySelector('script[type=module]').src)).inspect())
  const touch=(type,points)=>cdp.send('Input.dispatchTouchEvent',{type,touchPoints:points.map(p=>({...p,radiusX:4,radiusY:4,force:1}))})
  const shot=name=>page.screenshot({path:path.join(out,name+'.png')})
  try{
    await page.goto(server.url)
    await page.waitForFunction(()=>['menu','failure'].includes(document.body.dataset.phase),null,{timeout:16000})
    assert.equal(await page.getAttribute('body','data-phase'),'menu',await page.innerText('body'))
    await page.locator('#begin').tap()
    await page.waitForSelector('body[data-phase=playing]',{timeout:16000})
    await page.waitForSelector('#use',{timeout:8000}).catch(()=>{})
    await delay(300)
    await shot('landscape')

    if(report.safeArea===true){
      const box=async selector=>page.locator(selector).first().boundingBox()
      const goal=await box('#goal'),top=await box('.top')
      assert.ok(goal.x>=notch.left,'goal clears the left notch at '+goal.x)
      assert.ok(top.x+top.width<=844-notch.right,'top buttons clear the right notch')
      const bottom=await box('.bottom')
      if(bottom&&bottom.height)assert.ok(bottom.y+bottom.height<=390-notch.bottom,'bottom row clears the home indicator')
      report.margins={goalLeft:goal.x,topRight:844-top.x-top.width}
    }

    // Two fingers pinch together: the camera moves out by the spread ratio,
    // and the pinch neither orbits nor ends as a tap.
    const start=(await inspect()).camera
    await touch('touchStart',[{id:1,x:322,y:200}])
    await touch('touchStart',[{id:1,x:322,y:200},{id:2,x:522,y:200}])
    for(let i=1;i<=5;i++){
      await touch('touchMove',[{id:1,x:322+i*10,y:200},{id:2,x:522-i*10,y:200}])
      await delay(20)
    }
    const pinched=(await inspect()).camera
    await touch('touchEnd',[{id:2,x:472,y:200}])
    await touch('touchMove',[{id:2,x:420,y:260}])
    await touch('touchEnd',[])
    const after=await inspect()
    const expected=Math.max(3,Math.min(24,start.distance*2))
    assert.ok(Math.abs(pinched.distance-expected)<1e-6,`pinch distance ${pinched.distance}, expected ${expected}`)
    assert.equal(after.camera.yaw,start.yaw,'the finger left after a pinch does not orbit')
    assert.equal(after.fingers,0)
    // Spread apart again to zoom back in.
    await touch('touchStart',[{id:4,x:372,y:200},{id:5,x:472,y:200}])
    await touch('touchMove',[{id:4,x:272,y:200},{id:5,x:572,y:200}])
    await touch('touchEnd',[])
    const spread=(await inspect()).camera
    assert.ok(Math.abs(spread.distance-Math.max(3,pinched.distance/3))<1e-6,'spread distance '+spread.distance)
    report.pinch=[start.distance,pinched.distance,spread.distance]

    // One finger still orbits.
    await touch('touchStart',[{id:6,x:400,y:200}])
    for(let i=1;i<=4;i++)await touch('touchMove',[{id:6,x:400+i*20,y:200}])
    await touch('touchEnd',[])
    const orbit=(await inspect()).camera
    assert.ok(Math.abs(orbit.yaw-(spread.yaw-80*.007))<1e-6,'one-finger orbit '+orbit.yaw)

    await page.setViewportSize({width:390,height:844})
    await page.waitForFunction(async()=>{const s=(await import(document.querySelector('script[type=module]').src)).inspect();return s.height>s.width},null,{timeout:4000})
    const turned=await inspect()
    report.portrait=[turned.width,turned.height]
    await shot('portrait')
    assert.deepEqual(errors,[])
  }finally{await page.close()}

  const bare=await phone(()=>{delete Navigator.prototype.gpu})
  try{
    await bare.page.goto(server.url)
    await bare.page.waitForSelector('body[data-phase=failure]',{timeout:8000})
    assert.equal(await bare.page.getAttribute('body','data-reason'),'webgpu')
    assert.match(await bare.page.innerText('body'),/WebGPU required/i)
    await bare.page.screenshot({path:path.join(out,'unsupported.png')})
  }finally{await bare.page.close()}
  console.log('PASS touch journey',JSON.stringify(report))
}finally{await browser.close();await server.close()}
