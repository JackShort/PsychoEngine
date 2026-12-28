import assert from 'node:assert/strict'
import {Mixer,spatial} from '../../web/audio.mjs'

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
console.log('PASS attenuation, captions and seek')
