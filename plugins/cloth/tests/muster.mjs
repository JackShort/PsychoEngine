// Focused 200-wearer fixture. This omits the battle AI and siege workload.
import assert from "node:assert/strict"
import path from "node:path"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {pathToFileURL} from "node:url"
import {cpus,platform,release} from "node:os"
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const folder=path.resolve(process.argv[2])
const route=process.argv[4]??"muster"
assert.ok(["muster","independent"].includes(route))
const app=JSON.parse(await readFile(path.join(folder,route+".json")))
const run=process.env.TRIAL?("-"+Number(process.env.TRIAL)):""
const profile=process.argv[3]??"both"
const frames=Number(process.env.FRAMES??360)
const realtime=process.env.REALTIME==="1"
assert.ok(Number.isInteger(frames)&&frames>4)
const percentiles=data=>{
  const a=[...data].sort((x,y)=>x-y)
  const p=f=>a[Math.min(a.length-1,Math.ceil(a.length*f)-1)]
  return {p50:p(.5),p95:p(.95),p99:p(.99),count:a.length,above50:a.filter(x=>x>50).length,above100:a.filter(x=>x>100).length}
}
const graph={scope:"isolated wardrobe route",build:app.build,frames,realtime,independent:app.independent,profiles:{},
             machine:{cpu:cpus()[0]?.model,platform:platform(),release:release()}}
let history
await mkdir(path.join(folder,"frames"),{recursive:true})
for(const compact of [false,true]){
  const mode=compact?"compact":"standard"
  if(profile!=="both"&&mode!==profile)continue
  const width=compact?1280:1920,height=compact?720:1080
  const client="app-"+app.build
  const data={mode,width,height,shots:[]}
  await fixture(async page=>{
    data.device=await page.evaluate(async()=>{
      await Promise.all(meta.pages.slice(1).map(x=>load(x.id)))
      g.reset(world.game.seed,0)
      window.frameCamera=f=>{
        const blend=(a,b)=>a.map((x,k)=>x*(1-f)+b[k]*f)
        return {eye:blend([1.3,15,24],[4.83,2.39,10.95]),
                target:blend([0,1,0],[3.22,1.67,8.42]),fov:48-f*10}
      }
      window.renderMuster=async factor=>{
        g.advance(4)
        const digest=g.digest()
        await draw({...frameCamera(factor),seconds:g.tick()/60,jitter:false,cut:true,alpha:1},3)
        if(g.digest()!==digest)throw Error("render altered state")
        const counts=[0,0,0],samples=[]
        let worstTravel=0
        for(let i=0;i<200;i+=5){
          const block=await r.extensionData("cloth","drape",i*1600,0,8000,1)
          const words=new Float32Array(block.buffer,block.byteOffset,block.byteLength/4)
          for(let j=0;j<5;j++){
            const k=j*400
            if(words[k]!==g.tick())throw Error("missing cosmetic actor "+(i+j))
            const tier=words[k+1]
            counts[tier]++
            const now=words.subarray(k+8,k+204),prior=words.subarray(k+204,k+400)
            if(i+j===102)samples.push(...now.slice(180,184))
            for(let q=0;q<196;q+=4){
              const travel=Math.hypot(...[0,1,2].map(axis=>now[q+axis]-prior[q+axis]))
              worstTravel=Math.max(worstTravel,travel)
            }
          }
        }
        const motifs=[]
        for(let i=0;i<4;i++){
          const bytes=await r.extensionData("cloth","mapped",i*22016,0,16,1)
          motifs.push(new Float32Array(bytes.buffer,bytes.byteOffset,4)[3])
        }
        return {tick:g.tick(),digest,live:counts[0],reduced:counts[1],procedural:counts[2],
          baked:0,worstTravel,motifs,samples,graph:JSON.parse(r.report()).extensions}
      }
      g.advance(1)
      await draw({...frameCamera(0),alpha:1,cut:true},3)
      return {device:JSON.parse(r.report()).device,browser:navigator.userAgent}
    })
    for(const [name,point] of [["overview",0],["approach",.53],["rider",1],["return",0]]){
      const shot=await page.evaluate(point=>renderMuster(point),point)
      assert.equal(shot.live+shot.reduced+shot.procedural,200)
      assert.deepEqual(shot.motifs,[3,4,5,6])
      assert.ok(Number.isFinite(shot.worstTravel))
      if(name==="rider")assert.ok(shot.live>0)
      if(name==="overview")assert.ok(shot.procedural>100)
      data.shots.push({name,...shot})
      console.log(mode,name,shot.live,shot.reduced,shot.procedural,shot.worstTravel)
      await page.screenshot({path:path.join(folder,"frames",mode+"-"+route+"-"+name+run+".png")})
    }
    // Track a single rider as the camera crosses both hysteresis bands.
    // Read back only outside the timed route.
    const transfer=await page.evaluate(async()=>{
      const items=[]
      for(let i=0;i<=36;i++){
        g.advance(1)
        const eye=frameCamera(1-1.18*Math.abs(i/18-1))
        await draw({...eye,seconds:g.tick()/60,jitter:false,cut:false,alpha:1},1)
        const block=await r.extensionData("cloth","drape",102*1600,0,1600,1)
        const words=new Float32Array(block.buffer,block.byteOffset,400)
        let peak=0
        for(let k=8;k<204;k+=4){
          const travel=Math.hypot(...[0,1,2].map(axis=>words[k+axis]-words[k+196+axis]))
          peak=Math.max(travel,peak)
        }
        items.push({tick:words[0],tier:words[1],blend:words[2],range:words[3],peak})
      }
      return items
    })
    const transitions=transfer.filter((x,i)=>!i||x.tier!==transfer[i-1].tier)
    assert.deepEqual(transitions.map(x=>x.tier),[2,1,0,1,2])
    assert.ok(transfer.every(x=>Number.isFinite(x.peak)&&x.peak<.15))
    assert.ok(transitions.slice(1).every(x=>x.blend<.1))
    data.transfer=transfer
    const traces=await page.evaluate(async ({frames,realtime})=>{
      const times=[],cpu=[],encode=[],observations=[]
      let start=0
      const frame=async i=>{
        await new Promise(requestAnimationFrame)
        const begin=performance.now()
        const next=realtime&&start?Math.max(i,Math.min(frames,Math.ceil((begin-start)*.06))):i+1
        const u=.5-.5*Math.cos(2*Math.PI*(next/frames))
        for(let t=i;t<next;t++){
          const from=performance.now()
          g.advance(1)
          cpu.push(performance.now()-from)
        }
        const ready=performance.now()
        const ok=r.draw(g,JSON.stringify({...frameCamera(u),alpha:1,seconds:g.tick()/60}))
        const end=performance.now()
        if(!ok)throw Error("frame unavailable")
        times.push(begin);encode.push(end-ready)
        if(times.length%30===1){
          const info=JSON.parse(r.report())
          observations.push({frame:info.frame,tick:g.tick(),timers:info.extensions.timers,
            passes:info.extensions.packages[0].passes.map(p=>({id:p.name,timing:p.timing})),
            memory:wasm.memory.buffer.byteLength, gpu:info.gpu??null})
        }
        return next
      }
      for(let i=0;i<30;i++)await frame(0)
      times.length=cpu.length=encode.length=observations.length=0
      start=performance.now()
      for(let i=0;i<frames;){i=await frame(i)}
      const end=performance.now()
      const digest=g.digest(),ticks=g.tick()
      const bytes=wasm.memory.buffer.byteLength
      g.reset(world.game.seed,0)
      while(g.tick()<ticks)g.advance(Math.min(120,ticks-g.tick()))
      return {cpu,encode,intervals:times.slice(1).map((v,i)=>v-times[i]),observations,
              digest,ticks,bytes,unrendered:g.digest(),elapsedMs:end-start}
    },{frames,realtime})
    assert.equal(traces.unrendered,traces.digest)
    assert.equal(traces.cpu.length,frames)
    data.route=traces
    data.summary={cpu:percentiles(traces.cpu),encode:percentiles(traces.encode),
                  intervals:percentiles(traces.intervals)}
    data.budgets={cpuP95:data.summary.cpu.p95<=(compact?5:3),
                  frameP95:data.summary.intervals.p95<=(compact?35:18),
                  frameP99:data.summary.intervals.p99<=(compact?50:25),
                  memory:traces.bytes<=(compact?128:192)*1048576}
    console.log(mode,data.summary,data.budgets)
    if(history)assert.equal(traces.digest,history)
    history=traces.digest
  },{root:app.dist,client,content:client,width,height,compact})
  graph.profiles[mode]=data
  await writeFile(path.join(folder,route+"-results"+run+".json"),JSON.stringify(graph,null,2)+"\n")
}
