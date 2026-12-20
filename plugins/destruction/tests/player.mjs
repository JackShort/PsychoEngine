// Exercise the sealed player with only keyboard and touch. Pointer positions
// come from the portable semantic tree in the public player report.
import assert from "node:assert/strict"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
const {serve,openGPU,observe}=await import(pathToFileURL(join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const dir=resolve(process.argv[2])
const web=join(dir,"web"),out=join(dir,"player")
const manifest=JSON.parse(await readFile(join(web,"manifest.json"),"utf8"))
await mkdir(out,{recursive:true})
const browser=await openGPU(),server=await serve(web)
const receipts=[]
async function exercise(name,width,height,touch){
 const page=await browser.newPage({viewport:{width,height},hasTouch:touch})
 const errors=observe(page),sockets=[]
 page.on("websocket",ws=>sockets.push(ws.url()))
 try{
   await page.goto(server.url,{timeout:90000})
   const wait=async ({phase="playing",node,word,tick=0})=>{
     await page.waitForFunction(expected=>document.body.dataset.phase===expected,phase,{timeout:45000})
     const until=Date.now()+45000
     for(;;){
       const s=await read()
       if(s.tick>=tick&&(!node||s.ui.semantics.some(x=>x.id===node&&(!word||x.name===word))))return
       if(s.fail||Date.now()>until)
          throw Error(JSON.stringify({phase,node,word,tick,got:s.tick,ui:s.ui.semantics.map(x=>x.name),failure:s.fail}))
       await page.waitForTimeout(55)
     }
   }
   const read=()=>page.evaluate(async()=>{
     const s=(await import(document.querySelector("script[type=module]").src)).inspect()
     return {phase:s.phase,tick:s.tick,build:s.build,ui:s.ui,frames:s.metrics.frames,
          present:s.metrics.presented,fail:s.failure,errors:s.errors,keys:s.input.trace?.slice(-16)}
   })
   async function shot(tag){
     const s=await read()
     assert.equal(s.build,manifest.build)
     assert.ok(!s.fail)
     assert.deepEqual(s.errors,[])
     assert.equal(s.ui.backend,"wgpu")
     const actions=s.ui.semantics.filter(x=>x.interactive&&!x.disabled)
     for(const {bounds:b,id} of actions){
       assert.ok(b.x>=-1&&b.y>=-1&&b.x+b.width<=width+1&&b.y+b.height<=height+1,id+" outside viewport")
     }
     const image=name+"-"+tag+".png"
     await page.screenshot({path:join(out,image)})
     receipts.push({name,tag,width,height,image,...s})
     console.log(name,s.tick,tag,s.ui.semantics.find(n=>n.id==="task")?.name||s.phase)
     return s
   }
   async function press(id,key){
     if(!touch)return page.keyboard.press(key)
     const n=(await read()).ui.semantics.find(x=>x.id===id)
     assert.ok(n?.interactive&&!n.disabled,id)
     const {x,y,width,height}=n.bounds
     await page.touchscreen.tap(x+width/2,y+height/2)
   }
   await wait({phase:"menu",node:"begin"})
   await shot("menu")
   await press("begin","Enter")
   await wait({node:"task",tick:2})
   const first=await shot("initial")
   if(first.ui.semantics.some(n=>n.id==="op-release")){
     await press("op-release","e")
     await wait({node:"task",word:"Send the cart"})
     await shot("open")
     await press("op-dispatch","Space")
     await wait({node:"task",word:"Cart in transit"})
     const started=await read()
     await wait({node:"task",tick:started.tick+34})
     await shot("sent")
     await wait({node:"task",word:"Close the lock"})
     await shot("across")
     await press("op-restore","r")
     await wait({node:"task",word:"Delivery complete"})
     await shot("delivered")
   }else{
     assert.equal(first.ui.semantics.find(n=>n.id==="task").name,"Gate secured")
   }
   const current=await read()
   await press("op-view","c")
   await wait({tick:current.tick+10})
   await shot("overhead")
   assert.deepEqual(errors,[])
   assert.deepEqual(sockets,[])
 }finally{await page.close()}
}
try{
 await exercise("desktop",1120,670,false)
 await exercise("touch",844,390,true)
 await writeFile(join(out,"report.json"),JSON.stringify(receipts,null,2)+"\n")
}finally{await browser.close();await server.close()}
