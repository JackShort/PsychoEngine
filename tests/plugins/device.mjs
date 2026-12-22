// Drive ordinary keyboard, mouse and touchscreen input at the engine's
// reported logical bounds. No private worker, gameplay or test APIs.
import {serve,openGPU,observe} from '../runtime/harness.mjs'
import {mkdir,writeFile,readFile} from 'node:fs/promises'
import {strict as check} from 'node:assert'
import path from 'node:path'
import {createHash} from 'node:crypto'
export async function exercise(run){
 const {W=1280,H=750,REPORT,FRAMES=REPORT+'-device',TOUCH}=process.env
 const report=JSON.parse(await readFile(path.join(REPORT,'author.json')))
 const server=await serve(report.export),browser=await openGPU()
 const page=await browser.newPage({viewport:{width:+W,height:+H},deviceScaleFactor:1,hasTouch:!!TOUCH})
 const errors=observe(page),actions=[],captures={}
 page.on('response',r=>{if(r.status()>=400)errors.push(r.status()+' '+r.url())})
 await mkdir(FRAMES,{recursive:true})
 const inspect=()=>page.evaluate(async()=> (await import(document.querySelector('script[type=module]').src)).inspect())
 async function capture(label){
    const file=path.join(FRAMES,label)
    const before=await inspect()
    const bytes=await page.screenshot({path:file+'.png',timeout:12000})
    const state=await inspect()
    const payload=JSON.stringify(state,null,2)
    const sha=data=>createHash('sha256').update(data).digest('hex')
    captures[label]={sha256:sha(bytes),stateSha256:sha(payload),build:state.build,
        phase:[before.phase,state.phase],ticks:[before.tick,state.tick],
        frames:[before.metrics.presented?.frame,state.metrics.presented?.frame]}
    await writeFile(file+'.json',payload)
    console.log(label,state.phase,state.tick,state.ui.focus,state.hud?.receipt?.id)
    return state
 }
 async function wait(rule,description='expected state',seconds=12){
   const deadline=Date.now()+seconds*1000
   let current
   do{
     current=await inspect()
     if(current.failure||current.errors.length||current.audio?.errors.length)
       throw Error(JSON.stringify([current.failure,current.errors,current.audio?.errors]))
     if(rule(current))return current
     await page.waitForTimeout(26)
   }while(Date.now()<deadline)
   throw Error(description+' at '+current.phase+' tick '+current.tick+' focus '+current.ui.focus+' '+JSON.stringify(current.hud?.receipt))
 }
 let firstPlay=true
 async function phase(name){
   const s=await wait(s=>s.phase===name,'expected '+name,30)
   if(process.env.CURSOR_MODE&&((name==='playing'&&firstPlay)||['paused','menu','result'].includes(name))){
     const expected=name==='playing'?process.env.CURSOR_MODE:'visible'
     if(name==='playing')firstPlay=false
     const checkState=await wait(s=>s.input.cursor.actual===expected&&!s.input.cursor.pending,'cursor '+expected)
     const browser=await page.evaluate(()=>{
       const surface=document.querySelector('#world')
       return {locked:document.pointerLockElement===surface,hidden:getComputedStyle(surface).cursor==='none'}
     })
     check.deepEqual(browser,{locked:expected==='captured',hidden:expected!=='visible'})
     actions.push({action:'cursor',phase:name,tick:checkState.tick,expected,browser,observed:checkState.input.cursor})
     console.log('cursor',name,expected)
   }
   return s
 }
 const tick=n=>wait(s=>s.tick>=n,'tick '+n,30)
 async function event(action,data,fn){
    const s=await inspect()
    actions.push({action,data,tick:s.tick,frame:s.metrics.frames,phase:s.phase})
    await fn()
 }
 async function pointer(x,y){await event('pointer',{x,y},()=>TOUCH?page.touchscreen.tap(x,y):page.mouse.click(x,y))}
 async function click(id){
   const s=await wait(s=>s.ui?.semantics.some(n=>n.id===id&&n.interactive&&!n.disabled),'missing '+id)
   const n=s.ui.semantics.find(t=>t.id===id)
   const {x,y,width,height}=n.bounds
   check(width>0&&height>0,'Empty target '+id)
   actions.push({node:id,bounds:n.bounds})
   await pointer(x+width/2,y+height/2)
 }
 const key=name=>event('key',name,()=>page.keyboard.press(name))
 const down=name=>event('down',name,()=>page.keyboard.down(name))
 const up=name=>event('up',name,()=>page.keyboard.up(name))
 async function reload(){
    await page.goto(server.url,{waitUntil:'load'})
    // The first load can compile every shader, on a PC that is busy with other tests.
    await page.waitForFunction(()=>['failure','menu'].includes(document.body.dataset.phase),null,{timeout:150000})
    await phase('menu')
    await page.waitForTimeout(690)
 }
 try{
    await reload()
    const menu=await capture('menu')
    check.equal(menu.build,report.build)
    check.equal(menu.ui.backend,'wgpu')
    const proof=await run({page,inspect,capture,check,wait,key,down,up,phase,tick,click,pointer,reload,menu,actions})
    const last=await inspect()
    check.deepEqual([...errors,...last.errors,...last.audio.errors],[])
    await writeFile(path.join(FRAMES,'proof.json'),JSON.stringify({revision:report.revision,build:last.build,
       game:last.game,viewport:[+W,+H],touch:!!TOUCH,actions,captures,proof,errors},null,2))
    console.log('Verified',last.game,report.build)
 }catch(error){
    await capture('failure').catch(()=>{})
    throw error
 }finally{
    await browser.close()
    await server.close()
 }
}
