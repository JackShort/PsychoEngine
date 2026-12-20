import {test} from 'node:test'
import assert from 'node:assert/strict'
import {Resolution,Cadence} from '../../web/resolution.mjs'

function window(r,begin,cost,{interval=16.7,refresh=8.3,renderer='spatial',bytes=100e6,targetHz}={}){
   const gpu=[]
   for(let frame=begin+1;frame<=begin+32;frame++){
     r.present(frame,interval,refresh)
     if(cost!==null)gpu.push(frame,cost,...Array(10).fill(0))
   }
   return r.update({frame:begin+32,bytes,gpu,renderer,device:{timestampsAvailable:cost!==null}},targetHz)
}
test('sustained pressure backs off and delayed samples never drive a new scale',()=>{
  const r=new Resolution()
  assert.equal(window(r,0,16),undefined)
  const next=window(r,32,17)
  assert.equal(next.from,.88)
  assert.equal(next.reason,'gpu')
  assert.ok(next.to<.8&&next.to>=.66)
  window(r,32,32)
  assert.equal(r.windows,0)
  for(let i=0;i<5;i++)window(r,64+i*32,5)
  assert.equal(r.scale,next.to)
  window(r,224,5)
  assert.ok(r.scale>next.to)
})
test('missing timestamps use pacing with a slow-display exception',()=>{
  const r=new Resolution('compact')
  for(let i=0;i<8;i++)window(r,i*32,null,{interval:52,refresh:51})
  assert.equal(r.scale,.73)
  for(let i=8;i<20;i++)window(r,i*32,null,{interval:52,refresh:16})
  assert.equal(r.scale,.58)
  assert.equal(r.history[0].reason,'missed frames')
})
test('locked scale, planar UI and paused samples never adapt',()=>{
  const r=new Resolution('standard',.84)
  for(let i=0;i<10;i++)window(r,i*32,19,{bytes:600e6})
  assert.equal(r.scale,.84)
  assert.equal(r.configure(.3),false)
  assert.equal(r.scale,.84)
  assert.equal(r.configure('auto',320),true)
  window(r,320,17,{renderer:'planar',bytes:500e6})
  assert.equal(r.scale,.88)
  r.reset(352)
  assert.equal(window(r,352,7,{bytes:500e6}).reason,'memory')
  assert.equal(r.history.length,1)
})
test('reserve time for the next pixel count when presenting faster than the default',()=>{
  const regular=new Resolution(),high=new Resolution()
  for(let i=0;i<6;i++){
    window(regular,i*32,7.2,{targetHz:60})
    window(high,i*32,7.2,{targetHz:120})
  }
  assert.equal(regular.scale,.93)
  assert.equal(high.scale,.88)
  assert(high.last.promotionBudget<7.2)
  // Increasing the cadence cannot by itself force a lower scale.
  for(let i=6;i<12;i++)window(high,i*32,8.7,{targetHz:120})
  assert.equal(high.scale,.88)
  for(let i=12;i<18;i++)window(high,i*32,5,{targetHz:120})
  assert.equal(high.scale,.93)
  assert.equal(high.history[0].reason,'headroom')
  for(let i=18;i<24;i++)window(high,i*32,7.2,{targetHz:NaN})
  assert.equal(high.scale,.98)
})
test('Compact can still use full resolution on a fast display',()=>{
  const r=new Resolution('compact')
  for(let i=0;i<36;i++)window(r,i*32,12,{targetHz:40})
  assert.equal(r.scale,1)
  assert.equal(r.history.length,6)
})
test('Mobile paces like Compact from a lower start and leaves the others unchanged',()=>{
  const mobile=new Resolution('mobile'),compact=new Resolution('compact'),standard=new Resolution('standard')
  assert.equal(mobile.scale,.66)
  assert.equal(compact.scale,.73)
  assert.equal(standard.scale,.88)
  for(const key of ['low','ms','gpuBudget','memoryBudget','floor'])assert.equal(mobile[key],compact[key],key)
  assert.deepEqual([new Cadence('mobile').base,new Cadence('compact').base,new Cadence().base],[30,30,60])
})
