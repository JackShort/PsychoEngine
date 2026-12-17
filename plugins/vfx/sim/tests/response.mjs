// Replay an actual queuedEvent through authoring and fresh simulation memories.
// Birth, contact and death target one emitter. Their child ordinal and
// sibling index diverge even when all groups have two children.
import assert from "node:assert/strict"
import {compiler} from "./native-lights.mjs"

export function verify(cookFile,host,key){
  const cook=compiler(cookFile)
  const effect={schema:1,id:"wave",seed:91,
    params:{reach:{type:"number",default:1,min:0,max:5,affects:"new"}},
    modules:[{id:"impact",version:1,stage:"particleEvent",
      inputs:{distance:{param:"reach"}},
      attributes:{tags:{type:"vec4",initial:[0,0,0,0],slot:0}},
      source:`function impact(p,inputs,dt){
        const offset=vec3(p.eventIndex,p.eventKind,p.birthRandom.x)
        const tags=vec4(p.eventTick,p.eventOrdinal,p.eventParent,p.eventCount)
        return {position:p.eventPosition+offset*inputs.distance,velocity:p.velocity+p.eventNormal,tags}
      }`,
      writes:["position","velocity","tags"]}],
    emitters:[
      {id:"drop",capacity:1,spawn:{bursts:[{time:0,count:1}]},shape:{type:"point",at:[0,.05,0]},
       init:{life:1,velocity:[0,-6,0]},update:[{id:"ground",type:"collide",surface:"plane"}],
       events:["birth","firstContact","contact","death"].map(on=>({on,emit:"child",inherit:.5,count:2})),
       render:[{type:"sprite"}]},
      {id:"child",capacity:16,spawn:{eventOnly:true,modules:[{id:"respond",module:"impact"}]},
       init:{life:1},render:[{type:"sprite",blend:"add"}]}]}
  const {plan,report}=cook(effect)
  const sim=host(plan),seed=27
  const {handle,status}=sim.step(1,"play",{request:1,seed})
  assert.equal(status,1)
  const emitter=key("child")
  assert.equal(sim.step(1,"burst",{handle,emitter,count:1,request:2}).status,4)
  sim.step(1)
  const first=sim.step(1,"queuedEvent",{index:0})
  assert.equal(first.kind,3)
  const check=(player,t,start,event,reach)=>{
    for(let eventIndex=0;eventIndex<event.count;eventIndex++){
      const ordinal=start+eventIndex
      const row=player.step(t,"particle",{emitter,index:ordinal})
      assert.equal(row.ordinal,ordinal)
      assert.equal(row.parent,event.parent)
      assert.equal(row.born,t)
      assert.deepEqual(row.attributes,[event.emittedTick,event.ordinal,event.parent,event.count])
      const expected=report.digest
      const {birthSample}=cook(effect,"previewBirth",{event,eventIndex,ordinal,seed,expected,
        emitter:"child",params:{reach}}).report
      for(const k of ["position","previous","velocity","tint"])
        assert.deepEqual(row[k],birthSample.result[k])
      assert.deepEqual(row.attributes,birthSample.result.lanes)
    }
  }
  sim.step(2)
  check(sim,2,0,first,1)
  assert.equal(sim.step(2,"stats",{emitter:key("drop")}).live,0)
  const pending=[0,1,2].map(index=>sim.step(2,"queuedEvent",{index}))
  assert.deepEqual(pending.map(g=>g.kind),[0,1,2])
  assert.equal(sim.step(3,"pause",{handle}).status,1)
  sim.step(3)
  const saved=sim.checkpoint
  const replay=host(plan)
  replay.restore(saved)
  for(const player of [sim,replay]){
    player.step(4)
    assert.equal(player.step(4,"stats",{emitter}).live,2)
    assert.equal(player.step(5,"set",{handle,param:key("reach"),value:[3,0,0,0]}).status,1)
    assert.equal(player.step(5,"resume",{handle}).status,1)
    const delayed=pending.map((event,index)=>{
      const current=player.step(4,"queuedEvent",{index})
      assert.deepEqual(current,{...event,tick:4})
      return current
    })
    player.step(5)
    delayed.forEach((event,j)=>check(player,5,2+2*j,event,3))
    assert.equal(player.step(5,"queuedEvent",{index:0}).groups,0)
    assert.equal(player.step(5,"stats",{emitter}).childBirths,8)
    assert.equal(player.step(5,"stats",{emitter}).customErrors,0)
    for(let tick=6;tick<=14;tick++)player.step(tick)
  }
  assert(sim.checkpoint.equals(replay.checkpoint))
  assert(sim.packet.equals(replay.packet))
  assert(sim.extra.equals(replay.extra))
  assert.equal(sim.checkpoint.length,403752)
  console.log(JSON.stringify({response:"group, child, paused event and restored replay",
    kinds:[first.kind,...pending.map(e=>e.kind)],children:8,restoredAfter:3,delivered:5,ticks:14,exact:true}))
}
