// A local-only comparison between the passive guest, the actual submitted
// rig palettes and every GPU garment. Keep all outputs with the private game.
import {readFile,writeFile} from "node:fs/promises"
import path from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const dir=path.resolve(process.argv[2]??process.env.ENSEMBLE_PROOF)
const loadJSON=async name=>JSON.parse(await readFile(path.join(dir,name+".json")))
const proof=await loadJSON("native"), game=await loadJSON("ensemble")
assert.equal(proof.package,game.package)
const client="app-"+game.build
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const report={package:proof.package,build:game.build,profiles:{}}
for(const mode of ["standard","compact"]){
 const compact=mode==="compact",width=compact?1280:1920,height=compact?720:1080
 await fixture(async page=>{
   await page.evaluate(async ({placements,posts})=>{
     await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
     g.reset(world.game.seed,255)
     const byKey=new Map(placements.map(p=>[p.entityKey,p]))
     const add=(a,b)=>a.map((x,k)=>x+b[k])
     const sub=(a,b)=>a.map((x,k)=>x-b[k])
     const scale=(a,s)=>a.map(x=>x*s)
     const cross=([x,y,z],[a,b,c])=>[y*c-z*b,z*a-x*c,x*b-y*a]
     const rotate=(x,q)=>add(x,scale(add(scale(cross(q,x),q[3]),cross(q,cross(q,x))),2))
     const distance=(a,b)=>Math.hypot(...sub(a,b))
     const words=channel=>new Float32Array(Uint8Array.from(atob(channel.data),x=>x.charCodeAt(0)).buffer)
     let selected
     // The untimed pass records one pilot's attachment, solver transfers and
     // camera per tick. The repeat omits all ledger and GPU readbacks.
     window.route=async()=>{
       const track=[],samples=[]
       const actor=placements.find(p=>p.entity===selected)
       const mix=(a,b,u)=>a.map((x,j)=>x+u*(b[j]-x))
       g.reset(world.game.seed,255)
       for(let tick=1;tick<=120;tick++){
         g.advance(1)
         const passive=JSON.parse(g.ledger()).passive
         const data=words(passive.extensions.cloth.channels.garments)
         let slot=0
         while(slot<240&&data[36*slot+11]+65536*data[36*slot+34]!==actor.entityKey)slot++
         if(slot===240)throw Error("pilot left route")
         const x=[...data.slice(slot*36,slot*36+3)]
         const back=rotate([0,0,-1],passive.poses[actor.entity].rotation)
         const side=cross([0,1,0],back)
         const eye=add(add(add(x,scale(back,3.4)),scale(side,1.8)),[0,.56,0])
         const u=Math.min(1,.59*(1-Math.cos((tick-1)*Math.PI*2/119)))
         const camera={eye:mix([0,71,68],eye,u),target:mix([0,1,0],add(x,[0,-.54,0]),u),
           fov:60-19*u,alpha:1,seconds:tick/60,cut:tick===1,scale:1}
         track.push(JSON.stringify(camera))
         await draw(camera)
         const b=await r.extensionData("cloth","drape",slot*1600,0,1600,1)
         const drape=new Float32Array(b.buffer,b.byteOffset,400)
         if(drape[0]!==tick||drape[4]+65536*drape[7]!==actor.entityKey)throw Error("stale pilot")
         const shift=[11,15,19].map(j=>drape[j]-drape[j+196])
         let peak=0,residual=0
         for(let j=8;j<204;j+=4){
            const now=drape.slice(j,j+3),before=drape.slice(j+196,j+199)
            peak=Math.max(peak,distance(now,before))
            residual=Math.max(residual,distance(now,add(shift,before)))
         }
         if(distance(x,[drape[11],drape[15],drape[19]])>.0001)throw Error("pivot history")
         let count
         if([1,25,35,40,45,53,60,67,75,80,85,95,120].includes(tick)){
           count=[0,0,0]
           for(let start=0;start<240;start+=5){
             const x=await r.extensionData("cloth","drape",start*1600,0,8000,1)
             const packet=new Float32Array(x.buffer,x.byteOffset,2000)
             for(let j=0;j<5;j++){
               const k=400*j
               if(packet[k]!==tick||![0,1,2].includes(packet[k+1]))throw Error("incomplete route")
               count[packet[k+1]]++
             }
           }
         }
         samples.push({tick,count,tier:drape[1],blend:drape[2],range:drape[3],peak,residual,shift:Math.hypot(...shift)})
       }
       const digest=g.digest()
       g.reset(world.game.seed,255)
       const ticks=[],encode=[],times=[]
       for(const camera of track){
         await new Promise(requestAnimationFrame)
         const begin=performance.now()
         g.advance(1)
         const ready=performance.now()
         if(!r.draw(g,camera))throw Error("route draw failed")
         const end=performance.now()
         times.push(begin);ticks.push(ready-begin);encode.push(end-ready)
       }
       const bytes=wasm.memory.buffer.byteLength
       return {samples,digest,repeat:g.digest(),bytes,ticks,encode,
               intervals:times.slice(1).map((v,i)=>v-times[i])}
     }
     window.outfits=async(tick,shot,all)=>{
       const costs=[]
       while(g.tick()<tick){
         const n=g.tick(),t=performance.now()
         g.advance(1)
         costs.push(performance.now()-t)
         if(g.tick()!==n+1)throw Error("stopped at tick "+n)
       }
       if(g.tick()!==tick)throw Error("unexpected sample time")
       const before=g.digest()
       const passive=JSON.parse(g.ledger()).passive
       const channels=passive.extensions.cloth.channels
       if(channels.garments.tick!==tick||channels.deformation.tick!==tick)throw Error("stale cloth")
       const data=words(channels.garments)
       if(data.length!==240*36)throw Error("incomplete garment packet")
       const rows=Array.from({length:240},(_,i)=>{
         const v=data.subarray(i*36,i*36+36)
         const actor=byKey.get(v[11]+v[34]*65536)
         if(!actor||v[3]!==tick)throw Error("missing actor "+i)
         return {actor,root:[...v.slice(0,3)],back:rotate([0,0,1],v.slice(4,8)),slot:i}
       })
       if(new Set(rows.map(row=>row.actor.entityKey)).size!==240)throw Error("duplicate garment")
       if(!selected){
         const riders=rows.filter(r=>r.actor.kind==="human"&&r.actor.partner)
         const radius=({root:r})=>Math.hypot(r[0],r[2])
         selected=riders.sort((a,b)=>radius(b)-radius(a))[0].actor.entity
       }
       const pilot=rows.find(r=>r.actor.entity===selected)
       const mount=rows.find(r=>r.actor.entity===pilot.actor.partner)
       const x=pilot.root,back=rotate([0,0,-1],passive.poses[pilot.actor.entity].rotation)
       const side=cross([0,1,0],back)
       const camera=shot==="rider"?{
         eye:add(add(add(x,scale(back,3.4)),scale(side,1.8)),[0,.56,0]),
         target:add(x,[0,-.54,0]),fov:41
       }:shot==="standard"?{
         eye:add(posts[0],[2.4,3.45,5.7]),target:add(posts[0],[0,2.38,0]),fov:43
       }:{eye:[0,71,68],target:[0,1,0],fov:60}
       await draw({...camera,alpha:1,audit:true,jitter:false,cut:true,seconds:tick/60},3)
       const presentation=JSON.parse(r.report()),cast=presentation.cast
       const counts=[0,0,0],motifs=[]
       const passes=presentation.extensions.packages.flatMap(x=>x.passes)
       const standard=passes.find(x=>x.name==="plugin.cloth.surfaceDraw")
       const wardrobe=passes.find(x=>x.name==="plugin.cloth.garmentDraw")
       const checks=[[standard,4,384],[wardrobe,240,240*216]]
       for(const [pass,n,total] of checks){
          if(!pass?.executed||pass.submittedInstances!==n||pass.submittedVertices!==total||pass.ignoredTailBytes)
            throw Error("draw range "+JSON.stringify(pass))
       }
       const range=await r.extensionData("cloth","chunks",0,0,16,1)
       const drawWords=new Uint32Array(range.buffer,range.byteOffset,4)
       if(!drawWords.every((v,k)=>v===k*256))throw Error("missing live ranges")
       const submit={standard:standard.submittedVertices,garment:wardrobe.submittedVertices,ranges:[...drawWords]}
       const recorded=new Uint32Array(words(channels.emblems).buffer)
       const live=await r.extensionData("cloth","prints",0,0,576,1)
       const printed=new Uint32Array(live.buffer,live.byteOffset,144)
       if(recorded.length!==144||!recorded.every((x,k)=>x===printed[k]))
         throw Error("missing printed standards")
       for(let i=0;i<4;i++)if(printed[36*i]!==tick||printed[36*i+3]!==1||
            !printed.subarray(36*i+4,36*i+36).some(Boolean))
         throw Error("blank emblem "+i)
       const inks=new Set()
       for(let i=0;i<4;i++)inks.add(printed.slice(36*i+4,36*i+36).join(","))
       if(inks.size!==4)throw Error("duplicated emblem")
       submit.distinct=inks.size
       let peak=0
       for(let start=0;start<240;start+=5){
         const b=await r.extensionData("cloth","drape",start*1600,0,8000,1)
         const drape=new Float32Array(b.buffer,b.byteOffset,2000)
         for(let j=0;j<5;j++){
           const data=drape.subarray(j*400,j*400+400)
           const id=rows[start+j].actor.entityKey
           if(data[0]!==tick||data[4]+65536*data[7]!==id||!data.every(Number.isFinite))
             throw Error("GPU garment mismatch "+(start+j))
           counts[data[1]]++
           for(let q=8;q<204;q+=4)
             peak=Math.max(peak,distance(data.slice(q,q+3),data.slice(q+196,q+199)))
         }
       }
       for(let i=0;i<4;i++){
         const b=await r.extensionData("cloth","mapped",i*22016,0,16,1)
         const header=new Float32Array(b.buffer,b.byteOffset,4)
         if(header[0]!==tick)throw Error("stale live standard")
         motifs.push(header[3])
       }
       const inspect=all?[[1,100],[101,200],[10001,10200]]:
         [[pilot.actor.tag,pilot.actor.tag],[mount.actor.tag,mount.actor.tag]]
       let count=0,error=0,joints=0
       for(const [low,high] of inspect){
         const obs=await r.diagnosticFrame(g,JSON.stringify({low,high,passes:["ids"],overlays:[]}))
         const {pose}=JSON.parse(obs.report)
         if(pose.jointRowsOmitted)throw Error("partial palette readback")
         joints+=pose.joints.length
         const points=new Map(pose.joints.map(j=>[j.tag+"."+j.node,j.world]))
         for(const {actor,root} of rows){
           if(actor.tag<low||actor.tag>high)continue
           const pivot=points.get(actor.tag+"."+actor.node)
           const placed=passive.poses[actor.entity]
           if(!pivot||!placed)throw Error("joint absent on "+actor.entity)
           error=Math.max(error,distance(root,add(pivot,rotate(actor.offset,placed.rotation))))
           count++
         }
       }
       if(g.digest()!==before)throw Error("render changed simulation")
       return {tick,shot,submit,digest:before,selected,pilot:pilot.root,peak,counts,motifs:motifs.sort(),count,error,
          people:cast.soldiers,mounts:cast.mounts,seat:cast.seatDriftM,joints,costs,
          device:presentation.device,browser:navigator.userAgent}
     }
   },proof)
   const at=(tick,shot,all)=>page.evaluate(([t,s,a])=>outfits(t,s,a),[tick,shot,all])
   const results=[]
   let saved
   for(const [tick,shot,all] of [[1,"overview",true],[8,"rider",false],[35,"standard",false],
                            [70,"rider",false],[120,"return",true]]){
     const row=await at(tick,shot,all)
     assert.equal(row.digest,proof.frames[tick])
     assert.equal(row.people,200)
     assert.equal(row.mounts,40)
     assert.equal(row.count,all?240:2)
     assert.equal(row.counts.reduce((x,y)=>x+y),240)
     assert.ok(row.error<.00005,"Garment anchor error "+row.error)
     assert.ok(row.seat<.001)
     assert.deepEqual(row.motifs,[3,4,5,6])
     console.log(mode,tick,shot,row.counts,row.count,row.error,row.peak)
     await page.screenshot({path:path.join(dir,mode+"-"+shot+"-"+tick+".png")})
     if(tick===8)saved=await page.evaluate(()=>g.save())
     if(tick===35){
       const shifted=await at(tick,"rider",true)
       assert.equal(shifted.digest,row.digest)
       assert.equal(shifted.count,240)
       assert.ok(shifted.error<.00005)
       results.push(shifted)
     }
     results.push(row)
   }
   await page.evaluate(x=>g.restore(x),saved)
   const resumed=await at(120,"return",true)
   assert.equal(resumed.digest,proof.frames[120])
   assert.ok(resumed.error<.00005)
   const track=await page.evaluate(()=>route())
   assert.equal(track.digest,proof.frames[120])
   assert.equal(track.repeat,track.digest)
   const switches=track.samples.filter((x,k)=>!k||x.tier!==track.samples[k-1].tier)
   console.log(mode,"changes",JSON.stringify(switches))
   assert.deepEqual(switches.map(x=>x.tier),[2,1,0,1,2])
   assert.ok(switches.slice(1).every(x=>x.blend<.1))
   // Travel of the mount itself can exceed 16 cm per tick. Bound cloth
   // motion relative to the pilot's authenticated moving pivot instead.
   assert.ok(track.samples.every(s=>Number.isFinite(s.peak)&&s.residual<.12))
   assert.ok(switches.slice(1).every(s=>s.residual<.05))
   const percentile=(a,q)=>[...a].sort((x,y)=>x-y)[Math.ceil(a.length*q)-1]
   const stats={p50:percentile(track.intervals,.5),over50:track.intervals.filter(x=>x>50).length,
     over100:track.intervals.filter(x=>x>100).length,count:track.intervals.length,tick:percentile(track.ticks,.95),p95:percentile(track.intervals,.95),
     p99:percentile(track.intervals,.99),encode:percentile(track.encode,.95),bytes:track.bytes,
     travel:Math.max(...track.samples.map(s=>s.peak)),local:Math.max(...track.samples.map(s=>s.residual)),
     switches:switches.map(s=>s.tick)}
   const within={tick:stats.tick<=(compact?5:3),frame95:stats.p95<=(compact?35:18),
      frame99:stats.p99<=(compact?50:25),wasm:stats.bytes<=(compact?128:192)*1048576}
   console.log(mode,"tracked",JSON.stringify({stats,within}))
   report.profiles[mode]={width,height,results,restore:resumed.digest,track,stats,within}
   await writeFile(path.join(dir,"browser.json"),JSON.stringify(report,null,2)+"\n")
 },{root:game.dist,client,content:client,width,height,compact})
}
assert.deepEqual(report.profiles.standard.track.samples.map(s=>s.count),report.profiles.compact.track.samples.map(s=>s.count))
