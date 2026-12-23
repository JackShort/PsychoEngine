import assert from 'node:assert/strict'
import {bindings} from '../../web/input.mjs'
import {clock,project,rows} from '../../web/hud.mjs'
import {Mixer,spatial} from '../../web/audio.mjs'

const mapping=bindings({look:true,actions:[{id:'jump',key:'Space'}],axes:[{id:'vertical',positive:'KeyQ',negative:'KeyE'}]})
const forward=mapping.find(b=>b.ref==='moveY+')
assert.deepEqual(forward.keys,['KeyW'])
assert.equal(mapping.find(b=>b.keys.includes('ArrowUp')).id,'lookY')
assert.equal(mapping.find(b=>b.keys.includes('KeyE')).sign,-1)
assert.equal(bindings({move:false,actions:[]}).length,0)
assert.equal(bindings({}, {'moveX+':'KeyJ'}).find(b=>b.ref==='moveX+').keys[0],'KeyJ')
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
sound.jump([],0)
sound.events([event],21)
assert.deepEqual(captions,['Echo','Echo'])
assert.equal(sound.inspect().scheduled,0)
// A streamed level moves its frame. The listener stays where the level opened, and the cut of that move alone is none.
const lens={eye:[4,2,-3],target:[4,2,-9],fov:55,cut:true}
sound.update(22,{camera:lens})
assert.deepEqual(sound.camera,lens)
sound.update(23,{camera:lens,soundFrame:{offset:[512,0,-256],carried:true}})
assert.deepEqual(sound.camera,{eye:[516,2,-259],target:[516,2,-265],fov:55,cut:false})
sound.update(24,{camera:lens,soundFrame:{offset:[512,0,-256],carried:false}})
assert.equal(sound.camera.cut,true)
// In the first tick the game's camera takes over from the scene's, and the listener jumps there.
const {cut,...glide}=lens
sound.update(25,{camera:glide,soundFrame:{offset:[0,0,0],carried:false}})
assert.equal(sound.camera.cut,false)
sound.update(26,{camera:glide,soundFrame:{offset:[0,0,0],carried:false,cut:true}})
assert.deepEqual(sound.camera,{...glide,cut:true})
console.log('PASS label binding, projection, attenuation, captions and seek')
