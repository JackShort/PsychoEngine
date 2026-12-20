// Compare handoff and presentation from the same exported game.
import {readFileSync,writeFileSync} from "node:fs"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const folder=resolve(process.argv[2])
const read=name=>JSON.parse(readFileSync(resolve(folder,name+".json")))
const report=read("author"),rec=read("recording"),expected=read("measures")
const client="app-"+report.build
await fixture(async(page,errors)=>{
 const captures=[]
 await page.evaluate(async rec=>{
   for(const p of meta.pages.slice(1))await load(p.id)
   g.reset(rec.seed,rec.seat)
   for(const c of rec.inputs)g.command(JSON.stringify(c))
 },rec)
 for(const t of [1,60,61,120,180,240]){
   const sample=await page.evaluate(async t=>{
      g.advance(t-g.tick())
      const before=g.digest()
      const p=JSON.parse(g.ledger()).play
      const v=p.extensions.vehicles.components.tug
      const camera=JSON.parse(g.hud()).play.camera
      await draw({...camera,cut:true,seconds:t/60,alpha:1},16)
      let amber=0
      if(t===60||t===61){
         const pixels=await r.linearPixels(560,100,480,500)
         for(let i=0;i<pixels.length;i+=3){
            const red=pixels[i],green=pixels[i+1],blue=pixels[i+2]
            if(red>1.6*green&&green>1.8*blue&&red>.025)amber++
         }
      }
      return {tick:g.tick(),before,frame:r.frame_number(),digest:g.digest(),amber,attached:p.poses.attachedPod.visible,
        tug:p.physics.bodies.tug.pose,pod:p.physics.bodies.drivePod.pose,display:t<61?p.poses.attachedPod:p.poses.drivePod,
        mount:v.Parts.point[0],force:v.Parts.force[0],events:v.Vehicle.events.slice(0,v.Vehicle.sequence),
        mass:v.Mass.current,part:v.Parts.ids[0],connection:v.Parts.active}
   },t)
   assert.equal(sample.before,sample.digest)
   assert.equal(sample.tick,t)
   assert.equal(sample.pod.enabled,t>=61)
   assert.equal(sample.attached,t<61)
   if(t===60||t===61)assert(sample.amber>1200,"Missing rendered pod at "+t+" ("+sample.amber+" pixels)")
   assert.equal(sample.mass[0],t>=61?900:1000)
   if(t<61){
     assert(Math.abs(Math.hypot(...sample.force)-500)<.001)
     assert(Math.hypot(...sample.display.translation.map((x,i)=>x-sample.mount[i]))<.00001)
   }else{
     assert.deepEqual(sample.force,[0,0,0])
     assert.deepEqual(sample.events,[[1,4,sample.part,61]])
     assert.deepEqual(sample.display.translation,sample.pod.translation)
   }
   if(t===61||t===60){
      const row=expected[t===61?"after":"before"]
      assert.deepEqual(sample.tug.translation.map(Math.fround),row.tug.translation.map(Math.fround))
   }
   captures.push(sample)
   await page.screenshot({path:resolve(folder,"pod-"+t+".png")})
 }
 assert.equal(captures.at(-1).digest,rec.digest)
 assert.deepEqual(errors,[])
 writeFileSync(resolve(folder,"captures.json"),JSON.stringify({build:report.build,
        browser:page.context().browser().version(),captures},null,2)+"\n")
 console.log("Matched six camera samples and detached pose",rec.digest)
},{root:report.export,client,content:client,width:1120,height:700,compact:false})
