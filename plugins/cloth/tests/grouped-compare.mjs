// Compare two independent, sealed exports. Measure sim-only cost in the
// delivered WebAssembly separately from WebGPU state and browser presentation.
import path from "node:path"
import assert from "node:assert/strict"
import {readFile,writeFile} from "node:fs/promises"
import {pathToFileURL} from "node:url"
import {createHash} from "node:crypto"
import {cpus} from "node:os"
const [source,destination,trial="both"]=process.argv.slice(2)
if(!source||!destination||!["both","cpu","gpu"].includes(trial))
  throw Error("Pass the direct and grouped ensemble folders, then optionally cpu or gpu")
const read=async (dir,name)=>JSON.parse(await readFile(path.join(dir,name+".json")))
const save=(name,data)=>writeFile(path.join(destination,name+".json"),JSON.stringify(data,null,2)+"\n")
const reference=await read(source,"native"),candidate=await read(destination,"native")
const cases=[await read(source,"ensemble"),await read(destination,"ensemble")]
const [a,b]=cases
assert.equal(a.package,reference.package)
assert.equal(b.package,candidate.package)
assert.notEqual(a.build,b.build)
assert.equal(reference.roster,candidate.roster)
assert.deepEqual(reference.channels,candidate.channels)
assert.deepEqual(reference.posts,candidate.posts)
assert.deepEqual(reference.placements,candidate.placements)
const receipts=cases.map(({build,package:lock})=>({build,lock}))
const sha=data=>createHash("sha256").update(data).digest("hex")
const summary=data=>{
 const sorted=[...data].sort((x,y)=>x-y)
 const quantile=p=>sorted[Math.ceil(sorted.length*p)-1]
 return {n:data.length,p10:quantile(.1),p50:quantile(.5),p95:quantile(.95),p99:quantile(.99),max:quantile(1)}
}
async function paired(){
 const players=[]
 for(const {dist,build} of cases){
   const directory=path.join(dist,"app-"+build)
   const bytes=file=>readFile(path.join(directory,file))
   const {initSync,Game}=await import(pathToFileURL(path.join(directory,"player.js")))
   initSync({module:await bytes("player_bg.wasm")})
   players.push(new Game((await bytes("world.json")).toString(),await bytes("orders.psbc")))
 }
 const raw=[[],[]],digests=[]
 let fingerprints
 for(let pass=0;pass<2;pass++){
   const iterations=300
   for(const g of players){g.reset(41,255);g.advance(45)}
   for(let j=0;j<iterations;j++){
     for(const index of ((j+pass)%2?[0,1]:[1,0])){
       const g=players[index],begin=performance.now()
       g.advance(1)
       raw[index].push(performance.now()-begin)
       assert.equal(g.tick(),j+46)
     }
   }
   digests.push(players.map(g=>g.digest()))
   const marks=players.map(g=>{
     const values=JSON.parse(g.ledger()).passive.extensions.cloth.channels
     return Object.fromEntries(["garments","deformation","emblems"].map(key=>
       [key,sha(Buffer.from(values[key].data,"base64"))]))
   })
   assert.deepEqual(marks[0],marks[1])
   if(pass)assert.deepEqual(fingerprints,marks)
   fingerprints=marks
 }
 assert.deepEqual(digests[0],digests[1])
 const delta=raw[1].map((x,i)=>x-raw[0][i])
 const report={runtime:process.version,cpu:cpus()[0].model,receipts,digests,fingerprints,
   scope:"Interleaved single simulation steps in sealed players, 45 warmup and 300 measured per repeat, no rendering",
   directMs:summary(raw[0]),groupedMs:summary(raw[1]),pairedDeltaMs:summary(delta),
   cheaper:delta.filter(v=>v<0).length,rawMs:raw}
 await save("paired",report)
 console.log("Paired CPU",report.directMs.p50,report.groupedMs.p50,report.pairedDeltaMs.p50,report.cheaper)
}
async function graphical(){
 const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
 const selected=reference.placements.find(row=>row.kind==="horse").partner
 const actor=reference.placements.find(row=>row.entity===selected)
 const report={scope:"Read actual WebGPU buffers at submitted views of the animated controller",receipts,profiles:{}}
 for(const compact of [true,false]){
   const width=compact?1280:1920,height=compact?720:1080,key=compact?"compact":"standard"
   const variants=report.profiles[key]={width,height}
   for(const [which,game] of [["direct",a],["grouped",b]]){
     const client="app-"+game.build,frames=variants[which]=[]
     await fixture(async page=>{
       await page.evaluate(async()=>{
         await Promise.all(meta.pages.slice(1).map(x=>load(x.id)))
         g.reset(world.game.seed,255)
       })
       for(const tick of [1,8,35,70,120]){
         const sample=await page.evaluate(async({tick,actor,post})=>{
           g.advance(tick-g.tick())
           const state=JSON.parse(g.ledger()).passive
           const stream=state.extensions.cloth.channels.garments
           const data=new Float32Array(Uint8Array.from(atob(stream.data),c=>c.charCodeAt(0)).buffer)
           let i=0
           while(i<data.length&&data[i+11]+65536*data[i+34]!==actor.entityKey)i+=36
           if(i===data.length)throw Error("Missing tracked rider")
           const x=Array.from(data.slice(i,i+3))
           const add=(a,b)=>a.map((v,j)=>v+b[j])
           const mul=(a,n)=>a.map(o=>o*n)
           const cross=([x,y,z],[a,b,c])=>[y*c-z*b,z*a-x*c,x*b-y*a]
           const rotate=(v,q)=>add(v,mul(add(mul(cross(q,v),q[3]),cross(q,cross(q,v))),2))
           const back=rotate([0,0,-1],state.poses[actor.entity].rotation),side=cross([0,1,0],back)
           const cam=tick===8||tick===70?{
             eye:add(add(add(x,mul(back,3.4)),mul(side,1.8)),[0,.56,0]),
             target:add(x,[0,-.54,0]),fov:41
           }:tick===35?{
             eye:add(post,[2.4,3.45,5.7]),target:add(post,[0,2.38,0]),fov:43
           }:{eye:[0,71,68],target:[0,1,0],fov:60}
           const before=g.digest()
           await draw({...cam,seconds:tick/60,jitter:false,cut:true,alpha:1,audit:true},3)
           const hashes={}
           for(const [id,n] of Object.entries({drape:240*1600,rack:240*144,mapped:4*22016,prints:4*144})){
             const bytes=new Uint8Array(n)
             for(let k=0;k<n;k+=8000){
               const b=await r.extensionData("cloth",id,k,0,Math.min(8000,n-k),1)
               bytes.set(new Uint8Array(b.buffer,b.byteOffset,b.byteLength),k)
             }
             hashes[id]=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",bytes)))
               .map(x=>x.toString(16).padStart(2,"0")).join("")
           }
           if(g.digest()!==before)throw Error("Presentation changed state")
           const {soldiers,mounts}=JSON.parse(r.report()).cast
           return {tick:g.tick(),hashes,soldiers,mounts}
         },{tick,actor,post:reference.posts[0]})
         assert.equal(sample.soldiers,200)
         assert.equal(sample.mounts,40)
         assert.equal(sample.tick,tick)
         sample.image=sha(await page.screenshot())
         frames.push(sample)
       }
     },{root:game.dist,client,content:client,width,height,compact})
   }
   variants.matches=variants.direct.map((row,k)=>{
     const alternate=variants.grouped[k]
     return {tick:row.tick,exactScreen:row.image===alternate.image,
             exactBuffers:JSON.stringify(row.hashes)===JSON.stringify(alternate.hashes)}
   })
   await save("buffer-comparison",report)
   assert.ok(variants.matches.every(row=>row.exactBuffers))
   console.log("GPU",key,"five matches across four Cloth buffers")
 }
}
if(trial!=="gpu")await paired()
if(trial!=="cpu")await graphical()
