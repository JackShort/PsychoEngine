import {test} from 'node:test'
import assert from 'node:assert/strict'
import {analyze} from '../runtime/gi-cost.mjs'

function fixture(){
  const slots=[],rows=[]
  for(let i=0;i<10;i++){
    for(const mode of i%2?[3,0,0,3]:[0,3,3,0]){
      const id=34+slots.length*2
      slots.push([id,mode])
      rows.push([id,mode?9:10,0,1,1,mode?4:.5,mode?5:6])
    }
  }
  return {slots,rows}
}
test('timestamps join by submitted id in either order and exclude the control probe cost',()=>{
  const {slots,rows}=fixture()
  const r=analyze(rows.reverse(),slots,'standard')
  assert.equal(r.metrics.gi,1.5)
  assert.equal(r.metrics.blockMedian,1)
  assert.equal(r.metrics.pairs,20)
  assert.equal(r.metrics.blocks,10)
  assert.equal(r.verdict,'pass')
  assert.equal(r.pairs[1].on,40)
})
test('lossy trials stay unavailable, signed differences survive, high tail trips budget',()=>{
  const {slots,rows}=fixture()
  rows[0][6]=4
  rows[3][6]=rows[5][6]=9
  assert.equal(analyze(rows,slots,'standard').pairs[0].integration,-1)
  assert.equal(analyze(rows,slots,'standard').verdict,'fail')
  assert.equal(analyze(rows,slots,'compact').verdict,'pass')
  rows[5][6]=NaN
  assert.equal(analyze(rows.slice(1),slots,'standard').verdict,'unavailable')
  assert.equal(analyze([],slots,'compact').metrics.gi,null)
})
