// Render the same signed game from a controlled WebGPU fixture. Boot the
// public player separately and use accessible UI hit points in the window.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const {fixture,openGPU,serve}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const hash=bytes=>createHash('sha256').update(bytes).digest('hex')
const read=async path=>JSON.parse(await readFile(path))
const folder=resolve(process.argv[2])
const picture=async(page,dest,name)=>hash(await page.screenshot({path:resolve(dest,name+'.jpg'),type:'jpeg',quality:92}))
async function match(record,route,folder,compact){
 const client='app-'+record.build,width=compact?768:1104,height=width*9/16
 const result={build:record.build,width,height,compact,frames:[]}
 await mkdir(folder,{recursive:true})
 await fixture(async page=>{
   result.browser=page.context().browser().version()
   await page.evaluate(async buttons=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      for(const [tick,key] of buttons)for(const [dt,input] of [[0,{[key]:1}],[1,{}]])
        g.command(JSON.stringify({action:'input',tick:tick+dt,id:'key'+(tick+dt),input}))
   },route.actions)
   for(const row of route.rows){
     const frame=await page.evaluate(async tick=>{
       const t0=performance.now(),n=tick-g.tick()
       while(g.tick()<tick){
          const before=g.tick()
          g.advance(Math.min(16,tick-before))
          if(g.tick()<=before)throw Error(g.status())
       }
       const ms=performance.now()-t0
       const camera=JSON.parse(g.game_camera(1)),play=JSON.parse(g.ledger()).play,digest=g.digest()
       await draw({...camera,seconds:tick/60,alpha:1,cut:true,clearGi:true,jitter:false},6)
       const report=JSON.parse(r.report())
       if(digest!==g.digest())throw Error('Rendering affected play')
       const oak=Object.entries(play.poses).filter(([id,p])=>/^oak-\d+-(wood|crown|bloom)$/.test(id)&&p.visible)
       const tufts=Object.entries(play.poses).filter(([id])=>id.startsWith('tuft-'))
       const bent=tufts.filter(([id,p])=>Math.hypot(...p.rotation.slice(0,3))>1e-5).map(([id])=>id).sort()
       return {tick,camera,digest,n,ms,state:play.state,plugins:Object.keys(play.extensions||{}).sort(),
         bent,visible:oak.map(([id])=>id).sort(),tints:oak.map(([id,p])=>[id,p.tint]),
         frame:report.frame,missing:report.geometry.visuals.missingClips,submitted:report.geometry.visuals.visible,
         memory:report.memoryEstimate,device:report.device}
     },row.tick)
     assert.equal(frame.digest,row.digest)
     assert.deepEqual(frame.plugins,Object.keys(record.locks).sort())
     assert.equal(frame.missing,0)
     assert.deepEqual(frame.visible,[...row.state.display.parts].sort())
     assert.equal(frame.state.rays,row.tick)
     assert.deepEqual(frame.state.observed,row.state.observed)
     assert.equal(frame.state.errors,0)
     assert(!frame.bent.includes('tuft-30'))
     if(row.tick===248)assert(frame.bent.length&&frame.bent.every(id=>+id.split('-')[1]<10))
     if([538,575].includes(row.tick))assert(frame.bent.length&&frame.bent.every(id=>+id.split('-')[1]>=10))
     if([385,640].includes(row.tick))assert(!frame.bent.length)
     frame.image=await picture(page,folder,row.tick)
     result.frames.push(frame)
   }
   const frames=Object.fromEntries(result.frames.map(x=>[x.tick,x]))
   assert.notDeepEqual(frames[54].tints,frames[63].tints)
   assert.deepEqual(frames[46].tints,frames[80].tints)
   assert.equal(new Set([3,22,46,54,63,72].map(t=>frames[t].image)).size,6)
   result.restore=await page.evaluate(async client=>{
      const end=g.save(),digest=g.digest()
      g.seek(14)
      const age=g.digest()
      g.restore(end)
      const {Game}=await import('./'+client+'/player.js')
      const source=await (await fetch(client+'/world.json')).text()
      const code=new Uint8Array(await (await fetch(client+'/orders.psbc')).arrayBuffer())
      const second=new Game(source,code)
      second.restore(end)
      const same=second.digest()===digest&&second.save()===end
      second.advance(8);g.advance(8)
      const equal=second.digest()===g.digest()
      second.free()
      g.restore(end)
      return {age,identical:g.digest()===digest&&g.save()===end,reload:same,continuation:equal}
   },client)
   assert.equal(result.restore.age,frames[14].digest)
   assert(result.restore.identical&&result.restore.reload&&result.restore.continuation)
 },{root:record.root,client,content:client,width,height,compact})
 console.log(record.build,width,result.frames.length,'matched native and reload')
 await writeFile(resolve(folder,'route.json'),JSON.stringify(result,null,2))
}
async function play(record,folder,live){
 await mkdir(folder,{recursive:true})
 const server=await serve(record.root)
 const browser=await openGPU()
 const events=[],errors=[],foreign=[]
 try{
   const page=await browser.newPage({hasTouch:true,viewport:{width:1120,height:630}})
   page.on('console',x=>{if(x.type()==='error')errors.push(x.text())})
   page.on('pageerror',x=>errors.push(x.message))
   page.on('request',x=>{if(!x.url().startsWith(server.url)&&/^https?:/.test(x.url()))foreign.push(x.url())})
   const see=async label=>page.waitForFunction(label=>document.body.innerText.includes(label),label,{timeout:48000})
   const snap=async name=>{
     await page.evaluate(()=>new Promise(done=>{
       let i=0
       const wait=()=>++i>6?done():requestAnimationFrame(wait)
       wait()
     }))
     const text=await page.locator('body').innerText()
     const size=page.viewportSize()
     console.log(name,text.replaceAll('\n',' ').slice(0,134))
     events.push({name,size,text,sha256:await picture(page,folder,name)})
   }
   const tap=async id=>{
     const model=record.ui.find(x=>x.size[0]===page.viewportSize().width)
     const [x,y]=model.buttons.find(row=>row.id===id).hitPoint
     if(page.viewportSize().width<500)await page.touchscreen.tap(x,y)
     else await page.mouse.click(x,y)
   }
   const key=key=>page.keyboard.press(key,{delay:80})
   await page.goto(server.url)
   await see('Visit the oak');await snap('menu')
   await key('Enter');await see('Sapling');await snap('start')
   await tap('age');await see('Mature');await see('The oak');await snap('mature')
   await key('g');await see('Old');await see('The oak');await snap('old')
   await key('Space');await see('Summer');await snap('summer')
   await key('w');await see('SE');await snap('wind')
   await key('f');await see('Following the walker');await snap('walk')
   if(live){await key('v');await see('Following the wheels');await snap('drive')}
   await page.setViewportSize({width:390,height:742})
   await snap('narrow')
   // 'age' disappears once growth has completed. Start a new visit to
   // exercise the inspected mobile layout with all controls present.
   await page.reload();await see('Visit the oak')
   await key('Enter');await see('Sapling');await snap('mobile')
   await tap('season');await see('Summer');await snap('touch')
   assert.deepEqual(errors,[]);assert.deepEqual(foreign,[])
   await writeFile(resolve(folder,'play.json'),JSON.stringify({browser:browser.version(),errors,foreign,events},null,2))
 }catch(error){
   for(const page of browser.contexts().flatMap(c=>c.pages())){
     console.error((await page.locator('body').innerText()).slice(-260))
     await page.screenshot({path:resolve(folder,'failed.png')})
   }
   throw error
 }finally{await browser.close();await server.close()}
}
for(const name of process.argv.includes('--live')?['baked','live']:['baked']){
 const dir=resolve(folder,name)
 const record=await read(resolve(dir,'build.json')),route=await read(resolve(dir,'route.json'))
 record.root=resolve(dir,record.build)
 for(const compact of [false,true])
   await match(record,route,resolve(dir,compact?'compact':'standard'),compact)
 await play(record,resolve(dir,'play'),name==='live')
}
