// First compare the sealed simulation with its native route, then boot the
// unmodified standalone player and use the same controls as a person.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const {fixture,openGPU,serve}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const hash=bytes=>createHash('sha256').update(bytes).digest('hex')
const read=async path=>JSON.parse(await readFile(path))
async function match(record,route,folder){
 const core=record.mode==='core'
 const client='app-'+record.build
 const output=[]
 await fixture(async page=>{
   await page.evaluate(async buttons=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(world.game.seed,0)
      for(const [tick,key] of buttons)for(const [dt,input] of [[0,{[key]:1}],[1,{}]])
        g.command(JSON.stringify({action:'input',tick:tick+dt,id:'flight'+(tick+dt),input}))
   },route.buttons)
   for(const row of route.rows){
     const frame=await page.evaluate(async tick=>{
       g.advance(tick-g.tick())
       if(g.tick()!==tick)throw Error(g.status())
       const camera=JSON.parse(g.game_camera(1))
       await draw({...camera,seconds:tick/60,alpha:1,cut:true,clearGi:true,jitter:false},4)
       const ledger=JSON.parse(g.ledger()).play,report=JSON.parse(r.report())
       return {tick,camera,digest:g.digest(),state:ledger.state,frame:report.frame,
         guest:Object.keys(ledger.extensions||{}),packages:report.extensions?.packages?.length||0,
         providers:Object.keys(report.providers||{})}
     },row.tick)
     if(core){
       assert.equal(frame.packages,0);assert.deepEqual(frame.guest,[]);assert.deepEqual(frame.providers,[])
     }else assert(frame.guest.includes('atmosphere')&&frame.packages===1)
     assert.equal(frame.digest,row.digest)
     assert.deepEqual(frame.state,row.state)
     frame.image=hash(await page.screenshot({path:resolve(folder,'frame-'+row.tick+'.png')}))
     output.push(frame)
   }
 },{root:record.root,client,content:client,width:960,height:540})
 return output
}
async function play(record,folder){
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
     await page.evaluate(()=>new Promise(done=>{let i=0;const wait=()=>++i>8?done():requestAnimationFrame(wait);wait()}))
     const text=await page.locator('body').innerText()
     const size=page.viewportSize()
     console.log(record.place,name,text.replaceAll('\n',' ').slice(0,134))
     const png=await page.screenshot({path:resolve(folder,name+'.png')})
     events.push({name,size,text,sha256:hash(png)})
   }
   const tap=async id=>{
     const model=record.ui.find(x=>x.size[0]===page.viewportSize().width)
     const [x,y]=model.buttons.find(row=>row.id===id).hitPoint
     if(page.viewportSize().width<500)await page.touchscreen.tap(x,y)
     else await page.mouse.click(x,y)
   }
   const key=key=>page.keyboard.press(key,{delay:80})
   await page.goto(server.url)
   await see('Start watch');await snap('menu')
   await key('Enter');await see('Take an outdoor reading');await snap('start')
   await key('a');await see('Walking to gauge');await snap('crossing')
   await see('Record the gauge')
   await snap('gauge');await tap('read');await see('Sample ready');await snap('sample')
   const expected=record.place==='mountain'?'SNOW':'RAIN'
   assert.match(events.at(-1).text,new RegExp('%\\s+'+expected+'\\b'))
   await key('d');await see('Returning to shelter');await snap('return')
   await see('Filed');await snap('console')
   if(record.mode==='core'){
     const text=events.at(-1).text.replace(/\s+/g,' ')
     assert(text.includes('Filed '+Math.round(100*record.rate)+'% outside / 0% inside'),text)
     assert(text.includes('N/A CORE WIND'),text)
     assert(!events.some(x=>/NaN|Infinity/.test(x.text)))
   }else assert.match(events.at(-1).text,/Filed\s+([5-9]\d|100)% outside \/ 0% inside/)
   assert.match(events.at(-1).text,new RegExp('0%\\s+'+expected+'\\b'))
   await key('c');await see('Open')
   await page.setViewportSize({width:390,height:742})
   await snap('narrow')
   await tap('fly');await see('Flight')
   await tap('shade');await see('Dimmed');await snap('mobile-flight')
   assert.deepEqual(errors,[]);assert.deepEqual(foreign,[])
   return {browser:browser.version(),errors,foreign,events}
 }finally{await browser.close();await server.close()}
}
for(const arg of process.argv.slice(2)){
 const folder=resolve(arg),dest=resolve(folder,'game')
 await mkdir(dest,{recursive:true})
 const record=await read(resolve(folder,'station.json')),route=await read(resolve(folder,'route.json'))
 const frames=await match(record,route,dest)
 let early=[]
 if(record.place==='harbour'&&record.mode!=='core')early=await match(record,await read(resolve(folder,'early.json')),dest)
 const standalone=await play(record,dest)
 await writeFile(resolve(dest,'report.json'),JSON.stringify({build:record.build,frames,early,standalone},null,2))
}
