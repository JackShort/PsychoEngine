// Sealed WebGPU replay. Measure a real sprite draw and compare each pixel
// with the separate materialIds diagnostic at the identical camera.
import assert from "node:assert/strict"
import {createHash} from "node:crypto"
import {readFile,writeFile} from "node:fs/promises"
import {createRequire} from "node:module"
import {resolve,join} from "node:path"
import {pathToFileURL} from "node:url"
const kit=process.env.VFX_SDK||process.env.ENGINE_HOME
const {fixture}=await import(kit?pathToFileURL(join(kit,"tests/runtime/harness.mjs")).href:"../../../tests/runtime/harness.mjs")
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?join(process.env.NODE_LIB,"pngjs"):"pngjs")
const out=resolve(process.argv[2]),profile=process.argv[3]
assert(["standard","compact"].includes(profile))
const file=id=>join(out,profile+"-"+id)
const read=async name=>JSON.parse(await readFile(join(out,name+".json")))
const sha=data=>createHash("sha256").update(data).digest("hex")
const author=await read("author"),native=await read("native"),scene=await read("scene")
const width=640,height=360,frames=[],colors={}
assert.equal(sha(await readFile(join(author.export,author.client,"player_bg.wasm"))),author.playerSha256)
const report={build:author.build,release:author.release,player:author.playerSha256,profile,width,height,frames}
await fixture(async page=>{
  report.browser=page.context().browser().version()
  report.device=await page.evaluate(async ({seed,query})=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    g.reset(seed,0)
    const lens={eye:[0,4,2.8],target:[0,.01,0],fov:50,alpha:1,jitter:false,seconds:1,
        exposure:1,effects:false,cut:true,clearGi:true}
    let save
    globalThis.sample=async ({tick,digest,live,label,restore})=>{
      if(restore)g.restore(save)
      while(g.tick()<tick){
        const old=g.tick()
        g.advance(Math.min(6,tick-old))
        if(g.tick()<=old)throw Error("stalled")
      }
      if(g.tick()!==tick||g.digest()!==digest)throw Error("native mismatch "+tick)
      if(label==="plain")save=g.save()
      const opts=live?{...lens,measureDraw:{plugin:"vfx",pass:"sprite"}}:lens
      await draw(opts)
      const frame=r.frame_number(),state=JSON.parse(r.report()),[w,h]=state.internal
      const queries=JSON.parse(g.extension_queries(JSON.stringify(query)))
      const image=state.allocations.filter(a=>a.id==="plugin.materialIds")
      const graph=JSON.parse(r.frame_graph()).stages.filter(s=>s.reads.includes("plugin.materialIds"))
      const channels=state.extensions.packages.find(x=>x.id==="vfx").channels
      const checks=[]
      for(const [resource,n] of [["surfaces",144],["counters",96]]){
        const b=await r.extensionData("vfx",resource,0,0,4*n,1)
        checks.push({plugin:"vfx",resource,tick,frame,offset:0,bytes:4*n,words:[...new Uint32Array(b.buffer,b.byteOffset,n)]})
      }
      let coverage=null,mask
      if(live){
        const b=await r.extensionData("vfx","@coverage",0,0,w,h)
        const words=new Uint16Array(b.buffer,b.byteOffset,b.byteLength/2)
        const blank=()=>({pixels:0,fragments:0,peak:0,overlap:0,saturated:0,lowerBound:false})
        const depthPassed=blank(),positiveWeight=blank()
        const unit=x=>x===0?0:x===0x3c00?1:x===0x4000?2:-1
        const add=(row,n)=>{
          if(n<0)throw Error("unexpected count")
          if(n){row.pixels++;row.fragments+=n;row.peak=Math.max(row.peak,n);if(n>1)row.overlap++}
        }
        mask=new Uint8Array(w*h)
        for(let p=0;p<w*h;p++){
          const submitted=unit(words[p*2]),active=unit(words[p*2+1])
          if(active>submitted)throw Error("impossible coverage")
          add(depthPassed,submitted);add(positiveWeight,active)
          mask[p]=active
        }
        coverage={plugin:"vfx",pass:"sprite",frame,tick,size:[w,h],bytes:b.byteLength,depthPassed,positiveWeight}
      }
      const {sight}=await r.diagnosticFrame(g,JSON.stringify({passes:["ids","materialIds"]}))
      const data=new Uint32Array(sight.buffer,sight.byteOffset,sight.byteLength/4)
      if(data.length!==4*w*h)throw Error("diagnostic size")
      const kinds={},marked={},pixels=new Uint32Array(w*h*2)
      for(let p=0;p<w*h;p++){
        const kind=data[p*4+1]
        kinds[kind]=(kinds[kind]||0)+1
        if(mask?.[p])marked[kind]=(marked[kind]||0)+1
        pixels[p*2]=kind
        pixels[p*2+1]=mask?.[p]??0
      }
      const summary=async bytes=>Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",bytes)),n=>n.toString(16).padStart(2,"0")).join("")
      const expected={}
      if(label==="plain"){
        // Restrict the real unfiltered footprint to each receiver class in
        // the independent diagnostic. Compare every pixel, including holes.
        for(const mode of ["allow","deny"]){
          const projection=pixels.slice()
          for(let p=0;p<w*h;p++){
            const kind=projection[p*2]
            if(kind===0||(kind===2)!==(mode==="allow"))projection[p*2+1]=0
          }
          expected[mode]=await summary(projection)
        }
      }
      if(g.digest()!==digest||g.tick()!==tick||r.frame_number()!==frame)throw Error("stale observation")
      return {frame,tick,digest,label,image,reads:graph.map(x=>x.name),lens,channels,kinds,marked,coverage,
        checks,queries,expected,mask:await summary(pixels)}
    }
    return JSON.parse(r.report()).device
  },native)
  const sequence=native.samples.map(x=>({...x}))
  const restore=process.argv.includes("--all-restores")?["allow","deny","both"]:["allow"]
  for(const key of restore){
    const label=key==="allow"?"replay":"replay-"+key
    sequence.push({...native.samples.find(x=>x.label===key),label,restore:true})
  }
  for(const item of sequence){
    const row=await page.evaluate(x=>sample(x),item)
    const image=PNG.sync.read(await page.screenshot({path:file(row.label+".png")}))
    assert.equal(image.width,width)
    assert.equal(image.height,height)
    colors[row.label]=image.data
    row.rgba=sha(image.data)
    frames.push(row)
    console.log(row.label,row.frame,row.marked,row.kinds,row.reads)
  }
  await writeFile(file("frames.json"),JSON.stringify(report,null,2)+"\n")
  for(const [i,item] of sequence.entries()){
    const row=frames[i]
    assert.deepEqual(row.queries.rows,item.rows)
    assert.equal(row.checks[1].words[0],item.tick)
    assert.equal(row.checks[1].words[1],row.frame)
    assert.equal(row.checks[1].words[2],item.live)
    assert.equal(row.checks[1].words[85],item.live)
    assert.equal(row.image.length,1)
    assert.equal(row.image[0].format,"R32Uint")
    assert.equal(row.image[0].bytes,width*height*4)
    assert.deepEqual(row.reads,item.live?["plugin.vfx.sprite"]:[])
    const table=row.checks[0].words
    assert.equal(sha(Buffer.from(Uint32Array.from(table).buffer)),scene.graphics.surfaces.sha256)
    assert.deepEqual(table.slice(0,6),[0,1,2,1,1,2])
  }
},{root:author.export,client:author.client,content:author.client,width,height,compact:profile==="compact",fixedProducts:true})
assert.equal(report.device.backend,"BrowserWebGpu")
const view=Object.fromEntries(frames.map(item=>[item.label,item]))
const {plain,allow,deny,both,reject,replay}=view
const ids=Object.keys(plain.marked)
assert.equal(ids.length,2)
assert(ids.includes("2")&&!ids.includes("0"))
const other=ids.find(id=>id!=="2")
assert(plain.marked["2"]>500&&plain.marked[other]>500)
assert.deepEqual(allow.marked,{2:plain.marked["2"]})
assert.deepEqual(deny.marked,{[other]:plain.marked[other]})
assert.equal(allow.mask,plain.expected.allow)
assert.equal(deny.mask,plain.expected.deny)
assert.deepEqual(reject.marked,{})
for(const item of [reject,view.clear]){
  assert.equal(item.rgba,view.off.rgba)
  assert.equal(item.mask,view.off.mask)
}
assert.equal(both.mask,plain.mask)
assert.equal(both.coverage.positiveWeight.peak,1)
assert.equal(both.coverage.depthPassed.peak,2)
for(const s of [allow,deny,reject])assert.deepEqual(s.coverage.depthPassed,plain.coverage.depthPassed)
assert.equal(allow.mask,replay.mask)
assert.equal(allow.rgba,replay.rgba)
assert.deepEqual(allow.queries,replay.queries)
const restores={}
for(const key of ["allow","deny","both"]){
  const sample=view[key==="allow"?"replay":"replay-"+key]
  if(!sample)continue
  const expected=view[key]
  assert.equal(sample.tick,expected.tick)
  assert.equal(sample.digest,expected.digest)
  assert.equal(sample.mask,expected.mask)
  assert.equal(sample.rgba,expected.rgba)
  assert.deepEqual(sample.queries,expected.queries)
  assert.deepEqual(sample.coverage.positiveWeight,expected.coverage.positiveWeight)
  restores[key]={from:plain.tick,tick:sample.tick,frame:sample.frame,digest:sample.digest,
         pixels:sample.rgba,coverage:sample.mask}
}
if(process.argv.includes("--all-restores"))assert.equal(Object.keys(restores).length,3)
for(const s of frames)assert.deepEqual(s.kinds,plain.kinds)
const changed={}
for(const [label,rgba] of Object.entries(colors)){
  let n=0
  for(let i=0;i<rgba.length;i+=4)
    if([0,1,2].some(c=>Math.abs(rgba[i+c]-colors.off[i+c])>=8))n++
  changed[label]=n
}
for(const k of ["plain","allow","deny","both"])assert(changed[k]>500,JSON.stringify(changed))
for(const k of ["clear","reject"])assert.equal(changed[k],0,JSON.stringify(changed))
const summary={profile,build:report.build,release:report.release,player:report.player,changed,restores,
    threshold:"at least 8/255 in any RGB channel",materials:ids,
    coverage:Object.fromEntries(frames.map(s=>[s.label,s.marked])),
    replay:{digest:allow.digest,pixels:allow.rgba,coverage:allow.mask},bytes:plain.image[0].bytes}
await writeFile(file("result.json"),JSON.stringify(summary,null,2)+"\n")
if(process.argv.includes("--controls")){
  const controls=await read("controls")
  const results={}
  for(const key of ["baseline","plain"]){
    const control=controls[key]
    assert.equal(control.playerSha256,author.playerSha256)
    assert.equal(control.tick,plain.tick)
    assert.equal(sha(await readFile(join(control.export,control.client,"player_bg.wasm"))),control.playerSha256)
    await fixture(async page=>{
      const result=await page.evaluate(async ({seed,digest,tick,lens,hasTable})=>{
        await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
        g.reset(seed,0)
        while(g.tick()<tick){
          const old=g.tick()
          g.advance(Math.min(6,tick-old))
          if(g.tick()<=old)throw Error("stalled control")
        }
        if(g.digest()!==digest)throw Error("control replay mismatch")
        await draw({...lens,measureDraw:{plugin:"vfx",pass:"sprite"}})
        const state=JSON.parse(r.report())
        const image=state.allocations.filter(a=>a.id==="plugin.materialIds")
        const table=hasTable?await r.extensionData("vfx","surfaces",0,0,576,1):null
        const zeros=hasTable?table.byteLength===576&&table.every(v=>v===0):null
        const reads=JSON.parse(r.frame_graph()).stages.filter(s=>s.reads.includes("plugin.materialIds")).map(s=>s.name)
        return {digest,frame:r.frame_number(),image,zeros,reads,memoryEstimate:state.memoryEstimate}
      },{seed:control.seed,digest:control.digest,tick:control.tick,lens:plain.lens,hasTable:control.expected.surfaces})
      const rgba=PNG.sync.read(await page.screenshot({path:file("control-"+key+".png")})).data
      results[key]={...result,build:control.build,release:control.release,rgba:sha(rgba)}
      assert.equal(result.image.length,Number(control.expected.materialImage))
      if(control.expected.surfaces)assert.equal(result.zeros,true)
      if(control.expected.materialImage)assert.equal(result.image[0].bytes,width*height*4)
      else assert.deepEqual(result.reads,[])
      assert.equal(sha(rgba),plain.rgba)
    },{root:control.export,client:control.client,content:control.client,width,height,compact:profile==="compact",fixedProducts:true})
  }
  if(controls.baseline.expected.surfaces){
    assert.equal(results.baseline.memoryEstimate-results.plain.memoryEstimate,width*height*4)
  }
  await writeFile(file("controls.json"),JSON.stringify(results,null,2)+"\n")
  console.log(profile,"baseline and no-product controls have identical pixels",plain.rgba)
}
console.log(profile,"passed",changed)
