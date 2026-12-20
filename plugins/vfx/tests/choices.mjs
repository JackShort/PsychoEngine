// Run after choices.py. Compare one sealed build with and without a recorded
// input, then restore the checkpoint that still has that future input queued.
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
const [root,requested]=process.argv.slice(2)
const out=resolve(root),width=640,height=360
const hash=b=>createHash("sha256").update(b).digest("hex")
const read=async k=>JSON.parse(await readFile(join(out,k+".json")))
const [auth,native]=await Promise.all([read("author"),read("native")])
assert.equal(hash(await readFile(join(auth.export,auth.client,"player_bg.wasm"))),auth.playerSha256)
assert.equal(native.paths.idle.seed,native.paths.ice.seed)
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
for(const profile of requested?[requested]:["standard","compact"]){
  assert(["standard","compact"].includes(profile))
  const frames=[],images={}
  const proof={profile,width,height,release:auth.release,build:auth.build,player:auth.playerSha256,
    seed:native.paths.ice.seed,frames}
  await fixture(async page=>{
    proof.browser=page.context().browser().version()
    proof.device=await page.evaluate(async ({query,paths})=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      let saved
      globalThis.capture=async ({tick,digest,mode})=>{
        if(mode==="restored")g.restore(saved)
        else if(tick===19){
          g.reset(paths[mode].seed,0)
          for(const cmd of paths[mode].inputs)g.command(JSON.stringify(cmd))
        }
        while(g.tick()<tick){
          const before=g.tick()
          g.advance(Math.min(6,tick-before))
          if(g.tick()===before)throw Error("Simulation stalled")
        }
        if(g.tick()!==tick||g.digest()!==digest)throw Error("Native replay mismatch at "+tick)
        if(tick===19&&mode==="ice")saved=g.save()
        const camera={eye:[0,1.2,3.4],target:[0,.9,0],fov:46,alpha:1,jitter:false,
          seconds:tick/60,exposure:1,effects:false,cut:true,clearGi:true}
        await draw(camera,2)
        const frame=r.frame_number()
        const extensionQueries=JSON.parse(g.extension_queries(JSON.stringify(query)))
        const bytes=await r.extensionData("vfx","counters",0,0,384,1)
        const words=[...new Uint32Array(bytes.buffer,bytes.byteOffset,96)]
        if(words[0]!==tick||words[1]!==frame||extensionQueries.tick!==tick)
          throw Error("Stale guest or GPU observation")
        const data=await r.extensionData("vfx","particles",0,0,64*words[2],1)
        const names=[...new Uint32Array(data.buffer,data.byteOffset,words[2]*16)]
        const pkg=JSON.parse(r.report()).extensions.packages.find(x=>x.id==="vfx")
        if(g.digest()!==digest||frame!==r.frame_number())throw Error("Readback changed timeline")
        return {camera,digest,records:names,observation:{tick,frame,extensionQueries,passes:[pkg],
          checks:[{plugin:"vfx",resource:"counters",tick,frame,offset:0,words}]}}
      }
      return JSON.parse(r.report()).device
    },native)
    for(const mode of ["idle","ice","restored"]){
      const path=native.paths[mode==="restored"?"ice":mode]
      for(const {tick,digest,rows} of path.samples){
        if(mode==="restored"&&tick!==50)continue
        const label=mode+tick,filename="choices-"+profile+"-"+label+".png"
        const row=await page.evaluate(args=>capture(args),{mode,tick,digest})
        const o=row.observation,words=o.checks[0].words
        assert.deepEqual(o.extensionQueries.rows,rows)
        assert.equal(words[2],rows[0].value.live)
        assert.equal(words[2],tick)
        const used=Object.fromEntries(o.passes[0].channels.map(c=>[c.id,c.used]))
        assert.deepEqual(used,{particles:words[2]*64,extras:words[2]*16,veils:0,sight:0,display:0})
        assert(o.passes[0].channels.every(ch=>ch.publishedTick===tick))
        const image=PNG.sync.read(await page.screenshot({path:join(out,filename)}))
        assert.equal(image.width,width)
        assert.equal(image.height,height)
        images[label]=image.data
        frames.push({label,filename,rgbaSha256:hash(image.data),...row})
      }
    }
  },{root:auth.export,client:auth.client,content:auth.client,width,height,compact:profile==="compact"})
  const vsIdle=Object.fromEntries([19,21,50].map(t=>[t,compare(images["ice"+t],images["idle"+t])]))
  const restored=compare(images.restored50,images.ice50)
  await writeFile(join(out,"choices-"+profile+".json"),JSON.stringify({...proof,vsIdle,restored},null,2)+"\n")
  console.log(profile,{vsIdle,restored})
  assert.equal(vsIdle[19].changed,0)
  for(const t of [21,50]){
    assert(vsIdle[t].visible>=50)
    assert(vsIdle[t].gain[2]>0)
  }
  assert.equal(restored.changed,0)
  const get=label=>frames.find(f=>f.label===label)
  assert.equal(get("restored50").rgbaSha256,get("ice50").rgbaSha256)
  assert.deepEqual(get("restored50").records,get("ice50").records)
  assert.deepEqual(get("idle19").records,get("ice19").records)
  assert.notDeepEqual(get("idle21").records,get("ice21").records)
}
