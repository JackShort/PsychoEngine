// Run with ./scripts/with-env node landing/bunker/engine/check.mjs
const {chromium}=await import(process.env.NODE_LIB+'/playwright/index.mjs')
import assert from 'node:assert/strict'
const {PNG}=await import(process.env.NODE_LIB+'/pngjs/lib/png.js')

const browser=await chromium.launch({executablePath:process.env.CHROMIUM,headless:true,args:['--enable-unsafe-webgpu']})
try{
 const page=await browser.newPage({viewport:{width:1024,height:576}})
 const errors=[]
 page.on('pageerror',error=>errors.push(error.message))
 page.on('console',m=>{if(m.type()==='error'||m.text().includes('Keeping the still'))errors.push(m.text())})
 page.on('response',r=>{if(r.status()>=400)console.log(r.status(),r.url())})
 await page.addInitScript(()=>{
   const samples=window.loaderSamples=[]
   function sample(){
     const layer=document.querySelector('output')
     if(layer?.hidden)return
     const line=layer?.querySelector('.line')
     if(line){
       const value=parseFloat(getComputedStyle(line).getPropertyValue('--progress'))||12
       if(samples.at(-1)!==value)samples.push(value)
     }
     requestAnimationFrame(sample)
   }
   requestAnimationFrame(sample)
 })
 await page.goto(process.env.BUNKER_URL||'http://127.0.0.1:4184/',{waitUntil:'domcontentloaded'})
 assert.equal(await page.locator('output').getAttribute('aria-label'),'Loading your bunker')
 assert.equal(await page.locator('output canvas').count(),2)
 assert.equal(await page.locator('output').evaluate(el=>getComputedStyle(el).backgroundColor),'rgb(0, 0, 0)')
 assert.ok(await page.locator('.line').evaluate(c=>{
   const data=c.getContext('2d').getImageData(0,0,c.width,c.height).data
   let visible=0
   for(let i=0;i<data.length;i+=4)if(data[i+3]>64){
     if(Math.min(data[i],data[i+1],data[i+2])<250)return false
     visible++
   }
   return visible>1000
 }),'Expected a white progress stroke')
 await page.waitForFunction(()=>window.loaderSamples.length>0)
 const lettering=()=>page.locator('.mark').evaluate(c=>c.toDataURL())
 const initial=await lettering()
 await page.screenshot({path:'target/bunker/Loading.png'})
 await page.waitForFunction(()=>window.loaderSamples.at(-1)===100)
 await page.waitForTimeout(220)
 await page.screenshot({path:'target/bunker/Loading-written.png'})
 await page.waitForFunction(()=>document.querySelector('#room').dataset.phase==='ready',{},{timeout:60000})
 const bar=await page.evaluate(()=>window.loaderSamples)
 assert.equal(await lettering(),initial,'The loading text should remain still')
 assert.ok(bar.length>1&&bar.every((value,i)=>!i||bar[i-1]<value),'Expected forward progress')
 const status=await page.locator('output').isVisible()?await page.locator('output').innerText():'ready'
 console.log('State',status,errors.slice(0,2))
 assert.equal(await page.locator('main > canvas').getAttribute('data-phase'),'ready')
 assert.equal(await page.locator('#room').getAttribute('data-renderer'),'psychoengine')
 const icons=await page.locator('link[rel="icon"],link[rel="apple-touch-icon"]').evaluateAll(links=>links.map(l=>l.href))
 assert.equal(icons.length,6)
 for(const url of icons){
   assert.ok(url.startsWith(page.url()))
   const response=await page.request.get(url)
   assert.ok(response.ok()&&response.headers()['content-type'].startsWith('image/'),url)
 }
 const travel=await page.evaluate(()=>(document.documentElement.scrollHeight-innerHeight)/innerHeight)
 assert.ok(Math.abs(travel-1.2)<.01)
 assert.equal(await page.locator('button,nav').count(),0)
 assert.equal(await page.locator('a').count(),2)
 const social=page.getByRole('link',{name:'@jackodashs'})
 assert.equal(await social.getAttribute('href'),'https://x.com/jackodashs')
 assert.equal(await social.getAttribute('target'),'_blank')
 await social.click({trial:true})
 await page.mouse.move(0,0)
 const repo=page.locator('a.repo')
 assert.ok(await repo.isHidden())
 assert.equal(await page.locator('small').innerText(),'© 2026 John Osman-Short')
 const scene=s=>page.waitForFunction(state=>document.body.dataset.scene===state,s,{timeout:16000})
 const seek=async p=>{
   const old=await page.evaluate(p=>{
     scrollTo(0,Math.round(p*(document.documentElement.scrollHeight-innerHeight)))
     return +document.querySelector('#room').dataset.frame
   },p)
   if(p<1){
     await scene('room')
     if(Number.isFinite(old))await page.waitForFunction(n=>+document.querySelector('#room').dataset.frame>=n+4,old)
   }
 }
 const snap=async name=>PNG.sync.read(await page.screenshot({path:'target/bunker/pe-'+name+'.png'}))
 assert.equal(await page.evaluate(()=>scrollY),0)
 for(const [name,progress] of [['start',0],['mid',.5],['end',.996],['return',0]]){
   await seek(progress)
   const {data,width}=await snap(name)
   const [x,y]=({start:[295,466],mid:[614,519],end:[621,409],return:[295,466]})[name]
   let peak=0
   for(let j=y-10;j<=y+10;j++)for(let i=x-10;i<=x+10;i++){
     const k=4*(j*width+i)
     peak=Math.max(peak,data[k]+data[k+1])
   }
   assert.ok(peak>320,'Ember missing at '+name+' ('+peak+')')
 }
 // A single scroll to the end starts the shot. Reversing cancels it.
 await seek(1)
 await scene('blast')
 await page.waitForFunction(()=>Number(document.querySelector('#room').dataset.flashTick)>=4,null,{timeout:4000})
 await snap('ignition')
 await scene('playing')
 const until=t=>page.waitForFunction(t=>document.querySelector('video').currentTime>=t,t)
 await until(.8)
 await seek(.5)
 assert.ok(await page.evaluate(()=>document.querySelector('video').paused))
 assert.ok(await repo.isHidden())
 await seek(1)
 await scene('playing')
 await until(.48)
 await snap('frozen')
 await until(2.83)
 await snap('doors')
 await until(5.8)
 await snap('pullback')
 await until(8.57)
 const before=await snap('before-fire')
 await scene('lighting')
 assert.ok(await page.evaluate(()=>document.querySelector('video').ended))
 await page.waitForSelector('#burn:visible',{timeout:3500})
 const after=await snap('after-fire')
 // Compare the lower word before it ignites, excluding the new GitHub link.
 let diff=0,n=0
 for(let y=Math.ceil(before.height*.55);y<before.height*.86;y++)for(let x=0;x<before.width;x++){
   const k=4*(y*before.width+x)+1
   if(before.data[k]>38){
     diff+=Math.abs(before.data[k]-after.data[k])
     n++
   }
 }
 assert.ok(n>10000&&diff/n<2,'Title brightness jump before the first spark')
 const measure=({data,width,height})=>{
   const counts=Array(12).fill(0)
   for(let y=0;y<height;y++)for(let x=0;x<width;x++){
     const k=(y*width+x)*4
     if(data[k]>150&&data[k]-data[k+2]>80)counts[Math.floor(x*6/width)+(y>=height/2?6:0)]++
   }
   return counts
 }
 await page.waitForTimeout(850)
 const partly=measure(await snap('bursts'))
 assert.ok(partly[0]>300&&partly[11]<100,'Unexpected ignition order')
 const drawing=repo.locator('.drawing')
 const heat=async name=>{
   const {data}=PNG.sync.read(await drawing.screenshot({path:'target/bunker/link-'+name+'.png'}))
   let hot=0
   for(let k=0;k<data.length;k+=4)if(data[k]>125&&data[k]-data[k+2]>70)hot++
   return hot
 }
 assert.ok(await heat('catch')>30,'No fire on the repository link')
 await page.waitForTimeout(370)
 assert.ok(await heat('spread')>80,'Ignition failed to spread across the link')
 await scene('title')
 const lit=measure(await snap('lit'))
 assert.ok(lit.every(n=>n>200),'A letter is late')
 await page.waitForTimeout(250)
 const title=await snap('title')
 assert.equal(await page.getByRole('link',{name:'View on GitHub'}).getAttribute('href'),'https://github.com/JackShort/PsychoEngine')
 assert.ok(await drawing.isVisible())
 const bounds=await repo.boundingBox(),ink=await drawing.boundingBox()
 assert.ok(Math.abs(ink.width*900/1020/bounds.width-.75)<.01&&bounds.height>=44)
 assert.equal(await heat('settled'),0,'Link flames did not die down')
 const inkLevel=async()=>{
   const {data}=PNG.sync.read(await drawing.screenshot())
   let brightness=0
   for(let k=1;k<data.length;k+=4)brightness+=data[k]
   return brightness
 }
 const idle=await inkLevel()
 // Sample the animated uniform throughout pointer entry and exit. Comparing
 // just the endpoints would also pass for an instantaneous switch.
 await drawing.evaluate(el=>{
   const gl=el.getContext('webgl2')
   const program=gl.getParameter(gl.CURRENT_PROGRAM)
   const focus=gl.getUniformLocation(program,'focus')
   window.levels=[]
   const track=()=>{
     if(!window.levels)return
     const value=gl.getUniform(program,focus)
     if(window.levels.at(-1)!==value)window.levels.push(value)
     requestAnimationFrame(track)
   }
   track()
 })
 await repo.hover()
 await page.waitForTimeout(450)
 assert.ok(await heat('hover')>80,'Hover did not reignite the link')
 await page.waitForTimeout(3000)
 assert.ok(await heat('hover-held')>80,'Flames went out while the pointer was still on the link')
 assert.ok(idle>0&&await inkLevel()>idle*1.2,'Scratch link should brighten on hover')
 await repo.click({trial:true})
 await page.mouse.move(0,0)
 await page.waitForTimeout(500)
 assert.equal(await heat('hover-exit'),0,'Flames stayed lit after pointer exit')
 const levels=await page.evaluate(()=>{
   const values=window.levels
   delete window.levels
   return values
 })
 const peak=levels.indexOf(1)
 assert.ok(peak>1&&levels.length>peak+2&&levels.at(-1)===0,'Expected intermediate hover brightness in both directions')
 await repo.hover()
 await page.waitForTimeout(450)
 assert.ok(await heat('reentry')>80,'Pointer re-entry did not reignite the link')
 await page.mouse.move(0,0)
 await page.waitForTimeout(2150)
 await social.focus()
 await page.keyboard.press('Shift+Tab')
 await page.waitForTimeout(450)
 assert.ok(await repo.evaluate(el=>el.matches(':focus-visible')))
 assert.ok(await heat('keyboard')>80,'Keyboard focus did not reignite the link')
 await page.waitForTimeout(2300)
 assert.ok(await heat('keyboard-held')>80,'Flames went out while the link had keyboard focus')
 await page.keyboard.press('Tab')
 await page.waitForTimeout(500)
 assert.equal(await heat('keyboard-exit'),0,'Flames stayed lit after focus moved away')
 console.log('Fire by region',measure(title))
 assert.ok(measure(title).every(n=>n>200),'One region failed to light')
 await page.waitForTimeout(400)
 const later=PNG.sync.read(await page.screenshot())
 assert.notDeepEqual(measure(title),measure(later),'Missing idle flicker')
 await seek(0)
 assert.ok(await repo.isHidden())
 assert.ok(await page.locator('#burn').isHidden())
 await page.reload()
 const ready=()=>page.waitForFunction(()=>document.querySelector('#room').dataset.phase==='ready',{},{timeout:60000})
 await ready()
 await page.waitForSelector('#burn:visible')
 assert.equal(await page.evaluate(()=>document.body.dataset.scene),'title')
 assert.ok(await page.evaluate(()=>Math.abs(scrollY+innerHeight-document.documentElement.scrollHeight)<=1))
 assert.ok(measure(await snap('returning')).every(n=>n>200),'Returning title is unlit')
 await seek(0)
 await page.setViewportSize({width:390,height:844})
 await page.waitForTimeout(250)
 await snap('portrait')
 const {width,height}=await page.locator('main > canvas').boundingBox()
 assert.ok(Math.abs(width/height-16/9)<.01)
 assert.equal(width,390)
 // Reproduce the narrow desktop pane. The opening and turn must share
 // one rectangle, with no strip of the previous scene above or below.
 await page.setViewportSize({width:896,height:1000})
 await seek(1)
 await scene('playing')
 await until(2.03)
 const room=await page.locator('#room').boundingBox()
 const shot=await page.locator('#flight').boundingBox()
 assert.deepEqual(room,shot)
 assert.equal(shot.width,896)
 assert.equal(await page.locator('#room').evaluate(el=>getComputedStyle(el).opacity),'0')
 const portrait=await snap('portrait-turn')
 for(const y of [shot.y-24,shot.y+shot.height+24]){
   const start=4*portrait.width*Math.round(y)
   for(let i=start;i<start+4*portrait.width;i+=4){
     assert.ok(portrait.data[i]+portrait.data[i+1]+portrait.data[i+2]<5,'Room leaking around the shot')
   }
 }
 await seek(0)
 await page.setViewportSize({width:390,height:844})
 await page.reload()
 await ready()
 await page.waitForSelector('#burn:visible')
 await page.waitForSelector('.drawing:visible')
 await page.waitForTimeout(2600)
 await snap('mobile-fire')
 await page.emulateMedia({reducedMotion:'reduce'})
 await page.waitForSelector('#burn',{state:'hidden'})
 await seek(.4)
 await seek(1)
 await scene('title')
 await repo.hover()
 assert.ok(await drawing.isHidden(),'Reduced motion should keep the link static')
 await snap('mobile-title')
 await page.addInitScript(()=>Object.defineProperty(navigator,'gpu',{value:undefined}))
 await page.reload()
 await ready()
 assert.equal(await page.locator('#room').getAttribute('data-renderer'),'stills')
 assert.equal(await page.evaluate(()=>document.body.dataset.scene),'title')
 await seek(.5)
 await page.waitForFunction(()=>document.querySelector('#still').src.endsWith('room-15.webp')&&document.querySelector('#still').naturalWidth>0)
 await page.emulateMedia({reducedMotion:'no-preference'})
 await seek(1)
 await scene('playing')
 await seek(0)
 // A disabled storage API should leave visitors at the entrance.
 await page.addInitScript(()=>Object.defineProperty(window,'localStorage',{
   get(){throw new DOMException('Storage blocked','SecurityError')}
 }))
 await page.reload()
 await ready()
 assert.equal(await page.evaluate(()=>scrollY),0)
 assert.equal(await page.evaluate(()=>document.body.dataset.scene),'room')
 assert.deepEqual(errors,[])
 console.log('Fuse scrubbing, automatic playback, cancellation and restart, returning visits, mobile, reduced motion and fallback passed.')
}finally{await browser.close()}
