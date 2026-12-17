// Replay the exported build in a real WebGPU browser, including pose swaps.
import {replay} from "../../../tools/deliver.mjs"
import assert from "node:assert/strict"
import {readFile} from "node:fs/promises"
import {join} from "node:path"

const folder=process.argv[2]
const options=JSON.parse(await readFile(join(folder,"route.json"),"utf8")).options
const profile=process.argv[3]||"both"
for(const compact of [false,true]){
 if(profile!=="both"&&compact!==(profile==="compact"))continue
 const rows=await replay(folder,{
   compact,select:item=>options.captures.includes(item.tick),
   readback:async ({ids,rays})=>{
      const play=JSON.parse(g.ledger()).play
      const data={}
      for(const id of ids){
        const actor=play.physics.bodies[id]
        if(actor.pose.enabled)data[id]=actor.pose
      }
      const graph=JSON.parse(r.report()).extensions?.passes
      if(!rays?.[g.tick()])return {bodies:data,graph}
      const picks={}
      const camera={...JSON.parse(g.hud()).play.camera,alpha:1,seconds:g.tick()/60}
      for(const [key,{query}] of Object.entries(rays[g.tick()])){
        if(query.type!=="ray")continue
        const {origin:eye,direction}=query,target=eye.map((x,i)=>x+direction[i])
        const probe={eye,target,alpha:1,seconds:camera.seconds,fov:32,cut:true,jitter:false}
        await draw({...probe,debug:4})
        const [w,h]=JSON.parse(r.report()).internal
        const map=await r.objectIds()
        const tag=map[Math.floor(h/2)*w+Math.floor(w/2)]
        await draw({...probe,debug:11})
        const depth=(await r.linearPixels(Math.floor(w/2),Math.floor(h/2),1,1))[0]
        picks[key]={tag,id:meta.labels[tag]??null,depth}
      }
      await draw({...camera,cut:true},2)
      return {bodies:data,graph,picks}
   },
   check:({resources,state},expected)=>{
     for(const [id,row] of Object.entries(expected.motion||{})){
        const seen=resources.bodies[id]
        for(const field of ["translation","rotation","velocity","angularVelocity"]){
           const error=Math.hypot(...row[field].map((x,i)=>x-seen[field][i]))
           assert.ok(error<.00001,field+" disagreement on "+id+" at "+expected.tick)
        }
     }
     if(options.rays?.[expected.tick]){
        const picks=resources.picks
        console.log(expected.tick,picks)
        for(const [name,{query,hits}] of Object.entries(expected.sensors)){
           if(query.type!=="ray")continue
           const hit=hits[0],pick=picks[name]
           assert.equal(pick.id,hit?.id??null,name+" visual ownership at "+expected.tick)
           if(hit)assert.ok(Math.abs(hit.distance-pick.depth)<.01,name+" visible face depth")
        }
     }
     if(expected.owners)assert.deepEqual(Object.keys(resources.bodies).sort(),expected.owners.slice().sort())
     if(Array.isArray(expected.state.events))assert.deepEqual(state.events.map(x=>x.id),expected.state.events.map(x=>x.id))
   }
 })
 console.log(compact?"Compact":"Standard",rows.length,"matching steps",
             rows.filter(x=>x.image).length,"screens",rows.at(-1).digest)
}
