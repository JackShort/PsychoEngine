// Exact transport of all three vectors through an eight-decimal script boundary.
import assert from "node:assert/strict"
import {clipFrame} from "../examples/cache.mjs"
function snapshot(tick) {
  return {tick,panels:{flag:{
    id:894, topology:0xfffffe01,binding:0x80407015,origin:[0,3,0],pressure:13,
    wind:[.1,2,3],cut:false,eventCount:2,opened:[1,0x80000000],
    points:Array.from({length:96},(_,k)=>[-.01158689334988594,k+tick,Math.fround(k/71)]),
    pinned:Array.from({length:96},(_,k)=>k%32===31),
    motion:{before:0x9867abcd,after:0xffffffff,
      velocity:Array.from({length:96},(_,k)=>[-0,k+1,Math.fround(1.e-15)])}
  }}}
}
const cache={first:11,last:12,frames:[snapshot(11),snapshot(12)],solver:102}
const original=clipFrame(cache,"flag",12)
const packet=JSON.parse(JSON.stringify(original))
assert.deepEqual(packet,original)
assert.equal(packet.words.length,896)
assert.deepEqual(packet.words.slice(20,25),[1,0x80000000,0x80000000,0x80000000,0x80000000])
assert(!packet.words.slice(25,32).some(Boolean))
const bytes=new ArrayBuffer(4), view=new DataView(bytes)
function float(i){
  view.setUint32(0,packet.words[i],true)
  return view.getFloat32(0,true)
}
for(let i=0;i<96;i++){
  const base=32+9*i
  const a=cache.frames[1].panels.flag, b=cache.frames[0].panels.flag
  const reference=[...a.points[i],...b.points[i],...a.motion.velocity[i]]
  for(let k=0;k<9;k++)assert.equal(float(base+k),Math.fround(reference[k]))
}
assert.throws(()=>clipFrame(cache,"flag",11),RangeError)
cache.frames[1].panels.flag.cut=true
assert.throws(()=>clipFrame(cache,"flag",12),RangeError)
cache.frames[1].panels.flag.cut=false
cache.frames[1].panels.flag.motion.velocity[0][0]=NaN
assert.throws(()=>clipFrame(cache,"flag",12),RangeError)
console.log("96 points, three masks and signed zero round trip exactly")
