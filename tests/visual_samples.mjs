// Compare independent Visual clocks on one sealed content directory.
import path from "node:path"
import fs from "node:fs"
import {createHash} from "node:crypto"
import assert from "node:assert/strict"
import {fixture} from "./harness.mjs"

const flags=Object.fromEntries(process.argv.slice(2).map(k=>k.replace(/^--/,"").split("=")))
const root=path.resolve(flags.root??"target")
const content=flags.content??"game"
const client=flags.client??"client"
const previous=flags.reference
const out=path.resolve(flags.out??"target/visual-samples")
const compact=flags.compact==="1"
const width=Number(flags.width??640),height=Number(flags.height??360)
const n=Number(flags.timing??0)
const actors=flags.actors&&Number(flags.actors)
const strict=flags.strict!=="0"
const ticks=(flags.ticks??"0,2,8,16,36,48").split(",").map(Number)
const sha=(folder,name)=>createHash("sha256").update(fs.readFileSync(path.resolve(root,folder,name))).digest("hex")
fs.mkdirSync(out,{recursive:true})
const reports=[]
for(const runtime of previous?[previous,client]:[client]){
  await fixture(async page=>{
    const payload=await page.evaluate(async ({n,ticks})=>{
      const hash=async data=>{
        const bytes=data instanceof Uint8Array?data:new TextEncoder().encode(JSON.stringify(data))
        return Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",bytes)),x=>x.toString(16).padStart(2,"0")).join("")
      }
      const camera={eye:[13,19,25],target:[0,0,-4],fov:47,jitter:false}
      const step=tick=>{
        if(tick>g.tick())g.advance(tick-g.tick())
        if(g.tick()!==tick)throw Error("unexpected tick "+g.tick()+" wanted "+tick)
      }
      for(const p of meta.pages)if(p.id)await load(p.id)
      const start=g.save()
      const samples=[]
      const rows=[]
      for(const tick of ticks){
        step(tick)
        const state=g.digest()
        const args={...camera,seconds:tick/60,alpha:tick%3===0?1:0.375,audit:true,cut:!tick}
        await draw(args)
        const v=JSON.parse(r.report()).geometry.visuals
        if(!v)throw Error("expected at least one Visual")
        const {sight,velocity}=await r.diagnosticFrame(g,JSON.stringify({passes:['ids','materialIds','depth','velocity']}))
        const keys=new Set()
        const words=new Uint32Array(sight.buffer,sight.byteOffset,sight.byteLength/4)
        for(let i=0;i<words.length;i+=4)if(words[i]!==0)keys.add(words[i])

        const proof={
          tick,state,sight:await hash(sight),velocity:await hash(velocity),motion:await hash(v.audit),
          ids:keys.size,entities:v.entities,visible:v.visible,submitted:v.partsSubmitted,
          joints:v.joints,proxies:v.proxies,draws:v.draws,triangles:v.triangles
        }
        if(g.digest()!==state)throw Error("render changed simulation")
        const {poseSamples,sharedPoses,sharedPalettes,paletteJoints,paletteUpload}=v
        rows.push({proof,poseSamples,sharedPoses,sharedPalettes,paletteJoints,paletteUpload})
      }
      const end=g.digest()
      if(n>0) {
        for(let i=0;i<n+24;i++){
          const alpha=(i%40)/40
          const args=JSON.stringify({...camera,audit:false,cut:i===0,seconds:(g.tick()-1+alpha)/60,alpha})
          await new Promise(requestAnimationFrame)
          const t=performance.now()
          if(!r.draw(g,args))throw Error("frame dropped")
          const wall=performance.now()-t
          if(i>=24)samples.push({instances:r.cpu()[1],draw:wall})
        }
      }
      if(g.digest()!==end)throw Error("timing changed simulation")
      g.restore(start)
      step(ticks.at(-1))
      if(g.digest()!==end)throw Error("seek/replay diverged")
      return {rows,samples,end,wasm:wasm.memory.buffer.byteLength}
    },{n,ticks})
    const summary=column=>{
      const v=payload.samples.map(s=>s[column]).sort((a,b)=>a-b)
      const q=p=>v[Math.max(0,Math.ceil(v.length*p)-1)]
      return v.length?{count:v.length,p50:q(.5),p95:q(.95),mean:v.reduce((a,b)=>a+b)/v.length}:null
    }
    const row={runtime,compact,width,height,wasmHash:sha(runtime,"player_bg.wasm"),scene:sha(content,"world.json"),rules:sha(content,"orders.psbc"),
      instances:summary("instances"),draw:summary("draw"),...payload}
    reports.push(row)
    console.log(JSON.stringify({runtime,instances:row.instances,draw:row.draw,first:row.rows[0],last:row.rows.at(-1)}))
  },{root,content,client:runtime,compact,width,height})
}
fs.writeFileSync(path.join(out,(compact?"compact":"standard")+".json"),JSON.stringify(reports,null,2))
if(previous)assert.deepEqual(reports[1].rows.map(q=>q.proof),reports[0].rows.map(q=>q.proof))
if(strict){
  let shared=0
  for(const row of reports.at(-1).rows){
    assert(row.proof.ids>0&&row.proof.visible>0&&row.proof.joints>0)
    if(actors)assert.equal(row.proof.entities,actors)
    assert(row.paletteJoints<=row.proof.joints)
    assert.equal(row.paletteUpload,row.paletteJoints*128)
    assert(row.poseSamples>0&&row.sharedPoses>=0)
    shared+=row.sharedPalettes
  }
  assert(shared>0,"fixture did not exercise any shared palettes")
}
