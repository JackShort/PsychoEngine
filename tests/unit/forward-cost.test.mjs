import {test} from 'node:test'
import assert from 'node:assert/strict'
import {analyzeForward,featureEnabledInReport} from '../runtime/forward-cost.mjs'

function buildTrial(){
  const baselineRows=[]
  for(let id=10;id<32;id++){
    // Simulate Metal 3 overlapped baseline: 65 ms total, 59 ms forward, 55 ms atmosphere/transfer.
    baselineRows.push([id,65,1,2,2,3,59,1,56,55,1,55])
  }
  const slots=[],rows=[]
  let nextId=40
  const effects={
    meshTracing:{gpu:22,forward:20,gi:2},
    softShadows:{gpu:8,forward:8,gi:0},
    ambientOcclusion:{gpu:4,forward:0,gi:0},
  }
  for(const [feature,delta] of Object.entries(effects)){
    for(let b=0;b<2;b++){
      for(const on of b%2?[false,true,true,false]:[true,false,false,true]){
        const id=nextId
        nextId+=2
        slots.push([id,feature,on?1:0])
        const drift=b*.5 // linear drift cancels in ABBA/BAAB
        rows.push([
          id,
          (on?65:65-delta.gpu)+drift,
          1,2,2,
          (on?3:3-delta.gi),
          (on?59:59-delta.forward)+drift,
          1,56,55,1,55,
        ])
      }
    }
  }
  const meta=[
    {feature:'meshTracing',applicable:true},
    {feature:'softShadows',applicable:true},
    {feature:'ambientOcclusion',applicable:true},
    {feature:'sunDetail',applicable:false,reason:'Disabled in fixture'},
  ]
  return {baselineRows,slots,rows,meta}
}

test('analyzeForward ranks features by overlap-immune whole-frame GPU ABBA median',()=>{
  const {baselineRows,slots,rows,meta}=buildTrial()
  const r=analyzeForward(rows.slice().reverse(),slots,baselineRows,meta,'standard')
  assert.equal(r.verdict,'pass')
  assert.equal(r.coverage,1)
  assert.equal(r.baseline.overlap.overlapped,true)
  assert.deepEqual(r.breakdown.map(b=>b.feature),['meshTracing','softShadows','ambientOcclusion','sunDetail'])
  assert.equal(r.breakdown[0].gpuBlockMedianMs,22)
  assert.equal(r.breakdown[0].gpuBlockIqrMs,0)
  assert.equal(r.breakdown[0].forwardBlockMedianMs,20)
  assert.equal(r.breakdown[0].giUpdateBlockMedianMs,2)
  assert.equal(r.breakdown[1].gpuBlockMedianMs,8)
  assert.equal(r.breakdown[2].gpuBlockMedianMs,4)
  assert.equal(r.breakdown[2].forwardBlockMedianMs,0)
  assert.equal(r.breakdown[3].applicable,false)
  assert.equal(r.explainedGpuMs,34)
  assert.equal(r.residualGpuMs,31)
})

test('analyzeForward flags lossy timestamp coverage as unavailable and inspects report shading keys',()=>{
  const {baselineRows,slots,rows,meta}=buildTrial()
  const lossy=analyzeForward(rows.slice(6),slots,baselineRows,meta,'standard')
  assert.equal(lossy.verdict,'unavailable')
  assert.ok(lossy.coverage<.9)
  const shading={
    meshTracing:{enabled:true},
    sunShadows:{softShadows:true,cascades:4},
    localSoftShadows:{enabled:false},
    ambientOcclusion:{enabled:true},
    sunDetail:{enabled:true},
    lightClusters:{enabled:true},
  }
  assert.equal(featureEnabledInReport(shading,'meshTracing'),true)
  assert.equal(featureEnabledInReport(shading,'softShadows'),true)
  assert.equal(featureEnabledInReport(shading,'localSoftShadows'),false)
  assert.equal(featureEnabledInReport(shading,'shadowCascades'),true)
  assert.equal(featureEnabledInReport(shading,'sunDetail'),true)
})
