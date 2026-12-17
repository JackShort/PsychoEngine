// Exported-player check. Compare a committed-prefix draw with a pre-upgrade
// control prepared from the same source. The optional second path is trusted.
import assert from "node:assert/strict"
import {readFile,writeFile} from "node:fs/promises"
import {join} from "node:path"
import {createHash} from "node:crypto"
import {replay} from "../../../tools/deliver.mjs"
const [test,control]=process.argv.slice(2)
const sha=bytes=>createHash("sha256").update(bytes).digest("hex")
async function run(folder,compact,prefix){
 const route=JSON.parse(await readFile(join(folder,"route.json"),"utf8"))
 const label=compact?"compact":"standard"
 const receipt=[]
 const rows=await replay(folder,{
   compact,select:r=>route.options.captures.includes(r.tick),
   readback:async({ids})=>{
     const {extensions}=JSON.parse(r.report())
     const [a]=extensions.packages
     const draws=a.passes.filter(x=>x.stage==="draw")
     const s=JSON.parse(g.ledger()).play
     const body={}
     for(const id of ids||[]){
       const pose=s.physics.bodies[id].pose
       if(pose.enabled)body[id]=pose
     }
     const stats=new Uint32Array((await r.extensionData("destruction","statistics",0,0,2048,1)).buffer)
     const live=[]
     for(let i=0;i<64;i++){
       const a=i*8
       if(stats[a+4])live.push({slot:i,count:stats[a+5],source:stats[a+7]})
     }
     return {draws,body,live}
   },
   check:({tick,resources},expected)=>{
     const {draws,body,live}=resources
     assert.deepEqual(draws.map(x=>x.name),["plugin.destruction.fragmentShade","plugin.destruction.fragmentDraw"])
     for(const [id,row] of Object.entries(expected.motion||{})){
       const pose=body[id]
       for(const field of ["translation","rotation","velocity","angularVelocity"]){
         assert.ok(Math.hypot(...row[field].map((v,i)=>v-pose[field][i]))<1e-5,field+" "+id)
       }
     }
     if(expected.owners)assert.deepEqual(Object.keys(body).sort(),expected.owners.slice().sort())
     const instances=draws[0].submittedInstances
     for(const row of draws){
       assert.equal(row.executed,instances>0)
       assert.equal(row.submittedInstances,instances)
       if(prefix){
         assert.equal(row.instanceRows.stride,4)
         assert.equal(row.ignoredTailBytes,0)
         assert.ok(0<=instances&&instances<=2048&&instances%32===0)
       }else assert.equal(instances,2048)
     }
     // One source owns 32 stable shader lanes. Fully expired records can
     // still be committed during the last interpolation interval.
     assert.ok(live.every(x=>x.slot*32<instances))
     receipt.push({tick,instances,vertices:42*instances,live})
   }
 })
 const frames=[]
 for(const [i,row] of rows.entries()){
   const hash=row.image?sha(await readFile(join(folder,label,row.image))):null
   frames.push({...receipt[i],hash,digest:row.digest})
 }
 const sum=frames.reduce((a,b)=>a+b.vertices,0)
 return {frames,vertices:sum,maximum:frames.length*2048*42,saved:1-sum/(frames.length*2048*42)}
}
const results={}
for(const compact of [false,true]){
 const label=compact?"compact":"standard"
 const before=control?await run(control,compact,false):null
 const after=await run(test,compact,true)
 assert.ok(after.frames.some(r=>r.instances===0)&&after.frames.some(r=>r.instances>0))
 if(before){
   const identity=rows=>rows.frames.map(({tick,digest,hash,live})=>({tick,digest,hash,live}))
   assert.deepEqual(identity(after),identity(before))
 }
 results[label]={...after,controlMatched:!!before}
 console.log(label,after.frames.length,"matching checkpoints, vertex reduction",Math.round(10000*after.saved)/100+"%")
}
await writeFile(join(test,"submissions.json"),JSON.stringify(results,null,2)+"\n")
