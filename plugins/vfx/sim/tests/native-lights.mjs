// Exercise both actual Wasm ABIs. check.mjs provides an isolated instance per
// invocation and copies exactly the declared checkpoint between calls.
import fs from "node:fs"
import assert from "node:assert/strict"

export function compiler(cookFile) {
  const module=new WebAssembly.Module(fs.readFileSync(cookFile))
  function cook(effect,method="create",args={}){
    const guest=new WebAssembly.Instance(module).exports
    const input=Buffer.from(JSON.stringify({version:1,method,args:{effect,...args},files:[]}))
    const n=input.length+4,ptr=guest.alloc(n)
    const packet=Buffer.from(guest.memory.buffer,ptr,n)
    packet.writeUInt32LE(input.length)
    packet.set(input,4)
    const out=guest.cook(ptr,n)
    const response=Buffer.from(guest.memory.buffer,Number(out & 0xffffffffn),Number(out>>32n))
    let start=response.readUInt32LE()+4
    const meta=JSON.parse(response.subarray(4,start))
    if(meta.error)throw Error(meta.error)
    for(const file of meta.files){
      if(file.id==="config")return {plan:Buffer.from(response.subarray(start,start+file.bytes)),report:meta.report}
      start+=file.bytes
    }
    assert.fail("missing config")
  }
  return cook
}

export function verify(cookFile,host,key) {
  const cook=compiler(cookFile)
  const lamp={type:"light",transport:"native",lumens:1200,radius:4,priority:20,scattering:.25}
  const emitter=(id,count,...render)=>({id,capacity:count,spawn:{bursts:[{time:0,count}]},
    init:{life:1,velocity:[6,0,0],tint:[1,.25,.5,.5]},render})
  const effect=(...emitters)=>({schema:1,id:"torches",emitters})
  const solo=r=>effect(emitter("solo",1,r))
  for(const patch of [{lumens:200001},{radius:0},{transport:"fake"},{scattering:5},
    {priority:-1},{priority:1.5},{type:"sprite"},{transport:"screen"},{radius:undefined}])
    assert.throws(()=>cook(solo({...lamp,...patch})))
  const legacy=cook(solo({type:"light"}))
  assert.equal(legacy.report.planVersion,2)
  assert.deepEqual(cook(solo({type:"light",transport:"screen"})).plan,legacy.plan)
  const screen=host(legacy.plan)
  screen.step(1,"play",{request:1});screen.step(1)
  assert.equal(screen.packet.readUInt32LE(56)&63,16)
  assert.equal(screen.lamps.length,0)

  const low=emitter("low",18,{...lamp,priority:1},{type:"sprite"})
  const high=emitter("high",1,lamp)
  high.update=[{type:"opacityOverLife",id:"fade",keys:[[0,1],[1,0]]}]
  const dark=emitter("dark",1,{...lamp,lumens:0})
  const outside=emitter("outside",1,lamp)
  outside.shape={type:"point",at:[10000,0,0]}
  const native=cook(effect(low,high,dark,outside),"inspect")
  assert.equal(native.report.planVersion,3)
  assert.equal(native.report.emitters[0].nativeLight.screenFallback,false)
  assert.equal(native.report.query.extensionQueries[0].method,"lightStats")
  assert.equal(native.plan.length,legacy.plan.length+256)
  host(native.plan.subarray(0,-256)).step(1,null,{},11)
  const corrupt=Buffer.from(native.plan)
  corrupt.writeFloatLE(Number.NaN,corrupt.length-256)
  host(corrupt).step(1,null,{},11)
  const scene=host(native.plan), s=scene.step
  const {handle}=s(1,"play",{request:1,position:[2,3,4]})
  s(1)
  assert.equal(scene.lamps.length,1024)
  const rows=scene.packet,first=scene.lamps
  const ids=[]
  for(let i=0;i<21;i++){
    const mask=rows.readUInt32LE(i*64+56)
    assert.equal(mask&63,i<18?1:0)
    assert(mask&(1<<29))
    ids.push(rows.readUInt32LE(i*64+60))
  }
  const selected=[ids[18],...ids.slice(0,18).sort((a,b)=>a-b).slice(0,15)]
  assert.equal(new Set(selected).size,16)
  for(const [i,id] of selected.entries()){
    assert(id>0)
    assert.equal(first.readUInt32LE(64*i),id)
    assert.equal(first.readUInt32LE(64*i+4),i?1:20)
    assert.equal(first.readFloatLE(64*i+44),0)
  }
  assert.equal(first.readFloatLE(8),.25)
  assert.equal(first.readUInt32LE(12),0)
  assert.deepEqual([16,20,24,28,32,36,40,48,52,56,60].map(j=>first.readFloatLE(j)),[2,3,4,4,2,3,4,1,.25,.5,600])
  const stats=s(1,"lightStats")
  assert.deepEqual(stats,{status:1,tick:1,submitted:16,suppressed:5,overCapacity:3,policy:0,dark:1,outside:1})
  const observation={tick:1,frame:1,extensionQueries:{tick:1,rows:[
    {tick:1,plugin:"vfx",method:"lightStats",args:{},value:stats,cost:{fuel:1}}
  ]}}
  const observed=cook(effect(low,high,dark,outside),"profile",{observation})
  assert.deepEqual(observed.report.diagnostics.observed.nativeLights,stats)
  const prior=scene.checkpoint
  s(2)
  const second=scene.lamps
  assert.equal(second.readFloatLE(32),2)
  assert(second.readFloatLE(16)>2)
  assert.equal(second.readFloatLE(44),600)
  assert(second.readFloatLE(60)<600)
  const replay=host(native.plan)
  replay.restore(prior);replay.step(2)
  assert.deepEqual(replay.lamps,second)
  assert.deepEqual(replay.checkpoint,scene.checkpoint)
  s(3,"pause",{handle});s(3)
  assert.equal(scene.lamps.readFloatLE(16),scene.lamps.readFloatLE(32))
  s(4,"resume",{handle});s(4,"comfort",{handle,reducedFlash:true});s(4)
  assert.equal(scene.lamps.length,0)
  assert.equal(s(4,"lightStats").policy,21)
  s(5,"comfort",{handle,reducedFlash:false});s(5)
  assert.equal(scene.lamps.length,1024)
  assert.equal(scene.lamps.readFloatLE(44),0)
  s(6,"stop",{handle,mode:2});s(6)
  assert.equal(scene.lamps.length,0)
  assert.equal(s(6,"lightStats").suppressed,0)
  assert.equal(s(6,"particle",{emitter:key("high"),index:0}).status,5)
  // Delayed admission displaces a different ID even though both lights share
  // the same position. Never interpolate using the previous occupant's flux.
  const soloLow=emitter("low",1,{...lamp,lumens:200,priority:1})
  soloLow.fallback={through:1,render:[{type:"sprite"}]}
  const delayed=emitter("delayed",1,lamp)
  delayed.spawn.bursts[0].time=1/60
  const mixed=host(cook(effect(soloLow,delayed,emitter("screen",1,{type:"light"}))).plan)
  const m=mixed.step
  const active=m(1,"play",{request:1}).handle
  m(1)
  const original=mixed.lamps.readUInt32LE(0)
  assert.equal(mixed.lamps.length,64)
  m(2)
  assert.equal(mixed.lamps.length,128)
  assert.equal(mixed.lamps.readUInt32LE(64),original)
  assert.equal(mixed.lamps.readFloatLE(44),0)
  assert.equal(mixed.lamps.readFloatLE(64+44),100)
  assert.equal(mixed.packet.readUInt32LE(2*64+56)&63,16)
  assert.equal(m(3,"quality",{handle:active,pixels:0,distance:0,importance:1,cost:1,
    referenceDistance:40,thresholds:[1,8,32],hysteresis:.15,rates:[0,.25,.5,1]}).status,1)
  m(3)
  assert.equal(mixed.packet.readUInt32LE(56)&63,1)
  assert.equal(mixed.lamps.length,64)
  assert.equal(m(3,"lightStats").policy,1)
  console.log(JSON.stringify({screenDefault:true,native:stats,replay:true,comfort:true,cleared:true,
    rankChange:true,fallback:true,mixed:true}))
}
