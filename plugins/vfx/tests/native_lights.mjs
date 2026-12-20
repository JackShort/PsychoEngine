// Repeat one fixed-tick HDR frame with all diagnostic lights overridden to
// empty, then allow the lamps stream. No scene, camera or time input changes.
import {fixture} from "../../../tests/runtime/harness.mjs"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {resolve,join} from "node:path"
import assert from "node:assert/strict"

const dir=resolve(process.argv[2])
const profile=process.argv[3]??"standard"
assert(["standard","compact"].includes(profile))
const output=process.argv[3]?join(dir,profile):dir
await mkdir(output,{recursive:true})
const loadProof=async k=>JSON.parse(await readFile(join(dir,k+".json")))
const [auth,native]=await Promise.all([loadProof("author"),loadProof("native")])
await fixture(async (page,errors)=>{
  const proof={profile,browser:page.context().browser().version(),build:auth.build,
    release:auth.release,player:auth.playerSha256,frames:[]}
  proof.device=await page.evaluate(async seed=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    g.reset(seed,0)
    globalThis.sample=async ({tick,digest,muted,restore})=>{
      if(restore)g.restore(globalThis.litCheckpoint)
      while(g.tick()<tick){
        const before=g.tick()
        g.advance(tick-before)
        if(g.tick()<=before)throw Error("simulation stalled")
      }
      if(g.tick()!==tick||g.digest()!==digest)throw Error("native/browser divergence")
      if(!muted&&!restore&&tick===2)globalThis.litCheckpoint=g.save()
      const camera={eye:[0,1.24,3.32],target:[0,1.08,0],fov:48,alpha:1,seconds:2/60,
        exposure:1,jitter:false,effects:false,cut:true,clearGi:true}
      if(muted) camera.lights=[]
      await draw(camera,3)
      const report=JSON.parse(r.report())
      const raw=await r.extensionData("vfx","counters",0,0,384,1)
      const counts=new Uint32Array(raw.buffer,raw.byteOffset,96)
      if(counts[0]!==tick||counts[1]!==r.frame_number())throw Error("stale GPU counters")
      const shot=await r.diagnosticHistory(g)
      const rgba=new Float16Array(shot.input.buffer,shot.input.byteOffset,shot.input.byteLength/2)
      let pixels=0,peak=0
      const delta=[0,0,0]
      if(muted)globalThis.reference=rgba.slice()
      else for(let i=0;i<rgba.length;i+=4){
        let change=0
        for(let j=0;j<3;++j){
          const d=rgba[i+j]-globalThis.reference[i+j]
          if(!Number.isFinite(d))throw Error("non-finite HDR sample")
          delta[j]+=d
          change=Math.max(change,Math.abs(d))
        }
        if(change>.005)pixels++
        peak=Math.max(peak,change)
      }
      if(g.digest()!==digest)throw Error("presentation changed simulation")
      return {tick,digest,frame:counts[1],live:counts[2],unsupported:counts[15],
        screen:[counts[86],counts[88],counts[89]],pluginLights:report.pluginLights,
        channels:report.extensions.packages.find(p=>p.id==="vfx").channels,
        lights:report.localLights.filter(l=>l.plugin==="vfx"),pixels,peak,delta}
    }
    return JSON.parse(r.report()).device
  },native.seed)
  for(const [title,step,muted] of [["muted",0,true],["native",0,false],["cleared",1,false],["restored",0,false]]){
    const row=await page.evaluate(x=>sample(x),{...native.commits[step],muted,restore:title==="restored"})
    proof.frames.push({title,...row})
    await page.screenshot({path:join(output,title+".png")})
    console.log(title,JSON.stringify({tick:row.tick,live:row.live,screen:row.screen,
      published:row.pluginLights?.published,admitted:row.pluginLights?.admitted,
      tiled:row.pluginLights?.tiled,pixels:row.pixels,delta:row.delta}))
  }
  await writeFile(join(output,"native-light-proof.json"),JSON.stringify(proof,null,2)+"\n")
  const [muted,lit,clear,restored]=proof.frames
  for(const sample of proof.frames){
    assert.equal(sample.unsupported,0)
    const bytes=Object.fromEntries(sample.channels.map(c=>[c.id,c.used]))
    assert.deepEqual(bytes,{particles:sample.live*64,extras:sample.live*16,veils:0,sight:0,display:0})
    assert(sample.channels.every(c=>c.publishedTick===sample.tick))
    assert.deepEqual(sample.screen,[0,0,0])
    assert.deepEqual(sample.pluginLights.sources,[{plugin:"vfx",channel:"lamps",capacity:16,publishedTick:sample.tick}])
  }
  assert.equal(muted.live,18)
  assert.equal(muted.pluginLights.published,16)
  assert.equal(muted.pluginLights.admitted,0)
  assert(muted.pluginLights.rows.every(x=>x.status==="override"))
  assert.equal(lit.live,18)
  assert.equal(lit.pluginLights.published,16)
  assert.equal(lit.pluginLights.admitted,16)
  assert(lit.pluginLights.tiled>0)
  assert.equal(lit.lights.length,16)
  const key=lit.pluginLights.rows[0]
  assert.equal(key.lightId,native.history[0].id)
  assert.equal(key.priority,20)
  assert.equal(key.lumens,4000)
  assert.equal(lit.lights[0].lightId,key.lightId)
  assert.equal(lit.lights[0].publishedTick,lit.tick)
  assert.equal(lit.lights[0].lumens,key.lumens)
  assert(lit.pixels>0&&lit.delta[0]>lit.delta[2]&&lit.delta[0]>0)
  assert.equal(clear.live,0)
  assert.equal(clear.pluginLights.published,0)
  assert.equal(clear.pluginLights.admitted,0)
  assert.equal(clear.lights.length,0)
  assert.deepEqual(restored.pluginLights,lit.pluginLights)
  assert.deepEqual(restored.lights,lit.lights)
  assert.deepEqual(restored.channels,lit.channels)
  assert.equal(restored.digest,lit.digest)
  assert.deepEqual(errors,[])
  assert.deepEqual(await readFile(join(output,"native.png")),await readFile(join(output,"restored.png")))
},{root:auth.export,client:auth.client,content:auth.client,width:640,height:360,compact:profile==="compact"})
