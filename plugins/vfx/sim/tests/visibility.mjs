// Run in fresh Wasm guests with only the committed checkpoint restored.
// Comparing these bytes excludes channel metadata that affects game digests.
import assert from "node:assert/strict"
import {compiler} from "./native-lights.mjs"

export function verify(cookFile,host){
  const cook=compiler(cookFile)
  function burst(id,time,count,life){
    return {id,capacity:count,spawn:{bursts:[{time,count}]},
            init:{life,width:.3,velocity:[1,.25,0]},render:[{type:"sprite"}]}
  }
  const effect={schema:1,id:"transient",emitters:[burst("a",0,2,.2),burst("b",.1,3,.2)]}
  const probe={version:1,emitter:"b",draw:"sprite"}
  const plain=cook(effect)
  const group=cook(effect,"visibility",{probe})
  const one=cook(effect,"visibility",{probe:{...probe,particle:2}})
  const plans=[plain,group,one].map(m=>m.plan)
  const players=plans.map(plan=>host(plan))
  const compare=()=>{
    for(const other of players.slice(1)){
      for(const key of ["packet","extra","veils","lamps","display","checkpoint"])
        assert(other[key].equals(players[0][key]),key+" differs")
    }
    assert.equal(players[0].sight.length,0)
    const rows=[]
    for(let offset=0;offset<players[0].packet.length;offset+=64){
      const flags=players[0].packet.readUInt32LE(offset+56)
      if(((flags>>>16)&255)===1)rows.push(1+offset/64)
    }
    for(const [player,expected] of [[players[1],rows],[players[2],rows.slice(2,3)]]){
      const current=Array.from({length:player.sight.length/4},(_,i)=>player.sight.readUInt32LE(4*i))
      assert.deepEqual(current,expected.length?expected:[0xffffffff])
    }
    return rows
  }
  for(const player of players)assert.equal(player.step(1,"play",{request:1,seed:7}).status,1)
  const seen=new Set()
  let snapshot
  for(let tick=1;tick<=21;tick++){
    for(const player of players)player.step(tick)
    seen.add(compare().join(","))
    if(tick===9)snapshot=players[0].checkpoint
  }
  assert.deepEqual([...seen],["","3,4,5","1,2,3"])
  const restored=host(one.plan)
  restored.restore(snapshot)
  for(let tick=10;tick<=21;tick++)restored.step(tick)
  assert(restored.checkpoint.equals(players[0].checkpoint))
  assert(restored.sight.equals(players[2].sight))
  console.log(JSON.stringify({observer:"disabled, grouped and local",checkpoints:21,exact:true,restored:true}))
}
