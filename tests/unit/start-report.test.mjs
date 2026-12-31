import assert from 'node:assert/strict'
import {test} from 'node:test'
import {profileCheck} from '../runtime/profile.mjs'
import {startReport} from '../runtime/start-report.mjs'

const checks=(...failed)=>['p95','simulation.progress','player.errors','profile'].map(assert=>({assert,pass:!failed.includes(assert)}))
const metrics={firstPlayableMs:900,ticks:175,rate:4,seconds:5}

test('a slow computer is no reason against an export that runs',()=>{
  const said=startReport({checks:checks('p95','simulation.progress'),metrics})
  assert.deepEqual(said,{verdict:'pass',failed:[],firstPlayableMs:900,ticks:175,framesPerSecond:4})
})

test('an export that stands still, reports an error or asks another server fails',()=>{
  for(const ticks of [undefined,0,2])assert.deepEqual(startReport({checks:checks(),metrics:{...metrics,ticks}}).failed,['simulation.progress'])
  assert.deepEqual(startReport({checks:checks('player.errors'),metrics}).failed,['player.errors'])
  assert.equal(startReport({checks:checks(),metrics,errors:['unreachable']}).verdict,'fail')
  assert.equal(startReport({checks:checks(),metrics,external:['https://example.org']}).verdict,'fail')
})

test('verify --play under own:true passes when a compact GPU legitimately auto-selects compact',()=>{
  const compactOwn=profileCheck('compact','standard',true)
  assert.deepEqual(compactOwn,{assert:'profile',observed:'compact',pass:true})
  assert.deepEqual(profileCheck('standard','standard',true),{assert:'profile',observed:'standard',pass:true})
  for(const missing of ['',null,undefined]){
    assert.equal(profileCheck(missing,'standard',true).pass,false)
  }
  // Explicit profile measurements (own:false) still require an exact match.
  assert.equal(profileCheck('compact','standard',false).pass,false)
  assert.equal(profileCheck('standard','standard',false).pass,true)

  const reportChecks=[
    compactOwn,
    {assert:'player.errors',observed:[],pass:true},
    {assert:'p95',observed:28,limit:18,pass:false},
  ]
  const said=startReport({checks:reportChecks,metrics})
  assert.deepEqual(said,{verdict:'pass',failed:[],firstPlayableMs:900,ticks:175,framesPerSecond:4})
})
