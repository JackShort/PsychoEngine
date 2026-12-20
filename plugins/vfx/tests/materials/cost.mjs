// Offline fixed-state GPU timing. Use the same four public exports as input_surfaces.mjs.
import assert from "node:assert/strict"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {join} from "node:path"
import {pathToFileURL} from "node:url"
import {createHash} from "node:crypto"
const {serve,openGPU,initFixture,observe}=await import(pathToFileURL(join(process.env.VFX_SDK,"tests/runtime/harness.mjs")))
const [folder,profile,tag,shape="1280x720"]=process.argv.slice(2)
const [width,height]=shape.split("x").map(Number)
const output=join(folder,"timings",tag+"-"+profile)
await mkdir(output,{recursive:true})
const hash=buf=>createHash("sha256").update(buf).digest("hex")
const members=["old-clear","new-clear","old-policy","new-policy"]
const order=[[0,1,2,3],[3,2,1,0],[1,0,3,2],[2,3,0,1]]
const slots=12,blocks=12
const plan={profile,width,height,slots,blocks,order:order.map(v=>v.map(i=>members[i])),
  all:{},tick:15,tag,at:new Date().toISOString()}
const browser=await openGPU()
plan.browser=browser.version()
const pages=[],servers=[],alerts=[]
try{
  for(const [i,name] of members.entries()){
    const next=i%2!==0,filtered=i>=2
    const set=JSON.parse(await readFile(join(folder,next?"candidate":"previous","transitions.json")))
    const game=set.games[filtered?"filtered":"plain"]
    assert.equal(hash(await readFile(join(game.export,game.client,"player_bg.wasm"))),game.playerSha256)
    if(!i)plan.player=game.playerSha256
    assert.equal(game.playerSha256,plan.player)
    const server=await serve(game.export,{fixture:true})
    servers.push(server)
    const page=await browser.newPage({viewport:{width,height}})
    pages.push(page)
    alerts.push(observe(page))
    await page.goto(server.url)
    await initFixture(page,{compact:profile==="compact",width,height,client:game.client,content:game.client,scale:1,fixedProducts:true})
    const setup=await page.evaluate(async game=>{
      await Promise.all(meta.pages.slice(1).map(item=>load(item.id)))
      g.reset(game.seed,0)
      const {tick,digest}=game.states[1]
      while(g.tick()<tick){
        const before=g.tick()
        g.advance(Math.min(6,tick-before))
        if(g.tick()<=before)throw Error("simulation stalled")
      }
      if(g.digest()!==digest)throw Error("native digest mismatch")
      const lens={eye:[0,4,2.8],target:[0,.01,0],fov:50,jitter:false,alpha:1,seconds:1,scale:1,exposure:1,effects:false}
      await draw({...lens,cut:true,clearGi:true})
      const opts=JSON.stringify(lens)
      const state=JSON.parse(r.report())
      const pkg=state.extensions.packages.find(x=>x.id==="vfx")
      const stage=JSON.parse(r.frame_graph()).stages.filter(v=>v.reads.includes("plugin.materialIds")||v.writes.includes("plugin.materialIds"))
      const trace={rows:[],slots:[],passes:{}}
      globalThis.visit=async(n,block=-1)=>{
        for(let k=0;k<n;k++){
          await new Promise(requestAnimationFrame)
          if(!r.draw(g,opts))throw Error("surface lost")
          if(block>=0)trace.slots.push({frame:r.frame_number(),block,step:k})
          const times=r.timings()
          if(times.length%12)throw Error("unknown timestamp layout")
          for(let j=0;j<times.length;j+=12)trace.rows.push(Array.from(times.slice(j,j+12)))
          if(k%4===3){
            const current=JSON.parse(r.report()).extensions.packages.find(x=>x.id==="vfx")
            const timing=current.passes.find(p=>p.name.endsWith(".sprite"))?.timing
            if(timing?.gpu!=null&&timing.frame!=null)trace.passes[timing.frame]=timing.gpu
          }
        }
      }
      globalThis.end=()=>{
        if(g.tick()!==tick||g.digest()!==digest)throw Error("unexpected advance")
        return trace
      }
      return {digest,device:state.device,internal:state.internal,bytes:state.memoryEstimate,signal:state.allocations.filter(x=>x.id==="plugin.materialIds"),
        profile:state.profile,clock:state.device.timestampsAvailable,pluginBytes:pkg.bytes,stage:stage.map(x=>x.name),variant:pkg.productVariant}
    },game)
    assert.equal(setup.profile,profile)
    if(next)assert.equal(setup.variant.mode,filtered?"bound":"absent")
    assert.deepEqual(setup.internal.slice(0,2),[width,height])
    assert.equal(setup.signal.length,Number(!next||filtered))
    if(setup.signal.length)assert.equal(setup.signal[0].bytes,width*height*4)
    const png=hash(await page.screenshot({path:join(output,name+".png")}))
    plan.all[name]={setup,png,release:set.release,build:game.build,errors:alerts[i]}
    await page.evaluate(()=>visit(24))
  }
  for(let i=0;i<blocks;i++)for(const index of order[i%order.length]){
    await pages[index].bringToFront()
    await pages[index].evaluate(async({i,slots})=>{await visit(4);await visit(slots,i)},{i,slots})
  }
  for(const [i,name] of members.entries()){
    await pages[i].bringToFront()
    const trace=await pages[i].evaluate(async()=>{await visit(38);return end()})
    plan.all[name].trace=trace
    const ids=new Set(trace.slots.map(x=>x.frame))
    console.log(profile,name,plan.all[name].setup.bytes,trace.rows.filter(r=>ids.has(r[0])).length,ids.size)
    assert.equal(ids.size,slots*blocks)
    assert.deepEqual(alerts[i],[])
  }
  plan.end=new Date().toISOString()
  await writeFile(join(output,"timings.json"),JSON.stringify(plan)+"\n")
  for(const i of [0,2]){
    const a=plan.all[members[i]],b=plan.all[members[i+1]]
    assert.equal(a.png,b.png)
    assert.equal(a.setup.digest,b.setup.digest)
    assert.equal(a.setup.pluginBytes,b.setup.pluginBytes)
    assert.equal(a.setup.bytes-b.setup.bytes,i===0?width*height*4:0)
  }
}finally{
  await browser.close()
  for(const server of servers)await server.close()
}
