import test from 'node:test'
import assert from 'node:assert/strict'
import {pacingSummary} from '../runtime/profile.mjs'

function timing(id,hz,interval,busy=0,held=0){
  const row=Array(18).fill(0)
  row[0]=id
  row[3]=interval
  row[10]=1.5
  row[11]=2
  row.push(hz,1000/120,busy,held,.25)
  return row
}
test('pacing uses the target at submission and joins delayed GPU results by ID',()=>{
  const f=[timing(22,60,17,1,0),timing(23,120,8,0,0),timing(24,60,15,2,1)]
  const r=pacingSummary(f,[[24,10],[20,30],[22,7]])
  assert.equal(r.available,true)
  const [slow,fast]=r.groups
  assert.equal(slow.targetHz,60)
  assert.equal(slow.busyCallbacks,3)
  assert.equal(slow.heldCallbacks,1)
  assert.equal(slow.meanRate,62.5)
  assert.equal(slow.interval.p95,17)
  assert.equal(slow.submitDelay.p50,.25)
  assert.equal(slow.gpu.n,2)
  assert.equal(slow.gpu.max,10)
  assert.equal(fast.gpu.n,0)
  assert.equal(fast.gpu.p95,null)
  assert.equal(fast.unmatchedGpu,1)
})
test('recovery and duplicate GPU records cannot create bogus frame correlations',()=>{
  const r=pacingSummary([timing(1,60,16),timing(2,60,16),timing(1,60,17),timing(3,60,16)],
    [[3,9],[1,15],[2,0],[3,14]])
  assert.equal(r.groups[0].unmatchedGpu,4)
  assert.equal(r.groups[0].gpu.n,0)
})
test('older exports report unavailable per-frame pacing',()=>{
  for(const f of [[],[Array(18).fill(3)],[timing(1,120,8),Array(16).fill(5)]]){
    assert.equal(pacingSummary(f,[]).available,false)
  }
})
function stamp(id,sequence,time,delay,latency,resume,hz=120){
  const row=timing(id,hz,8)
  row[1]=time;row[17]=sequence;row[22]=delay;row[11]=latency
  if(resume!==undefined)row.push(resume)
  return row
}

test('main-thread intervals reconstruct the dispatch and reply clocks once',()=>{
  const f=[stamp(20,122,100,.25,5),stamp(21,123,110,2.25,8,2),stamp(22,124,125,.25,3,0)]
  const g=pacingSummary(f,[]).groups[0]
  assert.deepEqual([g.inputGap.n,g.inputGap.min,g.inputGap.max],[2,10,15])
  assert.deepEqual([g.replyGap.n,g.replyGap.min,g.replyGap.max],[2,10,13])
  assert.deepEqual([g.resumed.n,g.resumed.p95],[1,2])
})
test('gaps exclude resets, missing rows, inconsistent exchanges and rate changes',()=>{
  const f=[stamp(1,2,10,.25,4),stamp(2,3,20,.25,2,0,60),stamp(3,4,30,.25,3),
    stamp(4,6,40,.25,2),stamp(1,7,50,.25,5),stamp(2,8,52,.25,5),
    stamp(3,9,60,.25,1,1),stamp(4,10,70,.25,4),stamp(5,11,80,.25,3)]
  const [a,b]=pacingSummary(f,[]).groups
  assert.equal(a.inputGap.n,1)
  assert.equal(a.replyGap.p95,9)
  assert.equal(a.resumed.n,0)
  assert.equal(b.inputGap.n,0)
  assert.equal(b.replyGap.p95,null)
})
