// Exercise the actual portable UI and normal player with real clicks and keys.
// node tests/camera_follow.mjs FOUR_BANNERS_EXPORT NEW_REPORT_DIRECTORY [standard|compact]
import fs from 'node:fs'
import assert from 'node:assert/strict'
import {serve,openGPU,observe} from './harness.mjs'
const [site,out,profile='standard']=process.argv.slice(2)
assert.ok(['standard','compact'].includes(profile))
const expected=JSON.parse(fs.readFileSync(site+'/manifest.json'))
const plan={"width": 1280, "height": 750, "scale": 1, "cadence": 60, "setup": [["phase", "menu"], ["click", "choose-sun"], ["wait", 75], ["click", "begin"], ["phase", "playing"], ["tick", 30], ["click", "group-6"], ["tick", 34], ["point", 640, 375], ["tick", 38], ["press", "a"], ["tick", 40], ["press", "g"], ["tick", 42], ["press", "1"], ["tick", 44], ["press", "f"], ["tick", 46], ["press", "l"]]}
fs.mkdirSync(out)
const server=await serve(site,{gzip:false})
const browser=await openGPU({args:['--disable-background-networking','--mute-audio']})
try{
  const page=await browser.newPage({viewport:{width:plan.width,height:plan.height},deviceScaleFactor:1})
  const errors=observe(page)
  await page.addInitScript(plan=>{
    localStorage.setItem('game.renderer.profile',plan.profile)
    localStorage.setItem('game.renderer.resolution',String(plan.scale))
    localStorage.setItem('game.renderer.cadence',String(plan.cadence))
  },{...plan,profile})
  await page.goto(server.url)
  await page.waitForFunction(()=>document.body.dataset.phase==='menu'||document.body.dataset.phase==='failure',null,{timeout:25000})
  const current=()=>page.evaluate(async()=> (await import(document.querySelector('script[type=module]').src)).inspect())
  const menu=await current()
  assert.equal(menu.build,expected.build)
  assert.equal(menu.phase,'menu',menu.failure)
  assert.equal(menu.cameraArm,undefined)
  async function drive(steps){
    for(const [op,arg,y] of steps){
      const start=Date.now()
      for(;;){
        const s=await current()
        const n=s.ui?.semantics.find(v=>v.id===arg&&v.interactive&&!v.disabled)
        if(op==='click'&&n){
          const b=n.bounds
          await page.mouse.click(b.x+b.width/2,b.y+b.height/2)
        }else if(op==='point')await page.mouse.click(arg,y)
        else if(op==='press')await page.keyboard.press(arg)
        else if(op==='wait')await page.waitForTimeout(arg)
        else if(op==='phase'&&s.phase===arg||op==='tick'&&s.tick>=arg){}
        else{
          assert(Date.now()-start<12000,'timeout '+op+' '+arg+' '+s.failure)
          await page.waitForTimeout(16)
          continue
        }
        break
      }
    }
  }
  await drive(plan.setup)
  const frames=await page.evaluate(async()=>{
    const {inspect}=await import(document.querySelector('script[type=module]').src)
    const start=performance.now(),out=[]
    let last=-1
    while(performance.now()-start<24000){
      const {phase,tick,camera,cameraArm,metrics,failure}=inspect()
      if(phase!=='playing'||failure)throw Error('Game failed')
      if(cameraArm&&cameraArm.frame!==last){
        if(cameraArm.frame!==metrics.presented.frame||cameraArm.tick!==tick)throw Error('Camera frame stamp mismatch')
        if(camera.fov!==cameraArm.resolved?.fov)throw Error('Unresolved arm '+JSON.stringify(cameraArm))
        out.push({tick,cameraArm,presented:metrics.presented})
        last=cameraArm.frame
      }
      if(tick>=570)break
      await new Promise(requestAnimationFrame)
    }
    return out
  })
  const last=await current()
  await page.screenshot({path:out+'/ride.png'})
  await page.keyboard.press('v')
  await page.waitForTimeout(400)
  const overview=await current()
  const stats=last.metrics.graphics
  const rows=frames.map(r=>r.cameraArm)
  const warm=rows.filter(r=>!r.cold).map(r=>r.cpuMs).sort((a,b)=>a-b)
  const summary={profile:stats.profile,internal:stats.internal,frameMs:last.metrics.frameMs,
    build:last.build,start:frames[0]?.tick,end:frames.at(-1)?.tick,frames:frames.length,
    first:rows[0],hits:rows.filter(r=>r.hit).length,treeHits:rows.filter(r=>r.hit?.entity==='tree_9').length,
    minLength:Math.min(...rows.map(r=>r.length)),maxFov:Math.max(...rows.map(r=>r.resolved.fov)),
    fit:rows.filter(r=>r.framing.fit).length,reset:rows.filter(r=>r.reset).length,
    p50:warm[Math.floor(warm.length*.50)],p95:warm[Math.floor(warm.length*.95)],peak:warm.at(-1),
    cpuMsUnit:'worker wall time per resolve incl. JS and Wasm',errors,overview:overview.camera,manifest:expected.build}
  fs.writeFileSync(out+'/frames.json',JSON.stringify(frames,null,2))
  fs.writeFileSync(out+'/summary.json',JSON.stringify(summary,null,2))
  console.log(JSON.stringify({...summary,first:undefined}))
  assert.equal(stats.profile,profile)
  assert.deepEqual(errors,[])
  assert.deepEqual(last.errors,[])
  assert.ok(frames.length>100&&summary.end>=570&&summary.treeHits>20&&summary.maxFov>48)
  assert.ok(rows.every(v=>!v.geometryError&&!v.geometry.boundsFallback&&v.resolved.fov<=90))
  assert.ok(rows.every(v=>v.framing.fit))
  assert.equal(overview.cameraArm,undefined)
}finally{
  await browser.close()
  await server.close()
}
