import {replay} from "../../../tools/deliver.mjs"
import {join} from "node:path"
import {readFile,writeFile} from "node:fs/promises"
import {createHash} from "node:crypto"
import assert from "node:assert/strict"
const folder=process.argv[2]
const png=async f=>createHash("sha256").update(await readFile(f)).digest("hex")
const grade={}
for(const compact of [false,true]){
 const profile=compact?"compact":"standard"
 const checks={}
 for(const label of ["core","active","removed"]){
   const root=join(folder,label)
   const rows=await replay(root,{
     compact,select:({tick})=>[8,18,68].includes(tick),
     readback:async()=>{
       const {extensions,effects,memoryEstimate}=JSON.parse(r.report())
       const s=effects.simulation
       const play=JSON.parse(g.ledger()).play
       const ids=Object.keys(play.physics.bodies)
       return {ids:ids.sort(),live:ids.filter(x=>play.physics.bodies[x].pose.enabled),
         packages:(extensions?.packages||[]).map(x=>x.id),
         passes:(extensions?.packages||[]).flatMap(x=>x.passes.filter(y=>y.executed).map(y=>y.name)),
         draws:(extensions?.packages||[]).flatMap(x=>x.passes.filter(y=>y.stage==="draw")
           .map(y=>({name:y.name,count:y.submittedInstances,tail:y.ignoredTailBytes}))),
         systems:Object.keys(play.extensions||{}),memoryEstimate,
         emitter:{capacity:s.capacity,count:s.modeled.submitted,source:s.modeled.sources[0]?.id}}
     },
     check:({resources:r},expected,opts)=>{
        assert.deepEqual(r.ids,opts.ids.slice().sort())
        assert.deepEqual(r.live.sort(),expected.owners)
        const packages=opts.active?["destruction"]:[]
        assert.deepEqual(r.packages,packages)
        assert.deepEqual(r.systems,packages)
        // One physical release first admits chip lanes on tick eight.
        const lanes=opts.active&&expected.tick>=8
        assert.equal(r.passes.length,opts.active?(lanes?3:1):0)
        assert.equal(r.draws.length,opts.active?2:0)
        if(opts.active)assert.equal(r.passes[0],"plugin.destruction.fragmentPose")
        for(const draw of r.draws){
          assert.equal(draw.count>0,lanes)
          assert.equal(draw.count%32,0)
          assert.equal(draw.tail,0)
        }
        assert.equal(r.emitter.capacity,42)
        assert.equal(r.emitter.source,"forge")
     }
   })
   assert.ok(rows.at(-1).resources.emitter.count>rows[0].resources.emitter.count)
   checks[label]={ticks:rows.length,simulated:rows.map(r=>r.resources.emitter.count),digest:rows.at(-1).digest,scene:rows.at(-1).resources,hashes:[]}
   for(const r of rows)if(r.image)checks[label].hashes.push(await png(join(root,profile,r.image)))
 }
 assert.deepEqual(checks.core,checks.removed)
 assert.notDeepEqual(checks.active.hashes,checks.core.hashes)
 grade[profile]=checks
 console.log(profile,"same images, memory and digest after removal",checks.removed.digest)
}
await writeFile(join(folder,"browser.json"),JSON.stringify(grade,null,2)+"\n")
