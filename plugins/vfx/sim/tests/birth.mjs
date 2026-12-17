// Every invocation gets fresh Wasm memory. Cooks and queries use their
// public packet layouts, including the trace produced by previewBirth.
import assert from "node:assert/strict"
import {compiler} from "./native-lights.mjs"

export function verify(cookFile,host,key){
  const cook=compiler(cookFile)
  const heat={type:"number",slot:0,min:0,max:1,initial:0}
  const effect={schema:1,id:"stream",seed:13,params:{span:{type:"number",default:1,min:.1,max:4,affects:"new"}},
    modules:[{id:"place",version:1,stage:"particleSpawn",attributes:{heat},
      inputs:{radius:{param:"span"}},
      source:"function place(p,inputs,dt){const heat=p.birthRandom.x; return {position:p.position+vec3(p.id,heat,0), size:inputs.radius,heat}}",
      writes:["position","size","heat"]}],
    emitters:[{id:"point",capacity:48,spawn:{rate:60,modules:[{id:"drop",module:"place"}]},
      shape:{type:"box",from:[-1,0,0],to:[1,2,3]},
      init:{life:.2},render:[{type:"ribbon",blend:"add"}]}]}
  const {plan}=cook(effect)
  const play=host(plan)
  const {handle,status}=play.step(1,"play",{request:1,seed:37})
  assert.equal(status,1)
  const sample=(player,t,index)=>player.step(t,"particle",{emitter:key("point"),index})
  function advance(player,t){
    if(t===9)assert.equal(player.step(t,"set",{handle,param:key("span"),value:[2,0,0,0]}).status,1)
    player.step(t)
    const count=player.step(t,"stats",{emitter:key("point")}).live
    const row=sample(player,t,count-1)
    assert.equal(row.ordinal,t-1)
    const params=t>=9?{span:2}:{span:1}
    const reference=cook(effect,"previewBirth",{emitter:"point",ordinal:row.ordinal,seed:37,params}).report.birthSample
    assert.deepEqual(row.position,reference.result.position)
    assert.deepEqual(row.previous,row.position)
    assert.deepEqual(row.origin,row.position)
    assert.equal(row.width,params.span)
    assert.equal(row.attributes[0],reference.trace[0].birthRandom[0])
    if(t===9)assert.equal(sample(player,t,0).width,1)
  }
  let saved
  for(let t=1;t<=24;t++){
    advance(play,t)
    if(t===7)saved=play.checkpoint
  }
  const again=host(plan)
  again.restore(saved)
  for(let t=8;t<=24;t++)advance(again,t)
  assert.equal(play.checkpoint.length,403752)
  assert(play.checkpoint.equals(again.checkpoint))
  assert(play.packet.equals(again.packet))
  assert(play.extra.equals(again.extra))
  console.log(JSON.stringify({birth:"trace, live edit and compaction",ticks:24,restoredAfter:7,exact:true}))
}
