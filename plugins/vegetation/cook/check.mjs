// Run from an installed-source checkout. An optional second argument points
// to a local Vegetation evidence directory containing the four habitat plans.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {fileURLToPath} from 'node:url'
import {join} from 'node:path'
import {buildHarness} from '../../../tools/cookcheck.mjs'
const folder=fileURLToPath(new URL('../',import.meta.url))
const input=p=>JSON.parse(readFileSync(p))
const run=buildHarness(folder)
const loads=[]
function twice(method,args={},docs={}){
  const a=run(method,args,docs),b=run(method,args,docs)
  for(const key of ['report','hashes','files','bytes','pages'])assert.deepEqual(a[key],b[key],method+' '+key)
  loads.push({method,pages:a.pages,bytes:a.bytes})
  return a
}
function reject(method,args={},docs={},why=/vegetation/){
   assert.throws(()=>run(method,args,docs),why)
   rejected++
}
let rejected=0,proof=null
const index=twice('describe').report
assert.equal(index.species.length,17)
assert.equal(index.biomes.length,8)
assert.deepEqual(twice('describe',{habitat:'woodland',heightM:[15,20]}).report.species.map(x=>x.id),['valley-oak','spruce'])
const recipes={}
for(const id of index.species.map(x=>x.id).concat(index.biomes)){
  const entry=twice('create',{preset:id})
  const {source}=entry.files
  assert.equal(entry.hashes.source,entry.report.canonicalSha256)
  assert.deepEqual(twice('validate',{},entry.files).report,entry.report)
  const p=twice('compile',{},entry.files)
  if(source.biome){
     assert.ok(p.files.scatter.batches.length)
     assert.equal(p.files.scatter.batches.reduce((a,b)=>a+b.args.slice.limit,0),p.report.scatterCentres)
  }else{
     recipes[id]=source
     assert.equal(p.files.profile.heightM,source.trunk.heightM)
     const s=twice('sample',{variant:1,ages:[0,0.5,1],days:[0,100,250,364]},entry.files)
     assert.ok(s.files.samples.growth.at(-1).stemLengthM>=0.94*source.trunk.heightM)
  }
}
const oak={source:recipes['valley-oak']}
const first=twice('edit',{patch:{id:'hill-oak',seed:32,trunk:{heightM:12},flowers:{density:0.38}}},oak)
assert.equal(first.files.source.trunk.radiusM,1.2)
assert.equal(first.files.source.trunk.heightM,12)
assert.equal(twice('compile',{slot:11,species:12345,guild:1},first.files).files.profile.species,12345)
assert.equal(twice('sample',{days:[120]},first.files).files.samples.season[0].matureFlowering,1)
const w=twice('create',{preset:'woodland'}).files
const blend=twice('edit',{patch:{blend:{axis:'x',neighbour:'meadow',atM:12,widthM:10},density:0.81},
                          layer:{name:'cover',fields:{densityHa:3350}}},w)
assert.equal(blend.report.candidates,2214)
const wide=twice('create',{preset:'woodland',patch:{bounds:[0,0,640,640],density:0.019,cellM:40,
              blend:{axis:'z',widthM:4,atM:320,neighbour:'woodland'}}})
const budget=twice('compile',{},wide.files)
assert.equal(budget.report.cells,256)
assert.ok(budget.report.batches>2)
for(const {args:{items,slice},records} of budget.files.scatter.batches){
 assert.ok(slice.limit<=2048&&items.length<=64&&records.length===items.length)
}
for(const patch of [
 {trunk:{count:0}},{trunk:{heightM:121}},{growth:{ageSize:[0.1,0.4,0.3,0.6,1]}},
 {bark:{color:'#zyx'}},{grant:{distribute:true}},{roots:{lengthM:-1}},
 {seed:'random'},{leaves:{tiltDeg:[40,-10]}},{branches:{levels:6}},{wind:{stifness:[0.7,0.5,0.2]}},
 {growth:{leafOn:[50,290],leafOff:[260,295]}},{growth:{leafOn:[20,20]}},{canopy:{radiusM:32}},
 {budget:{joints:257}},{collision:1},{template:'unregistered'},{id:'__proto__'}
])reject('edit',{patch},oak)
for(const patch of [
 {bounds:[0,0,0,4]},{bounds:[0,0,640,720]},{density:12},{cellM:0},{blend:{axis:'y'}},
 {landmarks:[{at:[0,0]}]}, {rules:{foo:12}}, {roads:[{width:1,points:[[0,0]]}]},
 {density:1,book:{version:0}},{biome:'missing'}
])reject('edit',{patch},w)
for(const layer of [{name:'bog',fields:{densityHa:20}},{name:'canopy',fields:{species:{a:0}}},{name:'cover',fields:{cluster:0}}])reject('edit',{layer},w)
reject('validate')
reject('create',{preset:'missing'})
reject('validate',{}, {...oak,extra:{}})
reject('sample',{days:[365]},oak)
reject('compile',{slot:0},oak)
reject('compile',{guild:0},oak)
reject('compile',{species:4},oak)
reject('compile',{slot:1},w)
reject('sample',{},w)
reject('validate',{},{source:{text:'q'.repeat(512*1024)}},/512 KiB/)
if(process.argv[2]){
 const base=process.argv[2], rows=[]
 const book=input(join(base,'grove/models.json'))
 for(const [i,id] of ['valley-oak','spruce','poppy','reed','fern','fescue'].entries()){
    const options={slot:i+1,species:i+101,guild:[1,2,3,4,3,3][i]}
    assert.deepEqual(twice('compile',options,{source:recipes[id]}).files.profile,book.profiles[i])
 }
 for(const scene of ['woodland','jungle','meadow','alien']){
   const plan=input(join(base,scene,'plan.json'))
   const out=twice('compile',{}, {source:plan.configuration})
   const ids=new Set(plan.rows.map(r=>r[0]))
   assert.equal(ids.size,out.report.candidates)
   for(const batch of out.files.scatter.batches)for(const row of batch.records){
      for(let i=0;i<row.wanted;i++)assert.ok(ids.delete(row.key+'/'+i))
   }
   for(const landmark of plan.configuration.landmarks||[])assert.ok(ids.delete(plan.configuration.id+'/landmark/'+landmark.key))
   assert.equal(ids.size,0)
   rows.push({scene,candidates:out.report.candidates,centres:out.report.scatterCentres})
 }
 proof={profiles:6,rows,ids:rows.reduce((s,r)=>s+r.candidates,0)}
}
console.log(JSON.stringify({species:index.species.length,biomes:index.biomes.length,rejected,paired:loads.length,
  maxPages:Math.max(...loads.map(x=>x.pages)),maxPacket:Math.max(...loads.map(x=>x.bytes)),proof}))
