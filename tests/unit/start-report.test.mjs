import assert from 'node:assert/strict'
import {test} from 'node:test'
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
