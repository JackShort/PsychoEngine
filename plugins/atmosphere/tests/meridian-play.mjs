// Standalone player driven only by keyboard and on-screen controls.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const {serve,openGPU}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const folder=resolve(process.argv[2]),dest=resolve(folder,'standalone')
const read=async name=>JSON.parse(await readFile(resolve(folder,name+'.json')))
const record=await read('route'), model=await read('recipe')
const server=await serve(resolve(folder,record.build))
const browser=await openGPU()
await mkdir(dest,{recursive:true})
const events=[],errors=[],foreign=[]
try {
 const page=await browser.newPage({hasTouch:true,viewport:{width:1120,height:630}})
 page.on('console',x=>{if(x.type()==='error')errors.push(x.text())})
 page.on('pageerror',x=>errors.push(x.message))
 page.on('request',x=>{if(!x.url().startsWith(server.url)&&/^https?:/.test(x.url()))foreign.push(x.url())})
 const see=async label=>page.waitForFunction(text=>document.body.innerText.toLowerCase().includes(text.toLowerCase()),label,{timeout:18000})
 async function snap(name){
    await page.evaluate(()=>new Promise(done=>{let t=0;const frame=()=>++t>6?done():requestAnimationFrame(frame);frame()}))
    const text=await page.locator('body').innerText(),size=page.viewportSize()
    console.log(name,text.replaceAll('\n',' ').slice(0,156))
    const bytes=await page.screenshot({path:resolve(dest,name+'.jpg'),type:'jpeg',quality:94})
    events.push({name,text,size,sha256:createHash('sha256').update(bytes).digest('hex')})
 }
 const tap=async name=>{
   const box=model.layouts.find(v=>v.size[0]===page.viewportSize().width)
   const [x,y]=box.buttons.find(row=>row.id===name).hitPoint
   if(page.viewportSize().width<500)await page.touchscreen.tap(x,y)
   else await page.mouse.click(x,y)
 }
 const key=async key=>page.keyboard.press(key,{delay:90})
 await page.goto(server.url)
 try{
   await see('Read the wind');await snap('entry')
   await key('Enter');await see('Sunward');await snap('moving')
   await key('r');await see('Moonward')
   await tap('calm');await see('Resume');await snap('calm')
   await tap('veil');await see('Show dust');await snap('clear')
   await key('d');await see('Hide dust')
   await key('x');await see('Moonward');await snap('reversed')
   await page.setViewportSize({width:390,height:742})
   await snap('phone')
   await tap('view');await see('Arcade')
   await tap('view');await see('Crown');await snap('high')
   await tap('reverse');await see('Sunward')
   await tap('calm');await see('Resume');await tap('veil');await see('Show dust');await snap('touch')
 } catch(err){
   await snap('issue');console.error('errors',errors.slice(0,4));throw err
 }
 assert.deepEqual(foreign,[]);assert.deepEqual(errors,[])
 await writeFile(resolve(dest,'proof.json'),JSON.stringify({build:record.build,browser:browser.version(),events,errors,foreign},null,2))
} finally {await browser.close();await server.close()}
