// Reading the browser's gamepads and driving their motors. What a controller
// does with a button, a stick or a seat is tested in crates/render/src/input.rs.
import test from 'node:test'
import assert from 'node:assert/strict'
import {connect,ActionQueue,PadHub,Haptics} from '../../web/input.mjs'

function rig(){
  const read=[]
  let keys,changes
  connect({InputRules:class{
    pad(...args){read.push(args)}
    controller(){return this.shown??'null'}
    poll(menu){read.push(menu);return keys}
    changes(){const list=changes;changes=undefined;return list}
    dropPad(index){read.push('drop '+index);return index===this.used}
    rumble(...args){read.push(args);return this.effects}
    rumbleRefused(){read.push('refused')}
    surfaceIntent(request){
      const command=JSON.parse(request)
      assert.equal(command.mode,'motor')
      assert.equal(command.reached,0)
      return 'true'
    }
    acceptHaptics(...args){read.push(args);return JSON.stringify(this.cues??[])}
    hapticsReached(count){read.push('reached '+count)}
    inspectHaptics(){return '{"enabled":true,"last":null}'}
  }})
  const log=[],routed=[]
  const queue=new ActionQueue((source,binding,down,value)=>log.push([source,binding.ref,binding.id,down,value]))
  const hub=new PadHub(queue)
  const poll=(list,menu=false)=>hub.read(list,menu,e=>routed.push(e))
  return {hub,queue,log,routed,poll,rules:queue.rules,take:()=>read.splice(0),
    answer:(k,c)=>{keys=k;changes=c&&JSON.stringify(c)}}
}
function pad(index,extra){
  const calls=[]
  return {connected:true,index,id:'pad-'+index,calls,axes:[.5,-.25],buttons:[{pressed:true,value:.1},{pressed:false,value:.4}],
    vibrationActuator:{playEffect:(...args)=>{calls.push(args);return Promise.resolve('complete')},reset:()=>{calls.push('reset');return Promise.resolve()}},...extra}
}

test('each connected gamepad is read once and its keys and changes are reported',()=>{
  const {hub,poll,take,answer,log,routed,rules}=rig()
  answer(['Accept','Back'],[['pad0','fire+','fire',true,1]])
  // The browser keeps a hole in the list where a controller was pulled.
  poll([pad(0),null,pad(2,{connected:false}),pad(3,{vibrationActuator:undefined}),pad(0,{id:'again'})],true)
  assert.deepEqual(take(),[[0,'pad-0',[1,.4],.5,-.25,0,0,true],[3,'pad-3',[1,.4],.5,-.25,0,0,false],true])
  assert.deepEqual(routed,[{type:'gamepad',key:'Accept'},{type:'gamepad',key:'Back'}])
  assert.deepEqual(log,[['pad0','fire+','fire',true,1]])
  answer()
  // The rules know whether somebody played with it, also when a poll missed it first.
  rules.used=3
  assert.deepEqual([hub.drop(0),hub.drop(3),hub.drop(3),hub.drop(undefined)],[false,true,true,false])
  assert.deepEqual(take(),['drop 0','drop 3','drop 3'])
})

test('the names of the buttons change only with the controller',()=>{
  const {hub,rules}=rig()
  assert.equal(hub.controller,null)
  rules.shown='{"family":"playstation","buttons":["Cross"],"inUse":true}'
  const shown=hub.controller
  assert.equal(shown.buttons[0],'Cross')
  // Every frame asks, and gets the same object while nothing has changed.
  assert.equal(hub.controller,shown)
  rules.shown='null'
  assert.equal(hub.controller,null)
})

test('effects reach the motors, and one that a device refuses is counted',()=>{
  const {hub,poll,take,rules}=rig()
  const legacy=[]
  const a=pad(0),b=pad(1,{vibrationActuator:{playEffect(){throw Error('busy')}}})
  const c=pad(2,{vibrationActuator:undefined,hapticActuators:[{pulse:(...args)=>{legacy.push(args)}}]})
  poll([a,b,c]);take()
  rules.effects=new Float64Array([0,.5,.25,500, 1,1,0,17, 2,.2,.6,100])
  assert.equal(hub.rumble({seat:1,strong:.5,weak:'x',ticks:30}),2)
  assert.deepEqual(take(),[[1,.5,0,30],'refused'])
  assert.deepEqual(a.calls,[['dual-rumble',{startDelay:0,duration:500,strongMagnitude:.5,weakMagnitude:.25}]])
  assert.deepEqual(legacy,[[.6,100]])
  hub.stop()
  assert.equal(a.calls.at(-1),'reset')
})

test('only haptic events reach the rules, each with its own id',()=>{
  const {hub,poll,take,rules}=rig()
  poll([pad(0)]);take()
  const haptics=new Haptics(hub)
  haptics.events([{kind:'audio',tick:4}],4)
  assert.deepEqual(take(),[])
  rules.cues=[{strong:1,ticks:6}]
  rules.effects=[0,1,0,100]
  haptics.events([{kind:'audio',tick:5},{kind:'haptic',tick:5,detail:'{}'},{kind:'haptic',tick:5,detail:'{}',id:7}],5)
  const [accepted,rumbled,reached]=take()
  assert.deepEqual(JSON.parse(accepted[0]).map(e=>e.id),['5/1/{}','7'])
  assert.deepEqual(accepted.slice(1),[5,true,false])
  assert.deepEqual([rumbled,reached],[[undefined,1,0,6],'reached 1'])
  haptics.enabled=false
  haptics.events([{kind:'haptic',tick:6,detail:'{}'}],6)
  assert.equal(take()[0][2],false)
  assert.equal(haptics.inspect().enabled,false)
})
