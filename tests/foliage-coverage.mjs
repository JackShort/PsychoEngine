// Compare a pair of complete delayed-page probe reports, allowing
// changed foundation bytes, retaining every camera and material ID.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import {createHash} from 'node:crypto'

const args=process.argv.slice(2)
assert.equal(args.length,2,'Use node tests/foliage-coverage.mjs before.json after.json')
const [a,b]=args.map(name=>JSON.parse(fs.readFileSync(name)))
for(const key of ['profile','sectors','trials']){
  assert.notEqual(a[key],undefined,key)
  assert.deepEqual(a[key],b[key],key)
}
for(const key of ['scene','code','canopy','imports','wasm','bytes']){
  assert.notEqual(a.source[key],undefined,key)
  assert.equal(a.source[key],b.source[key],key)
}
assert(a.results.length>0)
assert.equal(a.results.length,b.results.length)
let paired=0
for(const [i,old] of a.results.entries()){
  const candidate=b.results[i]
  for(const key of ['first','internal','digest'])assert.deepEqual(old[key],candidate[key],key)
  assert.equal(old.stages.length,candidate.stages.length)
  for(const [j,stage] of old.stages.entries()){
    const current=candidate.stages[j]
    assert.equal(stage.name,current.name)
    assert.equal(stage.rows.length,current.rows.length)
    assert(stage.rows.length>0)
    for(const [k,row] of stage.rows.entries()){
      const shot=[stage.name,row.name,row.k,row.seconds,row.wind].join(' ')
      assert(row.before.hash&&row.after.hash&&row.margins.length>0,shot)
      assert.deepEqual(row,current.rows[k],shot)
      paired++
    }
  }
}
const rows=a.results[0].stages.find(s=>s.name==='all').rows
const subjects={}
for(const r of rows){
  const t=subjects[r.name]??={views:0,uncovered:0,excess:0,xor:0,erosion:{}}
  t.views++
  t.uncovered+=r.uncovered
  t.excess+=r.excess
  t.xor+=r.uncovered+r.excess
  for(const {radius,checked,missed} of r.margins){
    const m=t.erosion[radius]??={checked:0,missed:0}
    m.checked+=checked;m.missed+=missed
  }
}
const resultHash=createHash('sha256').update(JSON.stringify(a.results)).digest('hex')
console.log(JSON.stringify({profile:a.profile,paired,resultHash,subjects},null,2))
