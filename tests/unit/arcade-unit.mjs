import assert from 'node:assert/strict'
import {openPlayer, send, play, capture, power} from '../runtime/sound-player.mjs'
const { SoundPlayer } = await openPlayer()
const camera={eye:[0,0,0],target:[0,0,-1]}

// Use the device's stereo output to test panning, attenuation, damping and
// a rolled listener. A high tone makes attenuation above the cutoff audible.
function note(at,view=camera,occluded=false){
  const base={graphs:{signal:{duration:0.21,gain:0.26,nodes:[{id:'s',type:'oscillator',hz:4400}]}},
    graphMix:{spatial:{}},reverb:0}
  const sound=new SoundPlayer(JSON.stringify({base}))
  try {
    play(sound)
    send(sound,{op:'state',tick:1,state:{camera:view},events:[
      {tick:1,kind:'audio',detail:{cue:'signal',at},voice:'v9'}
    ],acoustics:occluded?[{voice:'v9',obstruction:[0.12,850,0.12,850]}]:[]})
    const pcm=capture(sound,8191,253)
    const l=power(pcm,0,2048), r=power(pcm,1,2048)
    const seen=JSON.parse(sound.inspect())
    assert.equal(seen.frames,8191)
    assert.deepEqual(seen.errors || [], [])
    assert.ok(l+r>0)
    return {l,r,total:l+r}
  } finally { sound.free() }
}
const right=note([1,0,0]), left=note([-1,0,0])
assert.ok(right.r>right.l*10)
assert.ok(left.l>left.r*10)
const near=note([1,0,-2])
assert.ok(near.total>note([1,0,-30]).total)
assert.ok(near.total>note([1,0,2]).total)
assert.ok(note([0,1,0],{...camera,roll:Math.PI/2}).r>left.r)
assert.ok(note([1,0,0],{...camera,target:[0,-1,0]}).r>left.r)
assert.ok(note([1,0,-2],camera,true).total<near.total*.05)

const captions=[]
const sound=new SoundPlayer(JSON.stringify({base:{cues:{signal:{caption:'Echo'}}},prefs:{sound:false}}))
try {
  play(sound)
  const event={tick:21,id:'first',kind:'audio',detail:'{"cue":"signal"}'}
  const report=()=>JSON.parse(sound.inspect())
  function state(tick,events=[],state={},jump=false){
    const reply=send(sound,{op:'state',tick,state,events,jump})
    for(const [text] of reply.captions||[])captions.push(text)
  }
  state(21,[event])
  state(21,[event])
  assert.deepEqual(captions,['Echo'])
  assert.equal(report().duplicates,1)
  state(0,[],{},true)
  state(21,[event])
  assert.deepEqual(captions,['Echo','Echo'])
  assert.equal(report().scheduled,0)

  // Equivalent listener after rebasing, including carried and explicit cuts.
  const lens={eye:[4,2,-3],target:[4,2,-9],fov:55,cut:true}
  state(22,[],{camera:lens})
  assert.deepEqual(report().listener.eye,lens.eye)
  assert.equal(report().listener.cut,true)
  state(23,[],{camera:lens,soundFrame:{offset:[512,0,-256],carried:true}})
  assert.deepEqual(report().listener.eye,[516,2,-259])
  assert.deepEqual(report().listener.target,[516,2,-265])
  assert.equal(report().listener.cut,false)
  state(24,[],{camera:lens,soundFrame:{offset:[512,0,-256],carried:false}})
  assert.equal(report().listener.cut,true)
  const {cut,...glide}=lens
  state(25,[],{camera:glide,soundFrame:{offset:[0,0,0],carried:false}})
  assert.equal(report().listener.cut,false)
  state(26,[],{camera:glide,soundFrame:{offset:[0,0,0],carried:false,cut:true}})
  assert.deepEqual(report().listener.eye,lens.eye)
  assert.equal(report().listener.cut,true)
} finally {sound.free()}
console.log('PASS compiled spatial output, captions, rebasing and seek')
