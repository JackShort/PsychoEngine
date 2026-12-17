// Fresh Wasm per request. Check framing, determinism, geometry and authoring errors.
import assert from 'node:assert/strict'
import {dirname, resolve} from 'node:path'
import {fileURLToPath} from 'node:url'
import {buildHarness} from '../../../tools/cookcheck.mjs'

const exec = buildHarness(resolve(dirname(fileURLToPath(import.meta.url)), '..'))
const usage = {calls: 0, bytes: 0, pages: 0}
function run(name, args = {}, files = {}) {
  const result = exec(name, args, files)
  usage.calls++
  for (const key of ['bytes', 'pages']) usage[key] = Math.max(usage[key], result[key])
  return result
}
const describe = run('describe').report
assert.equal(describe.id, 'ocean')
for (const [method, {example}] of Object.entries(describe.methods)) run(method, example)
for (const preset in describe.presets) {
  const {report, files, hashes} = run('create', {preset})
  assert.equal(report.ok, true)
  assert.deepEqual(run('create', {preset}).hashes, hashes)
  assert.equal(hashes.source, report.documentSha256)
  assert.deepEqual(files.source.sea, describe.presets[preset])
  const source = files.source
  assert.equal(run('compile', {source}).hashes.plan, hashes.plan)
  assert.deepEqual(run('validate', {}, {source}).report, report)
  assert.equal(files.plan.probe.id, 'ocean')
  assert.deepEqual(files.plan.calls[0], {method:'configure',tick:1,args:source.sea})
  assert.equal(files.plan.probe.case.calls.at(-1).method, 'sample')
  assert.equal(report.hulls.length, source.hulls.length)
}
const passage = run('create', {preset:'passage'})
const {source} = passage.files
const hull = passage.report.hulls[0]
assert.ok(hull.canFloat)
assert.ok(Math.abs(hull.originAboveWaterM) < .01)
assert.ok(Math.abs(hull.columnForcesN.reduce((a,b) => a+b,0)-9.81*hull.massKg) < 1e-7)
const {files, report} = run('edit', {
  expected: passage.report.documentSha256, ops:[
    {op:'test',path:'/hulls/0/id',value:'packet'},
    {op:'replace',path:'/hulls/0/massKg',value:142000},
    {op:'add',path:'/ripples/-',value:{tick:80,point:[2,0],radius:1,amplitude:.4}},
    {op:'replace',path:'/sea/sources',value:503}
  ]
}, {source})
assert.equal(files.plan.calls.length, 2)
assert.equal(files.plan.probe.case.calls.length, 2)
assert.ok(report.hulls[0].draftM > hull.draftM)
assert.ok(report.warnings.some(q => q.includes('muted')))
assert.notEqual(report.documentSha256,passage.report.documentSha256)
assert.equal(run('trim',{source:files.source}).report.hulls[0].draftM,report.hulls[0].draftM)
assert.equal(run('spectrum',{preset:'still'}).report.spectrum.estimatedSignificantHeightM, 0)
assert.equal(run('spectrum',{source,weatherWind:10,volumeVelocity:[-50,4]}).report.spectrum.clipped, true)
const reversed=run('spectrum',{source,weatherWind:-4}).report.spectrum
assert.ok(reversed.effectiveWindMps[0]>0)
assert.throws(()=>run('spectrum',{source,weatherWind:11}),/weatherWind/)
const active = run('spectrum',{source,weatherWind:.4,volumeVelocity:[.2,0]}).report.spectrum
assert.ok(active.windSpeedMps < passage.report.spectrum.windSpeedMps)
assert.ok(active.windVarianceM2 < passage.report.spectrum.windVarianceM2)
const repeat = run('create',{preset:'shore'}).files.source.ripples[0]
const ripples = Array.from({length:96}, (_,i) => ({...repeat,tick:1+Math.floor(i/8)*20}))
assert.equal(run('compile',{source:{...source,ripples}}).files.plan.calls.length, 97)
for(const patch of [
  {schema:2}, {extra:0}, {sea:{...source.sea,seed:-1}}, {sea:{...source.sea,wind:[0]}},
  {hulls:[...source.hulls,...source.hulls]}, {hulls:[{...source.hulls[0],hull:{columns:[[0,0,1,3]]}}]},
  {hulls:[{...source.hulls[0],hull:{center:[0,0,0]}}]}, {ripples:[...ripples,repeat]},
  {ripples:Array(9).fill(repeat)}, {ripples:[{...repeat,tick:5},repeat]}
]) {
  const invalid={...source,...patch}
  const check=run('validate',{}, {source:invalid}).report
  assert.equal(check.ok,false)
  assert.ok(check.issues[0].length)
  assert.throws(()=>run('compile',{source:invalid}))
}
const remove = {op:'remove',path:'/hulls/0'}
assert.throws(() => run('edit',{ops:[remove],expected:'obsolete'},{source}),/expected/)
assert.throws(() => run('edit',{ops:[remove,remove]},{source}),/ops/)
assert.throws(() => run('validate',{preset:'lagoon'},{source}),/choose/)
assert.throws(() => run('create',{preset:'lake'}),/preset/)
assert.throws(() => run('edit',{ops:Array(33).fill(remove)},{source}),/32/)
console.log(JSON.stringify({id:describe.id,presets:Object.keys(describe.presets),usage}))
