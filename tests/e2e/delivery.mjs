// Exercise the installed CLI's static server and native links in a sealed collection.
import {spawn} from 'node:child_process'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {once} from 'node:events'
import {strict as check} from 'node:assert'
import path from 'node:path'
import {observe,openGPU} from '../runtime/harness.mjs'

const [, ,directory,proof='target/delivery-proof'] = process.argv
if(!directory) throw Error('Pass a collection folder followed by an optional output folder')
const root=path.resolve(directory)
const release=JSON.parse(await readFile(path.join(root,'collection.json')))
const server=spawn(process.env.ENGINE||'target/release/engine',['serve',root,'--port','0'],{stdio:['ignore','pipe','pipe']})
const closed=once(server,'close')
function endpoint(){
 return new Promise((resolve,reject)=>{
   let output=''
   const timer=setTimeout(()=>reject(Error('No server URL after 45 seconds\n'+output)),45000)
   server.once('error',e=>{clearTimeout(timer);reject(e)})
   server.once('exit',code=>{clearTimeout(timer);reject(Error(code+' '+output))})
   server.stderr.on('data',data=>{output+=data.toString()})
   // The first line says where it listens. It also holds the token, so it is not printed.
   let line=''
   server.stdout.on('data',data=>{
      if(line.includes('\n'))return
      line+=data.toString()
      if(line.includes('\n')){clearTimeout(timer);resolve(JSON.parse(line.split('\n')[0]).http+'/')}
   })
 })
}
let browser
try{
 await mkdir(proof,{recursive:true})
 const base=await endpoint()
 browser=await openGPU()
 const page=await browser.newPage({viewport:{width:1440,height:920},deviceScaleFactor:1})
 const errors=observe(page),tested=[],sockets=[]
 page.on('websocket',socket=>sockets.push(socket.url()))
 const hooks=['__surfaceSession','__inspectUI','__observeFrame','__controlNode','__watchEntities','__observePage']
 page.on('request',request=>{
   const url=new URL(request.url())
   if(url.protocol==='https:'||url.protocol==='http:'){
     if(url.origin!==new URL(base).origin)errors.push('external request '+url.origin)
   }
 })
 page.on('response',response=>{
   if(response.status()>=400)errors.push(response.status()+' '+response.url())
 })
 const response=await page.goto(base)
 check.equal(response.status(),200)
 check.match(response.headers()['content-type'],/text\/html/)
 const cards=page.locator('article')
 check.equal(await cards.count(),release.games.length)
 for(const [label,width,height]of [['desktop',1440,920],['small',375,800],['tablet',820,1024]]){
   await page.setViewportSize({width,height})
   await page.locator('img').evaluateAll(xs=>Promise.all(xs.map(x=>x.decode())))
   check(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth))
   await page.screenshot({path:path.join(proof,label+'.png'),fullPage:true})
   for(const link of await page.locator('summary').all()){
     await link.focus()
     await page.keyboard.press('Enter')
     check(await link.evaluate(node=>node.parentElement.open&&document.documentElement.scrollWidth<=innerWidth))
     await page.keyboard.press('Enter')
   }
 }
 await page.setViewportSize({width:1280,height:750})
 for(let i=0;i<release.games.length;i++){
    const {id,build}=release.games[i]
    const card=cards.nth(i)
    const title=await card.locator('h2').textContent()
    const url=base+'games/'+id+'/'
    const link=card.locator('a.scene')
    check.equal(await link.evaluate(el=>el.href),url)
    check.equal(await card.locator('h2 a').evaluate(el=>el.href),url)
    const credit=card.locator('a.credits')
    let credits
    if(await credit.count()){
       const href=await credit.evaluate(el=>el.href)
       check.equal(href,url+'app-'+build+'/credits.txt')
       const r=await fetch(href)
       check.equal(r.status,200)
       check.match(r.headers.get('content-type'),/text\/plain/)
       credits=(await r.text()).length
       check(credits>0)
    }
    if(i%2===0){
       await link.focus()
       await page.keyboard.press('Enter')
    }else await link.click()
    await page.waitForURL(url)
    await page.waitForFunction(()=>['failure','menu'].includes(document.body.dataset.phase),null,{timeout:150000})
    const inspect=()=>page.evaluate(async()=> (await import(document.querySelector('script[type=module]').src)).inspect())
    const menu=await inspect()
    check.equal(menu.phase,'menu',JSON.stringify(menu.failure))
    check.equal(menu.build,build)
    check.equal(menu.ui.backend,'wgpu')
    check.equal(menu.ui.focus,'begin')
    await page.keyboard.press('Enter')
    await page.waitForFunction(()=>document.body.dataset.phase==='playing',null,{timeout:15000})
    const deadline=Date.now()+10000
    let playing=await inspect()
    while(playing.tick<30&&Date.now()<deadline&&playing.phase==='playing'){
       await page.waitForTimeout(40)
       playing=await inspect()
    }
    check(playing.tick>=30,'No sustained simulation after launch in '+id)
    check(playing.metrics.presented.frame>menu.metrics.presented.frame)
    check(playing.metrics.presented.tick>menu.tick)
    check.equal(playing.build,build)
    check.equal(playing.phase,'playing')
    check.deepEqual([...playing.errors,...playing.audio.errors],[])
    check.deepEqual(errors,[])
    const worker=page.workers().find(w=>w.url().endsWith('/runtime.mjs'))
    check(worker)
    for(const context of [page,worker])
       check.equal(await context.evaluate(keys=>keys.some(k=>k in globalThis),hooks),false)
    check.deepEqual(sockets,[])
    tested.push({id,build,title,credits,started:playing.tick,frames:playing.metrics.frames,standalone:true})
    console.log('Started',title,build,playing.tick)
    await page.goBack({waitUntil:'load'})
    check.equal(page.url(),base)
    check.equal(await cards.count(),release.games.length)
 }
 check.deepEqual(errors,[])
 const report={browser:browser.version(),tested,errors,sockets}
 await writeFile(path.join(proof,'delivery.json'),JSON.stringify(report,null,2)+'\n')
}finally{
 await browser?.close()
 if(server.exitCode===null)server.kill()
 await closed
}
