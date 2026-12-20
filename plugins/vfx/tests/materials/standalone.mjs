// No injected code or rewritten assets. Only the standalone player's stock
// worker commands and its ordinary statistics packet are used here.
import assert from "node:assert/strict"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {join} from "node:path"
import {pathToFileURL} from "node:url"
import {createHash} from "node:crypto"
import {createRequire} from "node:module"
const {serve,openGPU,observe}=await import(pathToFileURL(join(process.env.VFX_SDK,"tests/runtime/harness.mjs")))
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?join(process.env.NODE_LIB,"pngjs"):"pngjs")
const [root,profile]=process.argv.slice(2)
const dir=join(root,"standalone",profile)
await mkdir(dir,{recursive:true})
const hash=value=>createHash("sha256").update(value).digest("hex")
const width=640,height=360
const browser=await openGPU()
const report={width,height,profile,browser:browser.version(),views:{}}
const save=()=>writeFile(join(dir,"worker.json"),JSON.stringify(report,null,2)+"\n")
try{
  for(const version of ["previous","candidate"]){
    const run=JSON.parse(await readFile(join(root,version,"transitions.json")))
    for(const [role,game] of Object.entries(run.games)){
      const name=version+"-"+role
      const server=await serve(game.export,{fixture:true})
      const page=await browser.newPage({viewport:{width,height},serviceWorkers:"block"})
      const errors=observe(page)
      const file=join(game.export,game.client,"runtime.mjs")
      const workerHash=hash(await readFile(file))
      const playerHash=hash(await readFile(join(game.export,game.client,"player_bg.wasm")))
      assert.equal(playerHash,game.playerSha256)
      const row=report.views[name]={build:game.build,release:run.release,workerHash,playerHash,frames:[]}
      try{
        const workers=[]
        page.on("worker",w=>workers.push(new URL(w.url()).pathname))
        await page.goto(server.url)
        row.initial=await page.evaluate(async({game,quality,width,height})=>{
          const canvas=document.querySelector("canvas")
          canvas.width=width
          canvas.height=height
          const offscreen=canvas.transferControlToOffscreen()
          const worker=new Worker("./"+game.client+"/runtime.mjs",{type:"module"})
          let current,stats,frame=0,prior=0,source
          worker.onerror=e=>current?.fail(Error(e.message))
          worker.onmessage=({data:m})=>{
            if(["error","notice","skip","rejected","invalid","recovering"].includes(m.type))current?.fail(Error(m.reason||m.type))
            if(m.type==="statistics")stats=m
            if(m.type==="world")source=m.game.play.pluginInputs.vfx.digest
            if(m.type===current?.type)current.done(m)
          }
          const ask=(type,data,transfer=[])=>new Promise((resolve,reject)=>{
            const watchdog=setTimeout(()=>reject(Error("worker timeout "+data.op)),16000)
            current={type,done:m=>{clearTimeout(watchdog);resolve(m)},fail:e=>{clearTimeout(watchdog);reject(e)}}
            worker.postMessage(data,transfer)
          })
          const ready=await ask("ready",{op:"init",canvas:offscreen,quality,width,height,scale:1,build:game.build},[offscreen])
          await ask("reset",{op:"reset",seed:game.seed,seat:0,id:"start"})
          const checkpoint=await ask("snapshot",{op:"save",id:"before"})
          const camera={eye:[0,4,2.8],target:[0,.01,0],fov:50,jitter:false,effects:false,exposure:1}
          const frameStep=async(tick,speed)=>{
            const sequence=++frame*32
            const result=await ask("frame",{op:"frame",camera,sequence,width,height,scale:1,speed,stopAtTick:tick,
              elapsed:(tick-prior)/60,cut:true,rebuild:true,deferDetail:true})
            if(result.sequence!==sequence||result.tick!==tick||stats.tick!==tick||stats.frame!==result.frame)
              throw Error("mismatched worker frame "+JSON.stringify([sequence,tick,result.frame,result.tick,stats.frame,stats.tick]))
            prior=tick
            return result
          }
          globalThis.view=async({tick,restore})=>{
            if(restore){
              await ask("restored",{op:"restore",record:checkpoint.record,id:"rewind"})
              prior=0
            }
            await frameStep(tick,1)
            const present=await frameStep(tick,0)
            await new Promise(f=>requestAnimationFrame(()=>requestAnimationFrame(f)))
            return {tick:stats.tick,sequence:present.sequence,frame:present.frame,bytes:stats.bytes,alpha:present.alpha,
              internal:stats.internal,profile:stats.profile,restore}
          }
          return {quality:ready.profile,source,initialTick:checkpoint.tick}
        },{game,width,height,quality:profile})
        assert.equal(row.initial.source,game.inputDigest)
        assert.equal(row.initial.quality,profile)
        assert.equal(row.initial.initialTick,0)
        assert(workers.includes("/"+game.client+"/runtime.mjs"))
        for(const again of [false,true]){
          for(const tick of [3,15]){
            const sample=await page.evaluate(x=>view(x),{tick,restore:again&&tick===3})
            assert.equal(sample.profile,profile)
            assert.deepEqual(sample.internal.slice(0,2),[width,height])
            assert.equal(sample.alpha,1)
            const rgba=PNG.sync.read(await page.screenshot({path:join(dir,name+"-"+row.frames.length+".png")})).data
            sample.rgba=hash(rgba)
            assert(rgba.some((x,i)=>i%4!==3&&x>35),"blank view")
            if(again)assert.equal(sample.rgba,row.frames[tick===3?0:1].rgba,"restore")
            row.frames.push(sample)
          }
        }
        assert.notEqual(row.frames[0].rgba,row.frames[1].rgba,"no active effect")
        assert.deepEqual(errors,[])
        console.log(name,row.frames[1].bytes,row.frames[1].rgba.slice(0,12))
        await save()
      }finally{
        await page.close()
        await server.close()
      }
    }
  }
}finally{await browser.close()}
for(const role of ["plain","filtered"]){
  const old=report.views["previous-"+role],next=report.views["candidate-"+role]
  assert.equal(old.workerHash,next.workerHash)
  assert.equal(old.playerHash,next.playerHash)
  for(let i=0;i<old.frames.length;i++){
    assert.equal(old.frames[i].rgba,next.frames[i].rgba)
    assert.equal(old.frames[i].bytes-next.frames[i].bytes,role==="plain"?width*height*4:0)
  }
}
assert.equal(report.views["candidate-plain"].frames[0].rgba,report.views["candidate-filtered"].frames[0].rgba)
assert.notEqual(report.views["candidate-plain"].frames[1].rgba,report.views["candidate-filtered"].frames[1].rgba)
report.verified=true
await save()
