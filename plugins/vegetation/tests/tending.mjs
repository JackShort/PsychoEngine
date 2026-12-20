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
 const client='app-'+record.build
 const output=[]
 await fixture(async page=>{
   await page.evaluate(async buttons=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(world.game.seed,0)
      for(const [tick,key] of buttons)for(const [dt,input] of [[0,{[key]:1}],[1,{}]])
        g.command(JSON.stringify({action:'input',tick:tick+dt,id:'field'+(tick+dt),input}))
   },route.buttons)
   for(const row of route.rows){
     const frame=await page.evaluate(async tick=>{
       g.advance(tick-g.tick())
       if(g.tick()!==tick)throw Error(g.status())
       const camera=JSON.parse(g.game_camera(1))
       await draw({...camera,seconds:tick/60,alpha:1,cut:true,clearGi:true,jitter:false},4)
       return {tick,camera,digest:g.digest(),state:JSON.parse(g.ledger()).play.state,frame:JSON.parse(r.report()).frame}
     },row.tick)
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
   const status=label=>page.waitForFunction(label=>document.body.innerText
      .replace(/\s+/g,' ').toLowerCase().includes(label.toLowerCase()+' field'),label,{timeout:48000})
   await see('Enter grove');await snap('menu')
   await key('Enter');await see('Open a canopy gap');await see('128/128');await snap('start')
   await tap('gap');await see('Sow the clearing');await snap('gap')
   await key('g');await see('Grove restored');await snap('recruits')
   await key('f');await status('Walker');await page.waitForTimeout(1450);await snap('walker')
   await key('v');await status('Cart');await page.waitForTimeout(760);await snap('cart')
   await key('w');await status('Gust')
   await tap('coating');await see('Wet');await snap('wet')
   await tap('coating');await see('Snow');await snap('snow')
   await key('r');await status('Felled');await snap('felled')
   await page.setViewportSize({width:390,height:742})
   await snap('narrow')
   await tap('season');await see('Autumn')
   await tap('camera');await snap('mobile')
   assert.deepEqual(errors,[]);assert.deepEqual(foreign,[])
   return {browser:browser.version(),errors,foreign,events}
 }catch(error){
   for(const page of browser.contexts().flatMap(c=>c.pages())){
     console.error((await page.locator('body').innerText()).slice(-260))
     await page.screenshot({path:resolve(folder,'failed.png')})
   }
   throw error
 }finally{await browser.close();await server.close()}
}
for(const arg of process.argv.slice(2)){
 const folder=resolve(arg),dest=resolve(folder,'game')
 await mkdir(dest,{recursive:true})
 const record=await read(resolve(folder,'station.json')),route=await read(resolve(folder,'route.json'))
 const frames=await match(record,route,dest)
 const standalone=await play(record,dest)
 await writeFile(resolve(dest,'report.json'),JSON.stringify({build:record.build,frames,standalone},null,2))
}
