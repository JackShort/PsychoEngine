// Launch the real exported index in addition to the worker protocol test.
import assert from "node:assert/strict"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {join} from "node:path"
import {pathToFileURL} from "node:url"
const {serve,openGPU,observe}=await import(pathToFileURL(join(process.env.VFX_SDK,"tests/runtime/harness.mjs")))
const [root,profile]=process.argv.slice(2)
const folder=join(root,"launch",profile)
await mkdir(folder,{recursive:true})
const browser=await openGPU()
const result={profile,browser:browser.version(),views:{}}
const save=()=>writeFile(join(folder,"play.json"),JSON.stringify(result,null,2)+"\n")
try{
  for(const edition of ["previous","candidate"]){
    const run=JSON.parse(await readFile(join(root,edition,"transitions.json")))
    for(const [role,game] of Object.entries(run.games)){
      const key=edition+"-"+role
      const server=await serve(game.export)
      const page=await browser.newPage({viewport:{width:800,height:450},serviceWorkers:"block"})
      const errors=observe(page),workers=[]
      try{
        page.on("worker",w=>workers.push(new URL(w.url()).pathname))
        await page.addInitScript(profile=>{
          localStorage.setItem("game.renderer.profile",profile)
          localStorage.setItem("game.renderer.resolution","1")
        },profile)
        await page.goto(server.url)
        await page.waitForFunction(()=>["menu","failure"].includes(document.body.dataset.phase),null,{timeout:15000})
        const inspect=()=>page.evaluate(async()=>{
          const p=(await import(document.querySelector('script[type=module]').src)).inspect()
          const {profile,frame,internal,memory,bytes,tick}=p.metrics.graphics||{}
          return {build:p.build,phase:p.phase,tick:p.tick,frames:p.metrics.frames,errors:p.errors,focus:p.ui?.focus,
            graphics:{profile,frame,internal,memory:memory??bytes,tick},failure:p.failure}
        })
        const entry=result.views[key]={build:game.build,release:run.release,menu:await inspect()}
        assert.equal(entry.menu.phase,"menu",JSON.stringify(entry.menu))
        await page.keyboard.press("Enter")
        // The exported renderer posts statistics once per 32 frames.
        // Resolve the module before testing readiness in the driver.
        const until=Date.now()+12000
        do{
          entry.play=await inspect()
          if(entry.play.phase==="failure"||
            entry.play.phase==="playing"&&entry.play.tick>=22&&entry.play.graphics.frame>=32)break
          await new Promise(resolve=>setTimeout(resolve,40))
        }while(Date.now()<until)
        entry.workers=workers
        await page.screenshot({path:join(folder,key+".png")})
        await save()
        assert.equal(entry.play.phase,"playing",JSON.stringify(entry.play))
        assert.equal(entry.play.build,game.build)
        assert.equal(entry.play.graphics.profile,profile)
        assert.ok(entry.play.tick>=22&&entry.play.graphics.frame>=32)
        assert.ok(Number.isSafeInteger(entry.play.graphics.memory)&&entry.play.graphics.memory>0)
        assert.deepEqual(entry.play.errors,[])
        assert(workers.includes("/"+game.client+"/runtime.mjs"))
        assert.deepEqual(errors,[])
        console.log(key,entry.play.tick,entry.play.graphics)
      }finally{await page.close();await server.close()}
    }
  }
}finally{await browser.close()}
for(const role of ["plain","filtered"]){
  const a=result.views["previous-"+role].play.graphics
  const b=result.views["candidate-"+role].play.graphics
  assert.deepEqual(a.internal,b.internal)
  assert.equal(a.memory-b.memory,role==="plain"?a.internal[0]*a.internal[1]*4:0)
}
result.verified=true
await save()
