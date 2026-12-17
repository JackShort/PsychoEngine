// Compare the public 48 kHz prediction with the independent WebGPU first
// crossing flag, at committed shutter close in both browser profiles.
import assert from "node:assert/strict"
import {replay} from "../../../tools/deliver.mjs"
import {readFile,writeFile} from "node:fs/promises"
import {join} from "node:path"

const folder=process.argv[2]
const route=JSON.parse(await readFile(join(folder,"route.json"),"utf8"))
const predicted=route.checkpoints.at(-1).state.predictions
const grades=[]
for(const compact of [false,true]){
 let checks=0
 const rows=await replay(folder,{
   compact,
   select:e=>route.options.captures.includes(e.tick),
   readback:async()=>{
      const bins=new Uint32Array((await r.extensionData("destruction","statistics",0,0,2048,1)).buffer)
      const observed={}
      for(let k=0;k<bins.length;k+=8){
         if(!bins[k+4])continue
         const id=bins[k+7]
         observed[id]={admitted:bins[k+5],alive:bins[k],landed:bins[k+1],attributed:bins[k+3]}
      }
      return observed
   },
   check:({resources,tick,state},expected)=>{
      assert.deepEqual(state.heard,expected.state.heard)
      for(const p of predicted){
         const seen=resources[p.source]
         if(tick<3||tick>=146||tick>=6&&p.sequence===1){
            assert.equal(seen,undefined,"retired, future or expired emitter")
            continue
         }
         if(tick>99)continue
         assert.equal(seen.admitted,compact?Math.ceil(p.admitted/2):p.admitted)
         const count=p.offsets.filter(n=>n+3*800<=tick*800).length
         assert.equal(seen.attributed,count,"source "+p.sequence+" at tick "+tick)
         assert.ok(seen.landed>=count&&seen.alive>=seen.landed)
         checks++
      }
   }
 })
 const heard=rows.at(-1).state.heard
 assert.equal(heard.length,4)
 grades.push({compact,checks,final:rows.at(-1).digest,matchingTicks:rows.length,
              samplePositions:heard.map(x=>x.sample)})
 console.log(grades.at(-1))
}
assert.equal(grades[0].final,grades[1].final)
await writeFile(join(folder,"checks.json"),JSON.stringify(grades,null,2)+"\n")
