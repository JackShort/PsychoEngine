import test from 'node:test'
import assert from 'node:assert/strict'
import {installCoverageProbe} from '../../tools/live/coverage.mjs'

installCoverageProbe()
const key={plugin:'layer',pass:'veil'}
function frame(w=1024,h=540){
  const pass={name:'plugin.layer.veil',order:1,executed:true}
  return {internal:[w,h],extensions:{tick:12,frame:7,packages:[{id:key.plugin,passes:[pass]}],
    coverage:{...key,order:1,frame:7,format:'rg16float',saturation:2048,size:[w,h]}}}
}
const count=(api,report)=>globalThis.__drawCoverage(api,report,7,12,key,0)
test('live copies use one frame even if the renderer advances during readback',async()=>{
  const issued=[]
  const api={extensionData(plugin,id,x,y,w,h){
    assert.equal(id,'@coverage')
    assert.equal(plugin,key.plugin)
    const array=new Uint16Array(w*h*2)
    array.set([0x4000,0x3c00,0x6800,0])
    return new Promise(resolve=>issued.push({x,y,w,h,resolve:()=>resolve(array)}))
  }}
  const job=count(api,frame())
  assert.deepEqual(issued.map(b=>[b.y,b.h]),[[0,512],[512,28]])
  issued.reverse().forEach(b=>b.resolve())
  const result=await job
  assert.equal(result.depthPassed.fragments,4100)
  assert.equal(result.depthPassed.saturated,2)
  assert.equal(result.depthPassed.lowerBound,true)
  assert.deepEqual(result.depthPassed.bounds,[0,0,2,513])
  assert.equal(result.positiveWeight.pixels,2)
  assert.equal(result.positiveWeight.overlap,0)
  assert.equal(result.positiveWeight.lowerBound,false)
  assert.equal(result.png,undefined)
})
test('an absent or stale measurement never masquerades as an empty draw',async()=>{
  const report=frame(8,8)
  const api={extensionData(){return new Uint8Array(8*8*4)}}
  assert.equal((await count(api,report)).positiveWeight.mean,null)
  for(const change of [
    r=>r.extensions.tick++,
    r=>r.extensions.frame++,
    r=>r.extensions.coverage.frame++,
    r=>r.extensions.coverage.pass='other',
    r=>r.extensions.packages[0].passes[0].executed=false,
    r=>r.internal[1]=1
  ]){
    const invalid=structuredClone(report)
    change(invalid)
    await assert.rejects(count(api,invalid),/measurement/)
  }
})
test('invalid, truncated and inconsistent counter planes are rejected',async()=>{
  for(const raw of [[0], [0,0x3c00], [0x3800,0],[0x7c00,0]]){
    await assert.rejects(count({extensionData(){return new Uint16Array(raw)}},frame(1,1)),/coverage/i)
  }
})
