// Input state at the boundary between platform and portable action bindings.
// Use the same adapter as exported games, including its diagnostic callback.
import assert from 'node:assert/strict'
import {ActionQueue,PadAdapter} from '../../web/input.mjs'

const edge={id:'collect',sign:1,ref:'collect+',button:0,action:true}
const map={bindings:[edge],move:true,moveDeadzone:.2,trigger:.45}
const diagnostics=[],menu=[]
const queue=new ActionQueue((source,binding,down,value)=>{
  diagnostics.push({source,ref:binding.ref,down,value})
})
const adapter=new PadAdapter()
function sample(held,stick,modal=false){
  const pad=held===undefined?null:{
    connected:true,id:'test',index:0,buttons:[{value:Number(held),pressed:held}],axes:[stick,0]
  }
  return {...queue.sample(adapter.poll(pad,map,modal,queue,e=>menu.push(e)))}
}
assert.deepEqual(sample(true,1),{})
assert.deepEqual(sample(false,.1),{})
assert.deepEqual(sample(true,1),{collect:1,moveX:1})
queue.commit()
queue.set('keySpace',edge,true)
assert.deepEqual(sample(undefined,0),{collect:1})
assert.deepEqual(diagnostics.map(d=>[d.source,d.down,d.value]),[
  ['pad0',true,1],['keySpace',true,1],['pad0',false,1]
])
queue.set('keySpace',edge,false)
assert.deepEqual(sample(true,1),{})
queue.commit()
assert.deepEqual(sample(false,0),{})
assert.deepEqual(sample(true,0),{collect:1})
queue.commit()
assert.deepEqual(sample(true,0,true),{})
assert.deepEqual(menu,[])
sample(false,0,true)
sample(true,0,true)
assert.deepEqual(menu,[{type:'gamepad',key:'Accept'}])
queue.commit()
assert.deepEqual(sample(true,1),{})
queue.clear()
assert.equal(queue.dropped,0)
assert.equal(diagnostics.length,6)
assert.ok(diagnostics.every(e=>e.ref==='collect+'))
console.log('Verified held edges, source separation, menu capture and neutral rearming')
