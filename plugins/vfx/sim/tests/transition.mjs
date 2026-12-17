// The isolated guest receives only the previous checkpoint and both immutable
// plans. No old channel, previous Wasm memory or additional command input.
import fs from "node:fs"
import assert from "node:assert/strict"
import {compiler} from "./native-lights.mjs"

export function verify(cookFile,host,key){
  const cook=compiler(cookFile)
  const original=JSON.parse(fs.readFileSync(new URL("../../presets/cooling-sparks.json",import.meta.url)))
  const next=structuredClone(original)
  original.emitters[0].render.push({type:"light",transport:"native",radius:2,lumens:1200})
  next.params.ambient={type:"number",min:0,max:1,default:.125}
  next.emitters.length=1
  next.modules.length=1
  next.emitters[0].capacity=6
  next.emitters[0].init.width={param:"ambient"}
  delete next.emitters[0].events
  const old=cook(original),fresh=cook(next)
  assert.equal(old.report.planVersion,4)
  assert.equal(fresh.report.planVersion,2)
  const prior=host(old.plan)
  const start={request:1,seed:3,position:[2,0,0]}
  const {handle}=prior.step(1,"play",start)
  for(let tick=1;tick<=17;tick++)prior.step(tick)
  assert.equal(prior.lamps.length,4*64)
  assert.equal(prior.step(17,"queuedEvent",{index:0}).count,2)
  const param=key("cooling")
  assert.equal(prior.step(17,"set",{handle,param,value:[3.25,0,0,0]}).status,1)
  assert.equal(prior.step(17,"pause",{handle}).status,1)
  const burst={handle,request:9,emitter:key("embers"),count:4}
  assert.equal(prior.step(17,"burst",burst).status,7)
  const snapshot=prior.checkpoint
  const outOfRange=structuredClone(next)
  outOfRange.params.cooling.max=2
  const renamed=structuredClone(next)
  renamed.id="different"
  const badMagic=Buffer.from(old.plan)
  badMagic[0]^=1
  for(const [input,previous,reason] of [
    [old.plan,null,1],
    [fresh.plan,old.plan.subarray(0,-4),2],
    [fresh.plan,badMagic,2],
    [cook(renamed).plan,old.plan,4],
    [cook(outOfRange).plan,old.plan,9],
  ]){
    const rejected=host(input,previous)
    rejected.restore(snapshot)
    const row=rejected.step(17,"reconfigure")
    assert.deepEqual([row.status,row.reason],[4,reason])
    if(reason===9)assert.deepEqual([row.failedHandle,row.failedKey],[handle,param])
    assert(rejected.checkpoint.equals(snapshot))
    assert.equal(rejected.packet,undefined)
  }
  const staged=host(fresh.plan,old.plan)
  staged.restore(snapshot)
  const result=staged.step(17,"reconfigure")
  assert.deepEqual(result,{status:1,reason:0,tick:17,failedHandle:0,failedKey:0,
    keptInstances:1,pausedInstances:1,keptParameters:1,initializedParameters:1,snappedParameters:0,
    clearedParticles:4,clearedGroups:1,clearedChildRequests:2,cancelledBursts:1,cancelledBirths:4})
  assert.equal(staged.packet,undefined)
  assert.equal(staged.lamps,undefined)
  const saved=staged.checkpoint
  function replay(){
    const migrated=host(fresh.plan),s=migrated.step
    migrated.restore(saved)
    const v=s(17,"inspect",{handle})
    assert.deepEqual([v.state,v.ageTicks,v.live,v.pending,v.position],[4,0,0,0,[2,0,0]])
    assert.equal(s(17,"value",{handle,param}).value[0],3.25)
    assert.equal(s(17,"value",{handle,param:key("ambient")}).value[0],.125)
    assert.equal(s(17,"queuedEvent",{index:0}).groups,0)
    const receipt=s(17,"receipt",{request:9})
    assert.deepEqual([receipt.status,receipt.appliedTick,receipt.dropped],[4,17,4])
    assert.equal(s(17,"burst",burst).status,2)
    assert.equal(s(17,"play",start).status,2)
    s(18)
    for(const stream of ["packet","extra","veils","lamps","display","sight"])assert.equal(migrated[stream].length,0)
    assert.equal(s(19,"resume",{handle}).status,1)
    s(19)
    assert.equal(migrated.packet.length,64)
    assert.equal(migrated.lamps.length,0)
    const child=s(19,"particle",{emitter:key("embers"),index:0})
    assert.deepEqual([child.handle,child.parent,child.born,child.width],[handle,0,19,.125])
    return migrated
  }
  const a=replay(),b=replay()
  assert(a.packet.equals(b.packet)&&a.checkpoint.equals(b.checkpoint))
  const program=structuredClone(next)
  program.emitters[0].presentation={version:1,stage:"presentation",id:"tilt",
    source:"function tilt(p,inputs,dt){return {rotation:inputs.angle}}",
    inputs:{angle:{param:"cooling"}},writes:["rotation"]}
  const active=cook(program)
  const stagedDisplay=host(active.plan,fresh.plan)
  stagedDisplay.restore(a.checkpoint)
  assert.equal(stagedDisplay.step(19,"reconfigure").status,1)
  assert.equal(stagedDisplay.display,undefined)
  const restored=host(active.plan)
  restored.restore(stagedDisplay.checkpoint)
  restored.step(20)
  assert.equal(restored.display.length,272)
  assert.equal(restored.display.readFloatLE(4),1)
  assert.equal(restored.display.readFloatLE(32),3.25)
  const disable=host(fresh.plan,active.plan)
  disable.restore(restored.checkpoint)
  assert.equal(disable.step(20,"reconfigure").status,1)
  disable.step(21)
  assert.equal(disable.display.length,0)
  console.log(JSON.stringify({reconfigure:result,replay:true,rejections:5}))
}
