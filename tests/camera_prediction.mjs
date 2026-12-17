// Isolated before/after on exact requests from the live inspection trace.
// Read no future pose. Restore the independent authoritative game recording
// for a separate coarse-cadence sample with digest checks and paired masks.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {fixture} from './harness.mjs'

// node tests/camera_prediction.mjs EXPORT ORIGINAL_FOLLOW PLAN OUTPUT PROFILE
// The prior capture must use the baseline arm. Each timing request is solved
// first without prediction, then with the configured lead, also with explicit 0.
const [dir,source,recipe,out,profile]=process.argv.slice(2)
assert.ok(['standard','compact'].includes(profile))
const read=f=>JSON.parse(fs.readFileSync(f))
const put=(name,data)=>fs.writeFileSync(out+'/'+name+'.json',JSON.stringify(data,null,2)+'\n')
const sha=f=>createHash('sha256').update(fs.readFileSync(f)).digest('hex')
const plan=read(recipe)
const previous=source+'/live-'+profile+'/frames.json'
const frames=read(previous).map(({tick,presented,cameraArm:r})=>({
 tick,seconds:(tick+presented.alpha)/60,request:r.requested,length:r.length,fov:r.resolved.fov
}))
const manifest=read(dir+'/manifest.json')
const root=path.resolve(dir,'app-'+manifest.build)
assert.equal(plan.build,read(source+'/live-'+profile+'/summary.json').build)
for (const name of ['player.js','player_bg.wasm','world.json','orders.psbc','scenery.json','scenery/foundation.mesh']) {
 assert.equal(sha(path.join(root,name)),manifest.files[name].sha256)
}
fs.mkdirSync(out,{recursive:true})
await fixture(async(page,errors)=>{
 const timing=await page.evaluate(async({frames,record,blockers,subjects,lead})=>{
   const {CameraController}=await import('./player.js')
   const bytes=new Uint8Array(await (await fetch('./scenery/foundation.mesh')).arrayBuffer())
   for(const p of meta.pages)if(p.id!==0)await load(p.id)
   g.restore(record)
   const isBlocker=new Set(blockers),isSubject=new Set(subjects)
   const players=Array.from({length:3},()=>new CameraController(g,r,bytes))
   const req=(camera,horizon)=>JSON.stringify({...camera,arm:{...camera.arm,lookAhead:horizon}})
   const pose=frames.map(f=>[undefined,lead,0].map(t=>req(f.request,t)))
   const startTick=g.tick(),state=g.save(),gameLens=g.game_camera(1),digest=g.digest()
   const out=[]
   for(let i=0;i<frames.length;i++){
     const {tick,seconds}=frames[i]
     const raw=players.map((c,j)=>c.solve(g,r,pose[i][j],seconds,i===0))
     if(raw[0]!==raw[2])throw Error('zero horizon changed '+i)
     out.push({tick,seconds,before:JSON.parse(raw[0]),after:JSON.parse(raw[1])})
   }
   const repeats=[]
   for(let round=0;round<6;round++){
     const ms=[[],[]]
     let sum=0
     // Reverse the call order every round and keep the output live.
     for(let i=0;i<frames.length;i++){
       for(const j of round%2?[1,0]:[0,1]){
         const start=performance.now()
         const sample=JSON.parse(players[j].solve(g,r,pose[i][j],frames[i].seconds,i===0))
         ms[j].push(performance.now()-start)
         sum+=sample.length
       }
     }
     repeats.push({ms,sum})
   }
   if(g.save()!==state||gameLens!==g.game_camera(1)||digest!==g.digest()||startTick!==g.tick())throw Error('Simulation changed')
   window.check=async({tick,camera,digest},i)=>{
     if(g.tick()>tick)g.seek(tick)
     else if(g.tick()<tick)g.advance(tick-g.tick())
     if(g.tick()!==tick||g.digest()!==digest)throw Error('Replay mismatch '+tick)
     const state=g.save()
     const controls=players.slice(0,2).map((c,j)=>JSON.parse(c.solve(g,r,req(camera,j?lead:undefined),tick/60,i===0)))
     const pair=[]
     for(const sample of controls) {
       const lens={...sample.resolved,seconds:tick/60,alpha:1,cut:true}
       await draw({...lens,jitter:false,debug:4})
       const ids=await r.objectIds()
       const [w,h]=JSON.parse(r.report()).internal
       if(ids.length!==w*h)throw Error('Mask shape')
       const mask={blocker:0,blockerCenter:0,subject:0,subjectEdge:0}
       for(let k=0;k<ids.length;k++){
         if(!isBlocker.has(ids[k])&&!isSubject.has(ids[k]))continue
         const x=k%w,y=Math.floor(k/w)
         if(isBlocker.has(ids[k])){
           mask.blocker++
           if(x>=w/4&&x<3*w/4&&y>=Math.floor(h/4)&&y<Math.floor(3*h/4))mask.blockerCenter++
         }else{
           mask.subject++
           if(!x||x===w-1||!y||y===h-1)mask.subjectEdge++
         }
       }
       pair.push({lens,sample,mask})
     }
     if(state!==g.save()||digest!==g.digest()||tick!==g.tick())throw Error('Draw changed game state')
     return {tick,digest,before:pair[0],after:pair[1]}
   }
   window.clean=()=>players.forEach(c=>c.free())
   return {frames:out,repeats,startTick,digest,size:JSON.parse(r.report()).internal,profile:JSON.parse(r.report()).profile}
 },{frames,record:plan.record,blockers:plan.blockers,subjects:plan.subjects,lead:plan.lookAhead??0.24})
 put('timing',timing)
 const visuals=[]
 for(const [i,s] of plan.samples.entries()){
   if(plan.endTick!==undefined&&s.tick>plan.endTick)break
   const row=await page.evaluate(([s,i])=>window.check(s,i),[s,i])
   visuals.push(row)
   if(plan.capture?.includes(s.tick)){
     for(const side of ['before','after']){
       await page.evaluate(async lens=>{await draw({...lens,jitter:true},4);await new Promise(requestAnimationFrame)},row[side].lens)
       await page.screenshot({path:out+'/'+s.tick+'-'+side+'.png'})
     }
   }
 }
 assert.ok(visuals.length)
 put('visuals',visuals)
 await page.evaluate(()=>window.clean())
 assert.deepEqual(errors,[])
 assert.equal(timing.profile,profile)
 const peak=(items,f)=>Math.max(...items.slice(1).map((r,i)=>f(items[i])-f(r)))
 const stat=side=>({
   peak:peak(timing.frames,v=>v[side].length),
   peakFov:peak(timing.frames,v=>-v[side].resolved.fov),
   applied:timing.frames.filter(r=>r[side].anticipation?.applied).length,
   p95:timing.repeats.map(t=>t.ms[side==='before'?0:1].sort((a,b)=>a-b)[Math.floor(frames.length*.95)]),
 })
 const summary={build:manifest.build,profile,sourceBuild:plan.build,requests:sha(previous),frames:frames.length,
   err:Math.max(...frames.map((f,i)=>Math.abs(f.length-timing.frames[i].before.length))),
   fovErr:Math.max(...frames.map((f,i)=>Math.abs(f.fov-timing.frames[i].before.resolved.fov))),
   before:stat('before'),after:stat('after'),visualFrames:visuals.length,errors}
 console.log(JSON.stringify(summary))
 put('summary',summary)
 assert.ok(summary.err<1e-4&&summary.fovErr<1e-4)
 assert.ok(summary.after.peak<=(plan.maxPeakRatio??1)*summary.before.peak)
 for(const {before,after} of timing.frames){
   assert.deepEqual(before.hit,after.hit)
   assert.deepEqual(before.geometry,after.geometry)
   assert.ok(!before.anticipation&&after.anticipation)
   assert.ok(after.framing.fit&&!after.geometry.boundsFallback)
   if(after.hit)assert.ok(after.length<=after.hit.distance)
   if(['heading','reset','stationary'].includes(after.anticipation.reason))assert.ok(!after.anticipation.applied)
 }
},{root,width:768,height:450,compact:profile==='compact',content:'.',client:'.'})
