// A part and a bond of the same material request different chip shapes.
// Compare the selected policies with the channel and actual GPU output.
import assert from "node:assert/strict"
import {readFile,writeFile} from "node:fs/promises"
import {join} from "node:path"
import {replay} from "../../../tools/deliver.mjs"

const folder=process.argv[2]
const route=JSON.parse(await readFile(join(folder,"route.json"),"utf8"))
const expected=route.checkpoints.at(-1).state.hits.filter(h=>h.alive>0)
const reports=[]
for(const compact of [false,true]){
 let lanes=0,seen=0
 const rows=await replay(folder,{
   compact,select:e=>route.options.captures.includes(e.tick),
   readback:async()=>{
     const raw=async(id,n)=>await r.extensionData("destruction",id,0,0,n,1)
     const stats=new Uint32Array((await raw("statistics",2048)).buffer)
     const inputs=new Float32Array((await raw("sources",384)).buffer)
     const chips=new Float32Array((await raw("chips",7680)).buffer)
     const out=[]
     for(let i=0;i<64;i++){
       const k=i*8
       if(!stats[k+4])continue
       const styles=[]
       for(let j=0;j<32;j++){
         const off=(i*32+j)*20
         if(chips[off+3]>0.)styles.push(chips[off+18])
       }
       const offset=i*32
       out.push({requested:stats[k+4],cap:stats[k+5],drawn:stats[k],source:stats[k+7],
          tint:Array.from(inputs.slice(offset+4,offset+7)),finish:Array.from(inputs.slice(offset+28,offset+32)),
          style:inputs[offset+7],styles})
     }
     return out
   },
   check:({tick,resources,state})=>{
      const active=expected.filter(h=>h.tick<=tick)
      assert.equal(resources.length,active.length)
      for(const h of active){
        const packet=resources.find(r=>r.source===h.source)
        assert.ok(packet)
        assert.equal(packet.requested,h.count)
        assert.equal(packet.style,h.style)
        assert.equal(packet.cap,compact?Math.ceil(h.count/2):h.count)
        assert.equal(packet.drawn,packet.cap)
        assert.deepEqual(packet.styles,new Array(packet.cap).fill(h.style))
        const expectedState=state.defaultStyle
        for(const [actual,base] of [[packet.tint,expectedState.color],[packet.finish,expectedState.finish]]){
           assert.equal(actual.length,base.length)
           assert.ok(actual.every((n,i)=>Math.abs(n-base[i])<1e-6))
        }
        seen++
        lanes+=packet.drawn
      }
   }
 })
 reports.push({compact,frames:rows.length,lanes,seen,final:rows.at(-1).digest})
 console.log(reports.at(-1))
}
assert.equal(reports[0].final,reports[1].final)
assert.equal(reports[0].seen,reports[1].seen)
assert.ok(reports[0].lanes>reports[1].lanes&&reports[1].lanes>0)
await writeFile(join(folder,"checks.json"),JSON.stringify(reports,null,2)+"\n")
