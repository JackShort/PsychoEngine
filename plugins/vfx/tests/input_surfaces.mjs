// Compare two fresh package installations on one player. Test a future burst,
// the active decal, a restore before that burst, and its second presentation.
import assert from "node:assert/strict"
import {createHash} from "node:crypto"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {createRequire} from "node:module"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
const kit=process.env.VFX_SDK||process.env.ENGINE_HOME
const {fixture}=await import(kit?pathToFileURL(join(kit,"tests/runtime/harness.mjs")).href:"../../../tests/runtime/harness.mjs")
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?join(process.env.NODE_LIB,"pngjs"):"pngjs")
const [prev,next,destination,profile]=process.argv.slice(2)
const fixedProducts=!process.argv.includes("--conservative")
assert(["standard","compact"].includes(profile))
const width=640,height=360
const output=resolve(destination,fixedProducts?profile:"conservative-"+profile)
await mkdir(output,{recursive:true})
const read=async root=>JSON.parse(await readFile(join(root,"transitions.json")))
const sha=bytes=>createHash("sha256").update(bytes).digest("hex")
const runs={previous:await read(prev),candidate:await read(next)}
assert.equal(runs.previous.variant,null)
assert.equal(runs.candidate.variant.product,"surfaces")
assert.equal(runs.previous.guest,runs.candidate.guest)
assert.equal(runs.previous.auxiliary,runs.candidate.auxiliary)
const evidence={profile,width,height,fixedProducts,player:runs.previous.games.plain.playerSha256,views:{}}
for(const [edition,caseData] of Object.entries(runs)){
  for(const [role,game] of Object.entries(caseData.games)){
    const expected=role==="filtered"||edition==="previous"||!fixedProducts
    const label=edition+"-"+role
    const reference=runs.previous.games[role]
    for(const key of ["source","seed","config","buffers","states"])assert.deepEqual(game[key],reference[key],key)
    assert.equal(game.playerSha256,evidence.player)
    assert.equal(sha(await readFile(join(game.export,game.client,"player_bg.wasm"))),evidence.player)
    const policy=game.buffers.surfaces?Buffer.from(game.buffers.surfaces,"base64"):Buffer.alloc(576)
    const rows=[]
    evidence.views[label]={build:game.build,release:caseData.release,expected,rows}
    await fixture(async page=>{
      evidence.browser=page.context().browser().version()
      await page.evaluate(async seed=>{
        await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
        g.reset(seed,0)
        const checkpoint=g.save()
        const lens={eye:[0,4,2.8],target:[0,.01,0],fov:50,alpha:1,jitter:false,seconds:1,
          exposure:1,effects:false,cut:true,clearGi:true}
        globalThis.take=async({tick,digest,restore})=>{
          if(restore)g.restore(checkpoint)
          while(g.tick()<tick){
            const start=g.tick()
            g.advance(Math.min(6,tick-start))
            if(g.tick()<=start)throw Error("stalled")
          }
          if(g.tick()!==tick||g.digest()!==digest)throw Error("native mismatch")
          await draw(tick===15?{...lens,measureDraw:{plugin:"vfx",pass:"sprite"}}:lens)
          const state=JSON.parse(r.report()),frame=r.frame_number(),[w,h]=state.internal
          const pkg=state.extensions.packages.find(x=>x.id==="vfx")
          const image=state.allocations.filter(v=>v.id==="plugin.materialIds")
          const reads=JSON.parse(r.frame_graph()).stages.filter(s=>s.reads.includes("plugin.materialIds")).map(s=>s.name)
          const table=await r.extensionData("vfx","surfaces",0,0,576,1)
          const counters=await r.extensionData("vfx","counters",0,0,384,1)
          const counts=new Uint32Array(counters.buffer,counters.byteOffset,96)
          if(counts[0]!==tick||counts[1]!==frame||r.frame_number()!==frame)throw Error("stale counters")
          let coverage=null
          if(tick===15){
            const raw=await r.extensionData("vfx","@coverage",0,0,w,h)
            const data=new Uint16Array(raw.buffer,raw.byteOffset,raw.byteLength/2)
            const mask=new Uint8Array(w*h)
            const marked=[0,0]
            for(let i=0;i<mask.length;i++){
              const value=data[i*2+1]
              if(value!==0&&value!==0x3c00)throw Error("unexpected decal overdraw")
              if(value){mask[i]=1;marked[Number(i%w>=w/2)]++}
            }
            const hash=await crypto.subtle.digest("SHA-256",mask)
            coverage={marked,digest:Array.from(new Uint8Array(hash),n=>n.toString(16).padStart(2,"0")).join("")}
          }
          return {tick,frame,digest,dimensions:[w,h],bytes:state.memoryEstimate,profile:state.profile,
            input:pkg.inputDigest,variant:pkg.productVariant,live:counts[2],image,reads,coverage,table:[...table]}
        }
      },game.seed)
      for(const restore of [false,true]){
        for(const point of game.states){
          const active=point.tick===15
          const row=await page.evaluate(x=>take(x),{...point,restore:restore&&!active})
          const png=await page.screenshot({path:join(output,label+"-"+rows.length+".png")})
          row.rgba=sha(PNG.sync.read(png).data)
          row.policy=sha(Buffer.from(row.table))
          delete row.table
          rows.push(row)
          assert.deepEqual(row.dimensions,[width,height])
          assert.equal(row.profile,profile)
          assert.equal(row.input,game.inputDigest)
          assert.equal(row.policy,sha(policy))
          assert.equal(row.live,Number(active))
          if(edition==="candidate"){
            assert.equal(row.variant.version,1)
            assert.equal(row.variant.product,"surfaces")
            assert.equal(row.variant.resource,"surfaces")
            assert.equal(row.variant.mode,!fixedProducts?"conservative":role==="filtered"?"bound":"absent")
          }else assert.equal(row.variant??null,null)
          assert.equal(row.image.length,Number(expected))
          if(expected)assert.equal(row.image[0].bytes,4*width*height)
          assert.deepEqual(row.reads,active&&expected?["plugin.vfx.sprite"]:[])
          if(active){
            const [left,right]=row.coverage.marked
            assert(right>500)
            assert(role==="filtered"?left===0:left>500)
          }
          if(restore){
            const prior=rows[active?1:0]
            for(const k of ["rgba","digest","coverage","policy"])assert.deepEqual(row[k],prior[k],k)
          }
        }
      }
    },{root:game.export,client:game.client,content:game.client,width,height,compact:profile==="compact",
      ...(fixedProducts?{fixedProducts:true}:{})})
    console.log(label,rows[1].bytes,rows[1].coverage.marked,rows[1].rgba)
    await writeFile(join(output,"evidence.json"),JSON.stringify(evidence,null,2)+"\n")
  }
}
for(const role of ["plain","filtered"]){
  const a=evidence.views["previous-"+role].rows
  const b=evidence.views["candidate-"+role].rows
  for(let i=0;i<a.length;i++){
    for(const k of ["rgba","coverage","policy","digest"])assert.deepEqual(a[i][k],b[i][k],k)
    assert.equal(a[i].bytes-b[i].bytes,role==="plain"&&fixedProducts?width*height*4:0)
  }
}
evidence.verified=true
await writeFile(join(output,"evidence.json"),JSON.stringify(evidence,null,2)+"\n")
