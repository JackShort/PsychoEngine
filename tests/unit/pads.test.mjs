// Several controllers, hot-plugging, local seats and rumble, without a browser.
import test from 'node:test'
import assert from 'node:assert/strict'
import {ActionQueue,PadHub,Haptics} from '../../web/input.mjs'

const fire={id:'fire',sign:1,ref:'fire+',button:0,action:true}
const map={bindings:[fire],move:true,look:true,moveDeadzone:.2,lookDeadzone:.2,trigger:.45}
function pad(index,{id='pad-'+index,held=false,x=0,rumble=true}={}){
  const calls=[]
  return {connected:true,index,id,calls,axes:[x,0,0,0],
    buttons:Array.from({length:16},(_,i)=>({pressed:held&&i===0,value:held&&i===0?1:0})),
    vibrationActuator:rumble?{playEffect:(type,options)=>{calls.push([type,options]);return Promise.resolve('complete')},
      reset:()=>{calls.push(['reset']);return Promise.resolve()}}:undefined}
}
function rig(suffixes){
  const log=[],menu=[]
  const queue=new ActionQueue((source,binding,down)=>log.push([source,binding.id,down]))
  const hub=new PadHub()
  if(suffixes)hub.configure(suffixes,queue)
  // Each sample is consumed by one committed tick, as in the player loop.
  const poll=(list,modal=false)=>{
    const levels={...queue.sample(hub.poll(list,map,modal,queue,e=>menu.push(e)))}
    queue.commit()
    return levels
  }
  return {hub,queue,log,menu,poll}
}

test('every controller drives a single seat and unplugging one releases only its input',()=>{
  const {hub,poll,log}=rig()
  // A button held while connecting must be released first.
  assert.deepEqual(poll([pad(0,{held:true,x:1})]),{})
  assert.deepEqual(poll([pad(0)]),{})
  assert.deepEqual(poll([pad(0,{held:true,x:1})]),{fire:1,moveX:1})
  // A second controller arrives mid-game, with its own neutral gate.
  assert.deepEqual(poll([pad(0,{held:true}),pad(1,{held:true,x:-1})]),{fire:1})
  assert.deepEqual(poll([pad(0,{held:true}),pad(1)]),{fire:1})
  // Handing over within one poll keeps both edges: a release tick, then a press.
  assert.deepEqual(poll([pad(0),pad(1,{held:true,x:-1})]),{moveX:-1})
  assert.deepEqual(poll([pad(0),pad(1,{held:true,x:-1})]),{fire:1,moveX:-1})
  assert.deepEqual(log,[['pad0','fire',true],['pad0','fire',false],['pad1.0','fire',true]])
  // Pull the active one. The browser keeps a hole in the list.
  assert.deepEqual(poll([pad(0),null]),{})
  assert.deepEqual(log.at(-1),['pad1.0','fire',false])
  assert.deepEqual(hub.inspect().pads.map(p=>[p.index,p.seat]),[[0,0]])
  assert.deepEqual(hub.inspect().changes.map(c=>c.kind),['connect','connect','disconnect'])
  assert.equal(hub.connected,true)
  poll([])
  assert.equal(hub.connected,false)
})

test('a different controller on the same index starts from neutral',()=>{
  const {poll,log}=rig()
  poll([pad(0)])
  assert.deepEqual(poll([pad(0,{held:true})]),{fire:1})
  assert.deepEqual(poll([pad(0,{id:'other',held:true,x:1})]),{})
  assert.deepEqual(log.at(-1),['pad0','fire',false])
  poll([pad(0,{id:'other'})])
  assert.deepEqual(poll([pad(0,{id:'other',held:true,x:1})]),{fire:1,moveX:1})
})

test('controllers claim local seats on a press and keep them across a replug',()=>{
  const {hub,poll,menu}=rig(['','P2','P3'])
  const seats=()=>Object.fromEntries(hub.inspect().pads.map(p=>[p.id,p.seat]))
  // Nothing joins while idle, and a press made during connection is ignored.
  assert.deepEqual(poll([pad(0),pad(1,{held:true})]),{})
  assert.deepEqual(seats(),{'pad-0':null,'pad-1':null})
  poll([pad(0,{held:true}),pad(1)])
  assert.deepEqual(seats(),{'pad-0':1,'pad-1':null})
  // The joining press itself is not an action.
  assert.deepEqual(poll([pad(0,{held:true}),pad(1)]),{})
  poll([pad(0),pad(1,{held:true})])
  poll([pad(0),pad(1)])
  assert.deepEqual(seats(),{'pad-0':1,'pad-1':2})
  assert.deepEqual(poll([pad(0,{held:true,x:1}),pad(1,{x:-1})]),{fireP2:1,moveXP2:1,moveXP3:-1})
  // The third controller shares the keyboard's seat. A fourth has none.
  poll([pad(0),pad(1),pad(2),pad(3)])
  poll([pad(0),pad(1),pad(2,{held:true}),pad(3)])
  poll([pad(0),pad(1),pad(2),pad(3,{held:true})])
  poll([pad(0),pad(1),pad(2),pad(3)])
  assert.deepEqual(seats(),{'pad-0':1,'pad-1':2,'pad-2':0,'pad-3':null})
  assert.deepEqual(poll([pad(0),pad(1),pad(2,{held:true}),pad(3,{held:true})]),{fire:1})
  // Unplug seat 2's controller. Its seat is held for it and its input clears.
  assert.deepEqual(poll([pad(0,{held:true}),null,pad(2),pad(3)]),{fireP2:1})
  assert.deepEqual(hub.inspect().reserved,{2:'pad-1'})
  // It returns on another index and resumes without pressing to join.
  poll([pad(0),pad(4,{id:'pad-1'}),pad(2),pad(3)])
  assert.equal(seats()['pad-1'],2)
  assert.deepEqual(poll([pad(0),pad(4,{id:'pad-1',held:true}),pad(2),pad(3)]),{fireP3:1})
  // With the owner gone, a waiting controller may take the reserved seat.
  poll([pad(0),null,pad(2),pad(3)])
  poll([pad(0),null,pad(2),pad(3,{held:true})])
  assert.deepEqual(seats(),{'pad-0':1,'pad-2':0,'pad-3':2})
  // Menus hear every seated controller and no gameplay action leaks.
  poll([pad(0),pad(2),pad(3)],true)
  assert.deepEqual(poll([pad(0,{held:true}),pad(2),pad(3,{held:true})],true),{})
  assert.deepEqual(menu,[{type:'gamepad',key:'Accept'},{type:'gamepad',key:'Accept'}])
  // A pause forgets held buttons, never the seats.
  hub.reset()
  assert.deepEqual(seats(),{'pad-0':1,'pad-2':0,'pad-3':2})
})

test('rumble reaches the requested seat and only live cues play',()=>{
  const {hub,poll}=rig(['','P2'])
  const a=pad(0),b=pad(1),c=pad(2,{rumble:false})
  const press=p=>({...p,buttons:p.buttons.map((v,i)=>i?v:{pressed:true,value:1})})
  poll([a,b,c]);poll([press(a),b,c]);poll([a,press(b),c]);poll([a,b,c])
  assert.deepEqual(hub.inspect().pads.map(p=>[p.seat,p.rumble]),[[1,true],[0,true],[null,false]])
  const haptics=new Haptics(hub)
  const cue=(tick,detail)=>({tick,kind:'haptic',detail:JSON.stringify(detail)})
  haptics.events([cue(10,{seat:1,strong:.5,weak:.25,ticks:30}),{tick:10,kind:'audio',detail:'{}'}],10)
  assert.deepEqual(a.calls,[['dual-rumble',{startDelay:0,duration:500,strongMagnitude:.5,weakMagnitude:.25}]])
  assert.deepEqual(b.calls,[])
  // The same batch delivered again, as after a repeated state message.
  haptics.events([cue(10,{seat:1,strong:.5,weak:.25,ticks:30})],10)
  assert.equal(a.calls.length,1)
  haptics.events([cue(11,{strong:2,weak:-1,ticks:9000})],11)
  assert.deepEqual(b.calls,[['dual-rumble',{startDelay:0,duration:5000,strongMagnitude:1,weakMagnitude:0}]])
  assert.equal(a.calls.length,2)
  // Replays, seeks, old ticks, a disabled preference and bad payloads stay silent.
  haptics.events([cue(12,{strong:1,ticks:1})],12,{live:false})
  haptics.events([cue(13,{strong:1,ticks:1})],13,{all:true})
  haptics.events([cue(14,{strong:1,ticks:1})],40)
  haptics.events([cue(41,{seat:9,strong:1,ticks:1}),{tick:41,kind:'haptic',detail:'{'}],41)
  haptics.enabled=false
  haptics.events([cue(42,{strong:1,ticks:1})],42)
  assert.equal(a.calls.length+b.calls.length,3)
  assert.deepEqual(haptics.inspect(),{enabled:false,delivered:2,late:1,muted:3,invalid:2,
    last:{tick:11,strong:2,weak:-1,ticks:9000,reached:2}})
  hub.stop()
  assert.deepEqual([a.calls.at(-1),b.calls.at(-1)],[['reset'],['reset']])
  // One shared seat: an untouched controller on the table does not shake.
  const solo=rig(),d=pad(0),e=pad(1)
  solo.poll([d,e]);solo.poll([press(d),e])
  assert.equal(solo.hub.rumble({strong:1,ticks:6}),1)
  assert.equal(e.calls.length,0)
  assert.equal(solo.hub.rumble({seat:1,strong:1,ticks:6}),0)
})
