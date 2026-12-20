// Compare two sealed games that differ only in one crossing threshold.
// Each observation uses the exported player's guest queries and GPU buffers.
import assert from "node:assert/strict"
import {createHash} from "node:crypto"
import {readFile,writeFile} from "node:fs/promises"
import {createRequire} from "node:module"
import {resolve,join} from "node:path"
import {pathToFileURL} from "node:url"

const {fixture}=await import(process.env.VFX_SDK
  ?pathToFileURL(resolve(process.env.VFX_SDK,"tests/runtime/harness.mjs")).href
  :"../../../tests/runtime/harness.mjs")
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?join(process.env.NODE_LIB,"pngjs"):"pngjs")
const [root,profile="standard"]=process.argv.slice(2)
assert(["standard","compact"].includes(profile))
const out=resolve(root),width=640,height=360
const hash=b=>createHash("sha256").update(b).digest("hex")
const store=(file,value)=>writeFile(file,JSON.stringify(value,null,2)+"\n")

async function run(folder,enabled){
  const read=async k=>JSON.parse(await readFile(join(folder,k+".json")))
  const [auth,native,inputs]=await Promise.all([read("author"),read("native"),read("event-view")])
  assert.equal(inputs.enabled,enabled)
  assert.equal(hash(await readFile(join(auth.export,auth.client,"player_bg.wasm"))),auth.playerSha256)
  const frames=[],images={}
  const proof={profile,width,height,enabled,release:auth.release,build:auth.build,player:auth.playerSha256,
    seed:native.seed,threshold:inputs.event.threshold,eventKey:inputs.event.key,frames}
  await fixture(async page=>{
    proof.browser=page.context().browser().version()
    proof.device=await page.evaluate(async ({seed,query,keys})=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(seed,0)
      const saves=new Map()
      globalThis.capture=async ({tick,digest,restore,build})=>{
        if(restore)g.restore(saves.get(restore))
        while(g.tick()<tick){
          const before=g.tick()
          g.advance(Math.min(6,tick-before))
          if(g.tick()===before)throw Error("Simulation stalled")
        }
        if(g.tick()!==tick||g.digest()!==digest)throw Error("Native replay mismatch at "+tick)
        if(tick===17||tick===18)saves.set(tick,g.save())
        const camera={eye:[.08,.59,.7],target:[.08,.59,-.2],fov:42,alpha:1,jitter:false,
          seconds:tick/60,exposure:1,effects:false,cut:true,clearGi:true}
        await draw(camera,2)
        const frame=r.frame_number()
        const inspect=queries=>JSON.parse(g.extension_queries(JSON.stringify(queries)))
        const extensionQueries=inspect(query.extensionQueries)
        const target=extensionQueries.rows[2].value
        const particleQueries=target.live?inspect(Array.from({length:target.live},(_,index)=>
          ({plugin:"vfx",method:"particle",args:{emitter:keys[1],index}}))):null
        const bytes=await r.extensionData("vfx","counters",0,0,384,1)
        const words=[...new Uint32Array(bytes.buffer,bytes.byteOffset,96)]
        if(words[0]!==tick||words[1]!==frame||extensionQueries.tick!==tick)
          throw Error("Stale guest or GPU observation")
        const particles=[]
        if(words[2]){
          const data=await r.extensionData("vfx","particles",0,0,64*words[2],1)
          const i32=new Uint32Array(data.buffer,data.byteOffset,words[2]*16)
          const f32=new Float32Array(data.buffer,data.byteOffset,words[2]*16)
          for(let i=0;i<i32.length;i+=16)particles.push({
            emitter:(i32[i+14]>>>16)&255,id:i32[i+15],width:f32[i+12],position:[...f32.slice(i,i+3)]})
        }
        const pkg=JSON.parse(r.report()).extensions.packages.find(x=>x.id==="vfx")
        if(g.digest()!==digest||frame!==r.frame_number())throw Error("Readback changed timeline")
        return {camera,digest,particles,particleQueries,
          observation:{tick,frame,build,extensionQueries,passes:[pkg],
            checks:[{plugin:"vfx",resource:"counters",tick,frame,offset:0,words}]}}
      }
      return JSON.parse(r.report()).device
    },{seed:native.seed,query:inputs.query,keys:inputs.keys})
    const steps=[["pending",17],["paused",18],["born",19],["glowing",21],["cleared",22]]
    if(enabled)steps.push(["from-pending",21,17],["from-paused",21,18])
    for(const [label,tick,restore] of steps){
      const checkpoint=native.commits.find(row=>row.tick===tick)
      assert(checkpoint,"Missing native checkpoint "+tick)
      const row=await page.evaluate(args=>capture(args),{...checkpoint,restore,build:auth.build})
      const filename="event-"+profile+"-"+label+".png"
      const image=PNG.sync.read(await page.screenshot({path:join(folder,filename)}))
      assert.equal(image.width,width)
      assert.equal(image.height,height)
      images[label]=image.data
      frames.push({label,filename,rgbaSha256:hash(image.data),...row})
    }
  },{root:auth.export,client:auth.client,content:auth.client,width,height,compact:profile==="compact"})
  await store(join(folder,"event-"+profile+"-frames.json"),proof)
  return {proof,images,inputs}
}

function compare(first,other){
  let changed=0,visible=0,peak=0
  const gain=[0,0,0]
  for(let i=0;i<first.length;i+=4){
    let delta=0
    for(let j=0;j<3;j++){
      const d=first[i+j]-other[i+j]
      gain[j]+=d
      delta=Math.max(delta,Math.abs(d))
    }
    if(delta)changed++
    if(delta>=8)visible++
    peak=Math.max(peak,delta)
  }
  return {changed,visible,peak,gain}
}

const off=await run(join(out,"event-off"),false)
const on=await run(out,true)
for(const key of ["release","player","seed","eventKey","browser"])
  assert.equal(on.proof[key],off.proof[key],key)
const control=structuredClone(on.inputs.effect)
control.emitters[0].events[0].threshold=1
assert.deepEqual(control,off.inputs.effect)
const compareLabels=["pending","paused","born","glowing","cleared"]
const againstOff=Object.fromEntries(compareLabels.map(k=>[k,compare(on.images[k],off.images[k])]))
const restored=Object.fromEntries(["from-pending","from-paused"].map(k=>[k,compare(on.images[k],on.images.glowing)]))
const restoredAgainstOff=Object.fromEntries(["from-pending","from-paused"].map(k=>[k,compare(on.images[k],off.images.glowing)]))
const counts=proof=>proof.frames.map(({label,observation:o})=>{
  const c=o.checks[0].words
  const [event,,sparks]=o.extensionQueries.rows.map(r=>r.value)
  return {label,tick:o.tick,frame:o.frame,groups:event.groups,live:c[2],candidates:c[3],
    additive:c[7],embers:c[16],sparks:c[20],sparksCenterDepthPassed:c[22],
    delivered:sparks.delivered,queueDropped:sparks.queueDropped,dropped:sparks.dropped,unsupported:c[15]}
})
const result={profile,width,height,release:on.proof.release,player:on.proof.player,
  browser:on.proof.browser,device:on.proof.device,builds:{on:on.proof.build,off:off.proof.build},
  counts:{on:counts(on.proof),off:counts(off.proof)},
  visibleThreshold:"8/255 in any RGB channel",againstOff,restored,restoredAgainstOff}
await store(join(out,"event-"+profile+"-pixels.json"),result)
console.log(profile,JSON.stringify({againstOff,restored}))
for(const {proof,inputs} of [off,on]){
  assert.equal(proof.device.backend,"BrowserWebGpu")
  for(const row of proof.frames){
    const {tick,frame,checks,extensionQueries,passes}=row.observation
    const c=checks[0].words
    const [event,source,target]=extensionQueries.rows.map(q=>q.value)
    const queued=proof.enabled&&tick<19
    const live=proof.enabled&&tick>=19&&tick<22?2:0
    assert.deepEqual([c[0],c[1],c[2],c[15],c[16],c[20]],[tick,frame,source.live+live,0,source.live,live])
    assert.deepEqual([event.status,event.groups,event.version],[queued?1:5,queued?1:0,1])
    if(queued){
      assert.deepEqual([event.kind,event.name,event.emitter,event.target],[4,inputs.event.key,...inputs.keys])
      assert.deepEqual([event.ordinal,event.emittedTick,event.attributes[0]],[1,17,.5])
    }
    assert.deepEqual([target.live,target.queueDropped,target.dropped],[live,0,0])
    const used=Object.fromEntries(passes[0].channels.map(c=>[c.id,c.used]))
    assert.deepEqual(used,{particles:c[2]*64,extras:c[2]*16,veils:0,sight:0,display:0})
    assert(passes[0].channels.every(ch=>ch.publishedTick===tick))
    const sparks=row.particles.filter(p=>p.emitter===1)
    assert.equal(sparks.length,live)
    for(const [index,p] of sparks.entries()){
      const child=row.particleQueries.rows[index].value
      assert.deepEqual([child.tick,child.born,child.parent,child.attributes[2]],[tick,19,target.lastParent,.5])
      assert.deepEqual([p.id,p.width,p.position],[child.id,Math.fround(child.width),child.position.map(Math.fround)])
      assert.equal(p.width,Math.fround(tick===19?.02:.04))
    }
    if(live){
      assert.equal(c[22],2,"Both sparks passed center depth")
      assert.equal(target.delivered,2)
    }
    if(tick===22)assert.equal(c[2],0)
  }
}
for(const label of compareLabels){
  const a=on.proof.frames.find(f=>f.label===label),b=off.proof.frames.find(f=>f.label===label)
  assert.deepEqual(a.camera,b.camera)
  assert.deepEqual(a.particles.filter(p=>p.emitter===0),b.particles)
}
for(const label of ["pending","paused","cleared"])assert.equal(againstOff[label].changed,0,label)
assert(againstOff.glowing.visible>=8&&againstOff.glowing.gain[0]>0,"Sparks must contribute visible pixels")
for(const [label,delta] of Object.entries(restored)){
  assert.equal(delta.changed,0,label)
  assert.deepEqual(restoredAgainstOff[label],againstOff.glowing)
  assert.deepEqual(on.proof.frames.find(f=>f.label===label).particles,
    on.proof.frames.find(f=>f.label==="glowing").particles)
}
