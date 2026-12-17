// Independent CPU check of the screen-space coverage metric.
import assert from 'node:assert/strict'
import {installRaster} from './g10-raster.mjs'
const width=47,height=37
globalThis.window=globalThis
globalThis.qa={width,height}
installRaster()
const sample=()=>({ids:new Uint32Array(width*height),depth:new Float32Array(width*height)})
const a=sample(), b=sample()
function reference(tag,radius){
  const result={radius,checked:0,missed:0,nearer:0}
  for(let y=radius;y<height-radius;y++)for(let x=radius;x<width-radius;x++){
    let protectedPixel=true
    for(let j=y-radius;j<=y+radius&&protectedPixel;j++){
      for(let i=x-radius;i<=x+radius;i++)if(b.ids[j*width+i]!==tag){protectedPixel=false;break}
    }
    if(!protectedPixel)continue
    result.checked++
    const i=y*width+x
    if(a.ids[i]!==tag){
      result.missed++
      if(a.ids[i]&&a.depth[i]<b.depth[i]-.002)result.nearer++
    }
  }
  return result
}
for(const boundary of [1,14,22,23,25,32,46]){
  for(let i=0;i<b.ids.length;i++){
    b.ids[i]=i%width>=boundary?2026:40014
    if(i%379===1)b.ids[i]=0
    a.ids[i]=i%17===0?0:i%7===0?111:b.ids[i]
    b.depth[i]=10
    a.depth[i]=i%3===1?9.5:12
  }
  const measured=qa.compare(a,b,new Set([2026,40014]))
  for(const id of [2026,40014])assert.deepEqual(measured[id].deep,[2,5,9].map(d=>reference(id,d)))
}
console.log('Matched 42 independent ID erosions including viewport edges, mixed materials, holes and occlusions.')
// Sentinel data checks that the temporal classifier distinguishes a stale
// output from an actual change in the current input at the same address.
async function sentinel(inputChanged){
  const w=8,h=8,n=w*h
  const b=word=>{
    const values=new Uint16Array(n*4)
    values[4]=word
    return new Uint8Array(values.buffer)
  }
  const one=0x3c00 // +1 binary16
  const sight=tag=>{
    const ids=new Uint32Array(n)
    ids[1]=tag
    return {ids,depth:new Float32Array(n),z:new Float32Array(n),cloth:new Uint8Array(n)}
  }
  let phase=0
  globalThis.qa={width:w,height:h,require:assert,jitter:false,cast:new Set([87]),arcade:new Set([2026])}
  globalThis.g={tick:()=>44}
  globalThis.r={
    frame_number:()=>2+phase,
    diagnosticHistory:async()=>({
      report:JSON.stringify({frame:r.frame_number(),tick:g.tick(),reset:false,fog:1,internal:[w,h],
        display:[w,h],jitter:[0,0],waterType:0}),
      previous:b(one),motion:b(one),output:b(phase<48?one:0),input:b(inputChanged&&phase>0&&phase<48?one:0)
    })
  }
  installRaster()
  const prior={sight:sight(87),raw:{f:{frame:1},output:b(one)}}
  const test=await qa.follow('synthetic',prior,sight(2026),async k=>{phase=k})
  for(const key of ['castExit','arcade','pageExit']){
    const m=test.measures[key]
    assert.equal(m.pixels,1)
    assert.equal(m.retained,inputChanged?0:1)
    assert.equal(m.retainedComponent,m.retained)
    for(const p of m.settling.filter(v=>v.phase>=16)){
      assert.equal(p.above,1)
      assert.equal(p.stableAbove,inputChanged?0:1)
      assert.equal(p.largestComponent,p.stableAbove)
    }
  }
}
await sentinel(false)
await sentinel(true)
console.log('Detected one synthetic stale output and separated a changing input at the same location.')

import {installTrails} from './g10-trails.mjs'
// Seed a moving one-pixel trail. It crosses six consecutive screen columns.
// The screen-only classifier has no sustained candidate, the vector-aware
// classifier must find it. An unchanged ID or an interrupted run cancels it.
{
  const width=9
  const sample=(tick,tag,keep)=>{
    const ids=new Uint32Array(width).fill(2)
    ids[tick]=tag
    const display=new Float32Array(4*width),flow=new Float32Array(2*width)
    if(keep)display[4*tick]=1
    flow[tick*2]=1/width
    return {ids,display,flow,src:new Float32Array(4*width),f:{tick,jitter:[0,0],previousJitter:[0,0]}}
  }
  globalThis.qa={width,height:1,cast:new Set([87]),arcade:new Set([2026])}
  installTrails()
  const screen=qa.startTrails(false),project=qa.startTrails(true)
  let old=sample(0,87,true)
  for(let t=1;t<=7;t++){
    const next=sample(t,t===7?87:2,t!==6)
    screen.advance(old,next)
    project.advance(old,next)
    old=next
  }
  assert.equal(project.stats.cast.peak,5)
  assert.equal(project.stats.cast.atFive,1)
  assert.equal(screen.stats.cast.atFive,0)
}
console.log('Detected a five-frame moving sentinel only along the history lookup.')
