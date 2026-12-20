import assert from 'node:assert/strict'
import {ActionQueue,bindings,radial} from '../../web/input.mjs'
import {clock,project,rows} from '../../web/hud.mjs'
import {Mixer,spatial} from '../../web/audio.mjs'

const mapping=bindings({look:true,actions:[{id:'jump',key:'Space'}],axes:[{id:'vertical',positive:'KeyQ',negative:'KeyE'}]})
const jump=mapping.find(b=>b.id==='jump')
const forward=mapping.find(b=>b.ref==='moveY+')
assert.deepEqual(forward.keys,['KeyW'])
assert.equal(mapping.find(b=>b.keys.includes('ArrowUp')).id,'lookY')
assert.equal(mapping.find(b=>b.keys.includes('KeyE')).sign,-1)
assert.equal(bindings({move:false,actions:[]}).length,0)
assert.equal(bindings({}, {'moveX+':'KeyJ'}).find(b=>b.ref==='moveX+').keys[0],'KeyJ')
assert.deepEqual(radial(.12,.04,.17),[0,0])
assert.ok(Math.abs(Math.hypot(...radial(.91,.91))-1)<1e-8)

const queue=new ActionQueue()
for(let i=0;i<2;i++){
  queue.set('key',jump,true)
  queue.set('key',jump,false)
}
assert.equal(queue.sample().jump,1)
assert.equal(queue.sample().jump,1,'an unacknowledged tap must survive a skipped frame')
for(const expected of [1,0,1,0]){
  assert.equal(queue.sample().jump||0,expected)
  queue.commit()
}
queue.set('primary',jump,true)
queue.set('secondary',jump,true)
queue.set('primary',jump,false)
assert.equal(queue.sample().jump,1)
queue.commit()
assert.equal(queue.sample().jump,1,'one source is still held')
queue.set('forward',forward,true)
assert.deepEqual({...queue.sample({lookX:-2,moveY:.3214})},{jump:1,moveY:1,lookX:-1})
queue.clear()
assert.deepEqual({...queue.sample()},{})

for(const held of [true,false]){
  queue.clear()
  queue.set('key',forward,true)
  assert.equal(queue.sample().moveY,1)
  if(held)queue.commit()
  queue.set('key',forward,false)
  queue.sample()
  queue.set('key',forward,true)
  queue.set('key',forward,false)
  for(const expected of (held?[0,1,0]:[1,0,1,0])){
    assert.equal(queue.sample().moveY||0,expected,'keep neutral between distinct taps')
    queue.commit()
  }
}
queue.set('key',forward,true)
assert.equal(queue.sample().moveY,1)
queue.commit()
queue.set('key',forward,false)
queue.set('reverse',{...forward,sign:-1},true)
assert.equal(queue.sample().moveY,-1,'do not insert lag between opposite directions')
assert.equal(clock(59.1),'1:00')
assert.equal(clock(-.1),'0:00')
const stats=rows([{id:'count',label:'Pulses'},{id:'time',value:55}],{count:0,time:null,range:{label:'Range',value:9}})
assert.deepEqual(stats,[{id:'count',label:'Pulses',value:0},{id:'range',label:'Range',value:9}])
assert.deepEqual(rows([{id:'goal',color:'#aabbcc'}],{goal:[1,2,3]},'position'),[{id:'goal',position:[1,2,3],color:'#aabbcc'}])
const matrix=[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]
const pos=v=>project(matrix,v,1000,600)
assert.deepEqual(pos([.5,.5,0]),{x:750,y:150,offscreen:false,angle:0})
assert.equal(pos([3,0,0]).x,968)
assert.ok(Math.abs(pos([-.3,4,0]).y-66)<1e-8)
assert.equal(pos([NaN,0,0]),null)
matrix[15]=-1
assert.equal(pos([1,0,0]).x,968)
assert.equal(pos([0,0,0]).y,546)
const camera={eye:[0,0,0],target:[0,0,-1]}
assert.ok(spatial([1,0,0],camera).pan>.95)
assert.ok(spatial([-1,0,0],camera).pan<-.95)
assert.ok(spatial([1,0,-2],camera).gain>spatial([1,0,-30],camera).gain)
assert.ok(spatial([1,0,-2],camera).hz>spatial([1,0,2],camera).hz)
assert.ok(spatial([0,1,0],{...camera,roll:Math.PI/2}).pan>.95)
assert.ok(spatial([1,0,0],{...camera,target:[0,-1,0]}).pan>.95)
const captions=[]
const sound=new Mixer({cues:{signal:{caption:'Echo'}}},{sound:false},'test',v=>captions.push(v))
const event={tick:21,id:'first',kind:'audio',detail:'{"cue":"signal"}'}
sound.events([event],21)
sound.events([event],21)
assert.deepEqual(captions,['Echo'])
assert.equal(sound.inspect().duplicates,1)
sound.scene('playing',0,true)
sound.events([event],21)
assert.deepEqual(captions,['Echo','Echo'])
assert.equal(sound.inspect().scheduled,0)
console.log('PASS action edges and dead zone, label binding, projection, attenuation, captions and seek')
