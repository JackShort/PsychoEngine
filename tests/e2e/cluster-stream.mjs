// Exercise the published worker, stream and game-frames observer on the sealed build.
import {serve,openGPU,delay} from '../runtime/harness.mjs'
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
const out=path.resolve(process.argv[2])
const state=JSON.parse(fs.readFileSync(path.join(out,'state.json')))
const link={mbps:20,rtt:50}
const host=await serve(path.dirname(state.app),{cache:true,link})
const browser=await openGPU()
const errors=[]
try{
 // The overview at 400 px tall usually needs only a prefetch. Keep the
 // nearest wall above its authored pixel budget to exercise substitution.
 const viewport=state.battle?{width:960,height:600}:{width:640,height:400}
 const page=await browser.newPage({viewport,serviceWorkers:'block'})
 page.on('pageerror',e=>errors.push(e.message))
 page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
 await page.addInitScript(()=>{
    localStorage.setItem('game.renderer.profile','standard')
    localStorage.setItem('game.renderer.resolution','1')
    window.cuts=[]
    new PerformanceObserver(list=>{
      for(const {name,detail,startTime} of list.getEntries()){
        if(name!=='game-passes')continue
        const v=detail.visibility
        const d=v?.visuals?.refinement??v?.prototypeRefinement
        if(d?.latest)cuts.push({ms:startTime,frame:detail.frame,resident:d.resident,queue:v.requested,selected:d.latest.selected,
          substitutions:d.latest.substitutions,indices:d.latest.indices,misses:d.latest.pageMisses,invalid:d.invalidRanges,
          samples:d.feedbackSamples,failed:d.failed,peak:d.peakError,peakMiss:d.peakMissingError,bytes:detail.bytes})
      }
    }).observe({type:'mark',buffered:true})
 })
 const requests=[]
 await page.route(/\/scenery\/(models-\d+|arcade)\.mesh$/,async route=>{
   requests.push(path.basename(route.request().url()))
   if(requests.length<=2)await delay(1200)
   await route.continue()
 })
 await page.goto(host.url)
 if(state.battle){
   await page.waitForFunction(()=>document.body.dataset.phase==='menu')
   let bounds
   const deadline=performance.now()+5000
   do{
     bounds=await page.evaluate(async()=>{
       const game=await import(document.querySelector('script[type=module]').src)
       return game.inspect().ui?.semantics?.find(n=>n.id==='watch'&&n.interactive&&!n.disabled)?.bounds
     })
     if(!bounds)await delay(25)
   }while(!bounds&&performance.now()<deadline)
   assert(bounds,'No enabled observer control')
   const {x,y,width,height}=bounds
   await page.mouse.click(x+width/2,y+height/2)
   await page.waitForFunction(()=>cuts.some(c=>c.selected>0),null,{timeout:6000})
 }
 await page.waitForFunction(()=>window.cuts.length>0||document.body.dataset.phase==='failure',null,{timeout:15000})
 await page.screenshot({path:path.join(out,'worker-parent.png')})
 await page.waitForFunction(()=>window.cuts.some(c=>c.resident>0&&!c.misses)||document.body.dataset.phase==='failure',null,{timeout:12000}).catch(()=>{})
 await page.screenshot({path:path.join(out,'worker-final.png')})
 const data=await page.evaluate(()=>({cuts,phase:document.body.dataset.phase,ready:performance.getEntriesByName('first-playable')[0]?.startTime}))
 const result={...data,viewport,link,delayMs:1200,requests,errors,build:state.build,browser:browser.version(),bytes:host.transfer.bytes}
 fs.writeFileSync(path.join(out,'worker.json'),JSON.stringify(result,null,2))
 console.log(state.build,data.phase,requests.length,data.cuts.length,data.cuts.at(0),data.cuts.at(-1),errors)
 assert.equal(errors.length,0)
 assert(requests.length>0&&new Set(requests).size===requests.length)
 assert(data.cuts.some(c=>c.substitutions>0&&c.misses>0&&c.indices>0))
 assert(data.cuts.some(c=>!c.misses&&c.resident>0))
 assert(data.cuts.every(c=>!c.failed&&!c.invalid&&(!c.misses||c.selected>0)))
}finally{await browser.close();await host.close()}
