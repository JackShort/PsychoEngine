// Observe only the public standalone player. For failure drills, damage
// an optional response in transit, leaving the installed game untouched.
import {serve,openGPU} from './harness.mjs'
import assert from 'node:assert/strict'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import path from 'node:path'
const [,,root,out,mode='standard']=process.argv
assert(root&&out&&['standard','compact','corrupt','missing'].includes(mode))
await mkdir(out,{recursive:true})
const manifest=JSON.parse(await readFile(path.join(root,'manifest.json')))
const opts=manifest.files['background.sky']
assert(opts&&!opts.startup)
const stats={build:manifest.build,mode,requests:[],errors:[]}
const host=await serve(root)
const browser=await openGPU()
try{
  const page=await browser.newPage({viewport:{width:1280,height:720},serviceWorkers:'block'})
  page.on('pageerror',e=>stats.errors.push(e.message))
  page.on('request',req=>{
    const url=new URL(req.url())
    if(url.pathname.endsWith('.sky'))stats.requests.push(url.pathname.split('/').at(-1))
  })
  if(mode==='corrupt'||mode==='missing'){
    const packet=await readFile(path.join(root,opts.path))
    packet[packet.length-4]^=1
    await page.route(/\/background\.sky$/,async route=>route.fulfill(
      mode==='missing'?{status:404,body:"Asset unavailable"}:{status:200,body:packet,contentType:'application/octet-stream'}))
  }
  await page.addInitScript(profile=>{
    localStorage.setItem('game.renderer.profile',profile)
    localStorage.setItem('game.renderer.resolution','1')
    window.samples=[]
    new PerformanceObserver(list=>{
      for(const {name,detail,startTime} of list.getEntries()){
        if(name==='game-passes'&&detail.sky)window.samples.push({
          t:startTime,tick:detail.tick,frame:detail.frame,sky:detail.sky,bytes:detail.bytes
        })
      }
    }).observe({type:'mark',buffered:true})
  },mode==='compact'?'compact':'standard')
  await page.goto(host.url)
  await page.waitForFunction(()=>['failure','menu','playing'].includes(document.body.dataset.phase))
  const button=await page.evaluate(async()=>{
    window.inspectGame=(await import(document.querySelector('script[type=module]').src)).inspect
    const g=inspectGame()
    if(g.failure)throw Error(g.failure)
    if(g.phase==='playing')return null
    return g.ui.semantics.find(n=>n.id==='begin'&&n.interactive&&!n.disabled)?.bounds
  })
  if(button){
    const {x,y,width,height}=button
    await page.mouse.click(x+width/2,y+height/2)
  }
  await page.waitForFunction(mode=>{
    const s=inspectGame(),bg=s.metrics.graphics?.sky?.background
    if(s.failure)return true
    if(!bg||s.phase!=='playing'||s.tick<70)return false
    if(mode==='standard')return bg.detail
    if(mode==='compact')return s.tick>155
    return s.errors.some(e=>String(e).includes('background.sky'))
  },mode,{timeout:40000})
  await page.screenshot({path:path.join(out,mode+'-play.png')})
  Object.assign(stats,await page.evaluate(()=>{
    const s=inspectGame()
    return {observations:window.samples,phase:s.phase,tick:s.tick,errors:s.errors,failure:s.failure,
      cursor:s.input.cursor,player:s.metrics.graphics.sky,firstPlayable:performance.getEntriesByName('first-playable')[0]?.startTime}
  }).then(({errors,...rest})=>({...rest,notices:errors})))
  assert(!stats.failure)
  assert.equal(stats.phase,'playing')
  assert.deepEqual(stats.errors,[])
  assert.equal(stats.player.background.width,mode==='compact'?1024:mode==='standard'?4096:2048)
  assert.equal(stats.player.background.detailBytes,mode==='standard'?33554432:0)
  assert.equal(stats.player.background.packetBytes,0)
  assert.equal(stats.requests.filter(v=>v==='background.sky').length,
    mode==='compact'?0:mode==='standard'?1:2)
  assert.equal(stats.requests[0],'world.sky')
  if(mode==='corrupt'||mode==='missing'){
    assert(stats.notices.some(v=>v.includes('background.sky')))
    assert(!stats.observations.some(o=>o.sky.background.detail))
  }else assert.deepEqual(stats.notices,[])
  if(mode==='standard')assert(stats.observations.some(o=>!o.sky.background.detail))
  stats.passed=true
  console.log(mode,stats.tick,stats.requests,stats.player.background)
}finally{
  await writeFile(path.join(out,mode+'.json'),JSON.stringify(stats,null,2))
  await browser.close()
  await host.close()
}
