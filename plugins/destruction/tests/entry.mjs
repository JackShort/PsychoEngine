// Check event-keyed GPU droplet admission and sample the first dry
// particle. This readback does not depend on the simulation's trajectory.
import {replay} from "../../../tools/deliver.mjs"
import assert from "node:assert/strict"
import {join} from "node:path"
import {readFile,writeFile} from "node:fs/promises"

const root=process.argv[2],names=process.argv.length>3?process.argv.slice(3):["coast","builtin","weight"]
const result={}
for(const compact of [false,true]){
  const profile=compact?"compact":"standard",runs={}
  for(const name of names){
    const path=join(root,name)
    const route=JSON.parse(await readFile(join(path,"route.json"),"utf8"))
    const expected=route.checkpoints.at(-1).state
    const rows=await replay(path,{compact,
       select:e=>route.options.captures.includes(e.tick),
       readback:async()=>{
         const read=async(key,x,size)=>(await r.extensionData("destruction",key,x,0,size,1)).buffer
         const counts=new Uint32Array(await read("statistics",0,2048))
         const report={}
         for(let j=0;j<counts.length;j+=8){
            if(counts[j+4]===0)continue
            const id=counts[j+7],i=(j/8)
            const chip=new Float32Array(await read("chips",i*32*80,80))
            const packet=new Float32Array(await read("sources",i*128,128))
            report[id]={admit:counts[j+5],alive:counts[j],landed:counts[j+1],cues:counts[j+3],
                        first:[...chip.slice(0,4)],marker:packet[24],drift:[packet[25],0,packet[26]]}
         }
         return report
       },
       check:({resources,tick,state})=>{
          assert.equal(state.water,name==="builtin"?"bay":"ocean")
          if(tick===43){
             const head=resources[expected.spray[0].id]
             assert.ok(head.alive>0&&head.cues===0)
          }
          for(const drop of expected.spray){
            const current=resources[drop.id]
            if(tick<drop.tick||tick>drop.tick+34){
               assert.equal(current,undefined,"future or retired droplet")
               continue
            }
            assert.ok(current)
            assert.equal(current.admit,compact?Math.ceil(drop.droplets/2):drop.droplets)
            assert.equal(current.cues,0,"droplet misidentified as a solid landing")
            assert.equal(current.marker,-1)
            if(name!=="builtin")assert.deepEqual(current.drift,drop.drift)
          }
       }
    })
    runs[name]=rows.map(({resources,tick})=>[tick,resources[expected.dust.id]?.first])
    console.log(profile,name,rows.length,"matching checkpoints",expected.spray.length,"pressure entries")
  }
  let checks=0,worst=0
  if(runs.coast&&runs.builtin){
    for(const [tick,chip] of runs.coast){
       if(tick<6||tick>31)continue
       const control=runs.builtin.find(([t])=>tick===t)[1]
       assert.ok(chip[3]>0&&control[3]>0)
       const h=.5*((tick-5)/60)**2
       const measured=chip.slice(0,3).map((v,k)=>v-control[k])
       const delta=Math.hypot(measured[0]-h,measured[1],measured[2]+.75*h)
       assert.ok(delta<.00001,"Incorrect XZ displacement at "+tick+" ("+delta+")")
       worst=Math.max(delta,worst);checks++
    }
    assert.ok(checks>=6)
    console.log(profile,checks,"paired GPU gust measurements, peak error",worst,"m")
  }
  result[profile]={checks,worst,runs}
}
await writeFile(join(root,names.join("-")+".json"),JSON.stringify(result,null,2)+"\n")
