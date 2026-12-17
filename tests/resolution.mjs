import {test} from 'node:test'
import assert from 'node:assert/strict'
import {Resolution} from '../web/resolution.mjs'

function window(r,begin,cost,{interval=16.7,refresh=8.3,renderer='spatial',bytes=100e6}={}){
   const gpu=[]
   for(let frame=begin+1;frame<=begin+32;frame++){
     r.present(frame,interval,refresh)
     if(cost!==null)gpu.push(frame,cost,...Array(10).fill(0))
   }
   return r.update({frame:begin+32,bytes,gpu,renderer,device:{timestampsAvailable:cost!==null}})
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
