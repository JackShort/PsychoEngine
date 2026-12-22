// The test harness instantiates a fresh tool guest for every call.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve,dirname} from 'node:path'
import {fileURLToPath} from 'node:url'
import {buildHarness} from '../../../tools/cookcheck.mjs'

const home=dirname(fileURLToPath(import.meta.url))
const exec=buildHarness(resolve(home,'..'))
const fixture=name=>JSON.parse(readFileSync(resolve(home,'fixtures/'+name+'.json')))
const usage={calls:0,bytes:0,pages:0}
const run=(method,args={},files={})=>{
  const r=exec(method,args,files)
  usage.calls++
  for(const key of ['bytes','pages'])usage[key]=Math.max(usage[key],r[key])
  return r
}
const desc=run('describe').report
assert.equal(desc.id,'fluids')
assert.deepEqual(desc.materials,fixture('materials'))
for(const [method,{example}]of Object.entries(desc.methods))run(method,example)
let calls=0
const knownWork={fire:3070000,flood:692800,fountain:3205600,volcano:3102800,vortex:3109900,
 campfire:3283000,blaze:3283000,burst:1096000,mud:1398400}
const context={entities:['baffle']}
for(const preset of desc.presets){
  const {files,hashes,report}=run('create',{preset,...context})
  assert.deepEqual(files.source,fixture(preset))
  assert.equal(hashes.source,report.documentSha256)
  assert.equal(report.allocation.work,knownWork[preset])
  assert.equal(report.ok,true)
  assert.equal(files.plan.probe===undefined,preset==='fire')
  assert.deepEqual(run('validate',context,{source:files.source}).report,report)
  assert.deepEqual(run('create',{preset,...context}).hashes,hashes)
  assert.equal(run('compile',{...context,source:files.source}).hashes.plan,hashes.plan)
  let index=0
  for(const row of files.source.regions){
    const base=files.plan.calls[index++]
    assert.equal(base.method,'create')
    assert.equal(base.args.region,files.plan.ids[row.id])
    assert.equal(base.args.material,files.plan.ids[row.material])
    assert.equal(base.args.solver,desc.solvers.indexOf(row.solver)+1)
    const mat=files.plan.calls[index++]
    assert.equal(mat.method,'material')
    assert.deepEqual(mat.args,{region:base.args.region,...desc.materials[row.material],...row.response})
    for(const method of ['radiator','detail'])if(row[method]){
      const entry=files.plan.calls[index++]
      assert.equal(entry.method,method)
      assert.deepEqual(entry.args,{...row[method],region:base.args.region})
    }
    const fine=(report.allocation.detail||[]).find(x=>x.region===base.args.region)
    assert.equal(!!fine,row.detail?.enabled===true)
    if(fine)for(const [profile,bricks] of [['standard',512],['compact',128]]){
      const {cells,capacityM3}=fine[profile]
      assert(cells[0]*cells[1]*cells[2]<=512*bricks)
      if(row.detail.capacity)assert(capacityM3>.999*row.detail.capacity)
    }
    for(const group of ['emitters','drains','colliders','fields','watchers']){
      const common=group==='fields'?(files.source.sharedFields||[]):[]
      for(const input of [...common,...(row[group]||[])]){
        const entry=files.plan.calls[index++]
        assert.equal(entry.method,group==='watchers'?'watch':group.slice(0,-1))
        const {nozzle,...plain}=input,owner={region:base.args.region}
        assert.deepEqual(entry.args,{...plain,...owner,id:files.plan.ids[input.id]})
        if(nozzle){
          const next=files.plan.calls[index++]
          assert.equal(next.method,'nozzle')
          assert.deepEqual(next.args,{...nozzle,...owner,source:files.plan.ids[input.id]})
        }
      }
    }
  }
  calls+=index
  assert.equal(index,files.plan.calls.length)
  const shifted=run('translate',{expected:hashes.source,offset:[2,-1,5],...context},{source:files.source})
  const moved=shifted.files.source
  assert.deepEqual(shifted.report.ids,report.ids)
  assert.deepEqual(moved.regions[0].center,files.source.regions[0].center.map((v,i)=>v+[2,-1,5][i]))
  if(preset==='fire') assert.deepEqual(moved.regions[0].colliders,files.source.regions[0].colliders)
  const spot=files.source.regions[0].emitters[0].nozzle?.center
  if(spot)assert.deepEqual(moved.regions[0].emitters[0].nozzle.center,spot.map((v,i)=>v+[2,-1,5][i]))
  if(preset==='vortex')assert.deepEqual(moved.sharedFields[0].center,[2,.8,5])
  const again=run('compile',{source:moved,...context})
  assert.equal(shifted.hashes.source,again.report.documentSha256)
  assert.equal(shifted.hashes.plan,again.hashes.plan)
  assert.equal(shifted.report.allocation.work,report.allocation.work)
}
assert.equal(calls,59)
const flood=run('create',{preset:'flood'}),source=flood.files.source
const {report,files}=run('edit',{
 expected:flood.hashes.source,
 ops:[{op:'add',path:'/materials',value:{brine:{density:1100}}},
      {op:'replace',path:'/regions/0/material',value:'brine'},
      {op:'replace',path:'/regions/0/emitters/0/flowM3s',value:.75}]
},{source})
assert.equal(files.plan.calls[1].args.density,1100)
assert.equal(report.diagnostics[0].requestedInM3s,.75)
assert.equal(report.allocation.cells,flood.report.allocation.cells)
assert.equal(run('budget',{source,active:{passes:12}}).report.allocation.project.passes,12+desc.resources.passes)
assert.throws(()=>run('edit',{ops:[{op:'remove',path:'/regions/0'}],expected:'stale'},{source}),/expected/)
let rejected=0
function bad(preset,patch,where,extra={}){
  const source=fixture(preset)
  Object.assign(source.regions[0],patch)
  const args={...context,...extra,source}
  const r=run('validate',args)
  assert.equal(r.report.ok,false,JSON.stringify(patch))
  assert.match(r.report.issues[0],where)
  assert.equal(Object.keys(r.files).length,0)
  assert.throws(()=>run('compile',args),where)
  rejected++
}
for(const [patch,where] of [
 [{resolution:[24,24,24]},/320/],
 [{resolution:[3,3,1]},/resolution/],
 [{requires:['atmosphere']},/atmosphere/],
 [{maxSpeed:100},/maxSubsteps/],
 [{required:4},/required/],
 [{mode:'visual',required:1},/required/],
 [{colliders:[{id:'plank',half:[.01,.3,.3]}]},/thinner/],
 [{colliders:[{id:'plank',shape:3}]},/target/],
 [{rotation:[1,0,0,0]},/yaw/],
 [{rotation:[1,0,0,1]},/quaternion/],
 [{emitters:[{id:'a',start:30,end:3}]},/precedes/],
 [{emitters:[{id:'a',velocity:[5,5,1]}]},/maxSpeed/],
 [{emitters:[{id:'a'}],drains:[{id:'a'}]},/duplicates/],
 [{emitters:[{id:'f69000'},{id:'f28164'}]},/collision/],
 [{watchers:[{id:'meter'}]},/liquid/],
 [{fields:[{id:'f',kind:9},{id:'g',kind:9}]},/custom/],
 [{fields:[{id:'f',axis:[0,0,0]}]},/axis/],
 [{initialVolume:.5},/initialVolume/],
 [{particles:24},/particles/],
 [{iterations:16},/work/],
 [{terrain:true},/terrain/],
 [{material:'unknown'},/undefined/],
 [{response:{tint:[100,0,0]}},/tint/]
])bad('fire',patch,where)
bad('fire',{},/missing/,{entities:[]})
for(const [patch,where] of [
 [{detail:{}},/explicit enabled/],
 [{detail:{enabled:true,share:3}},/share/],
 [{detail:{enabled:true,flameK:20}},/flameK/],
 [{detail:{enabled:true,sparkle:1}},/unknown/],
 [{mode:'gameplay',detail:{enabled:true}},/detail requires/],
 [{solver:'gas2d',resolution:[4,5,1],detail:{enabled:true}},/detail requires/],
 [{emitters:[{id:'a',nozzle:{half:[.1,.1,.1]}}]},/nozzle/]
])bad('fire',patch,where)
bad('campfire',{emitters:[{id:'a',nozzle:{source:3}}]},/nozzle/)
{
  const pair=fixture('campfire')
  pair.regions.push({...pair.regions[0],id:'second',emitters:[],resolution:[2,2,2]})
  pair.regions[0].resolution=[4,4,4]
  assert.match(run('validate',{source:pair}).report.issues[0],/share/)
  for(const r of pair.regions)r.detail.share=2
  assert.equal(run('validate',{source:pair}).report.allocation.detail.length,2)
  const lost=fixture('campfire')
  Object.assign(lost.regions[0].emitters[0],{center:[.2,.5,.2],half:[.05,.05,.05]})
  assert.match(run('validate',{source:lost}).report.warnings[0],/covers no cell/)
}
bad('flood',{openFaces:12},/openFaces/)
bad('flood',{fields:[{id:'gas',kind:7}]},/gas/)
bad('flood',{slope:[4,0,0]},/slope/)
bad('flood',{watchers:[{id:'meter',enter:.5,exit:.6}]},/enter/)
bad('flood',{},/project limit/,{active:{passes:121}})
bad('fountain',{returnTicks:73},/returnTicks/)
bad('fountain',{initialVolume:.001},/supply/)
bad('fountain',{emitters:[{id:'a',supply:1},{id:'b',supply:1}]},/delayed/)
bad('fountain',{particles:97},/particles/)
assert.throws(()=>run('create',{preset:'fire'},{source}),/choose/)
assert.throws(()=>run('translate',{offset:[20001,0,0]},{source}),/offset/)
console.log(JSON.stringify({id:desc.id,presets:desc.presets,calls,rejected,usage}))
