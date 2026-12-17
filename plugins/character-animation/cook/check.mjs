// Pure Wasm packet, recipe, limit and deterministic replay checks.
// The SDK host separately checks package locks, grants and fuel.
import {buildHarness} from '../../../tools/cookcheck.mjs'
import {fileURLToPath} from 'node:url'
import assert from 'node:assert/strict'
const run=buildHarness(fileURLToPath(new URL('../',import.meta.url)))
const observed={calls:0,rejected:0,peakPages:0,largestPacket:0}
function execute(method,args={},files={}){
  const out=run(method,args,files)
  observed.calls++
  observed.peakPages=Math.max(observed.peakPages,out.pages)
  observed.largestPacket=Math.max(observed.largestPacket,out.bytes)
  assert.ok(out.pages<=1024 && out.bytes<=32*1048576)
  if(out.hashes.source)assert.equal(out.report.sourceSha256,out.hashes.source)
  assert.equal(Object.hasOwn(out.files,'config'),false)
  return out
}
function repeat(method,args={},files={}){
  const first=execute(method,args,files),again=execute(method,args,files)
  assert.deepEqual(first.report,again.report)
  assert.deepEqual(first.hashes,again.hashes)
  return first
}
function reject(method,args,files,why){
  assert.throws(()=>run(method,args,files),why)
  observed.rejected++
}
const {report:spec}=repeat('describe')
assert.deepEqual(Object.keys(spec.methods),['compile','create','describe','edit','probe','validate'])
const docs={}
for(const preset of ['guide','limb','attention','dialogue','cycles']){
  const {files,report:r}=repeat('create',{preset})
  const {files:derived,report:v}=repeat('compile',{},files)
  const preview=repeat('probe',{},files)
  const valid=execute('validate',{},files)
  assert.deepEqual(Object.keys(valid.files),[])
  assert.equal(valid.report.sourceSha256,v.sourceSha256)
  assert.deepEqual(derived.source,files.source)
  assert.deepEqual(r.sourceSha256,v.sourceSha256)
  if(preset==='attention'){
    assert.equal(preview.files.request.apply,false)
    assert.deepEqual(preview.files.request,derived.request)
  }else{
    assert.ok(preview.files.case.ticks>0 && preview.files.case.calls.length>0)
    assert.ok(derived.entities.length>0)
  }
  docs[preset]=files
}
const {guide,limb,attention,dialogue,cycles}=docs
const source=execute('compile',{},guide)
assert.equal(source.report.plantMask,3)
assert.equal(source.report.jointCount,16)
assert.deepEqual(source.report.skipped,['eyes'])
assert.deepEqual(source.files.profile.rig,source.files.entities[0].components.Rig)
const {files:change}=repeat('edit',{expectedSha256:source.report.sourceSha256,
    patch:{scale:1.5,grips:{round:null,soft:[.1,.2,.3,.4,.5]}},
    replace:[{path:['chains',0,'swing'],value:1.25}]},guide)
assert.deepEqual(Object.keys(change.source.grips),['soft'])
assert.equal(change.source.chains[0].swing,1.25)
assert.equal(guide.source.chains[0].swing,1.33)
const rescaled=execute('compile',{},change)
assert.ok(Math.abs(rescaled.report.reachMetres.soleL[1]/source.report.reachMetres.soleL[1]-1.5)<1e-10)
const reach=execute('probe',{effector:'palmL',target:[.405,1.235,.46]},guide)
assert.equal(reach.report.slot,2)
assert.equal(reach.files.case.calls[0].method,'reach')
const seal=execute('probe',{time:.85},dialogue)
assert.equal(seal.report.preview.cue,5)
assert.deepEqual(seal.report.preview.mouth,[0,0,0,1])
const edge=execute('probe',{time:63.5/60},dialogue)
assert.equal(edge.files.case.entities.length,4)
const edited=execute('edit',{replace:[{path:['cues',4,1],value:'FV'}]},dialogue)
assert.ok(execute('probe',{time:.85},edited.files).report.preview.mouth[3]<.8)
const watch=execute('compile',{},attention)
assert.equal(watch.report.steadyUpperBound,2)
assert.equal(watch.report.fadeUpperBound,3)
assert.equal(watch.report.rankEveryTicks,12)
assert.equal(watch.files.request.plan.keep.length,1)
const track=structuredClone(cycles.source)
const samples={asset:'runner',digest:'a'.repeat(64),rows:track.rows}
delete track.rows
track.asset=samples.asset
track.digest=samples.digest
const descriptor=execute('create',{source:track})
assert.equal(descriptor.report.validated,'descriptors only')
const indexed=repeat('compile',{},{source:track,samples})
assert.equal(indexed.report.samples,32)
assert.deepEqual(indexed.files.entities,execute('compile',{},cycles).files.entities)
assert.deepEqual(indexed.report.clips,['','wait','walk'])
const clips=structuredClone(cycles.source.clips)
clips[1].contacts={left:[[0,.25]]}
clips[1].distance=[[0,.6],[.25,0],[.5,.3],[1,0]]
const segmented=execute('compile',{},execute('edit',{patch:{clips}},cycles).files)
assert.equal(segmented.report.analysis.walk.segments,3)
const late=segmented.files.entities[2].components.MotionPage.samples[14*16][2]
assert.equal(late&1,0)
const distanceProbe=execute('probe',{segment:2,distance:.25,path:[[0,.1],[.1,.2],[.2,.45]],slope:[.4,0]},cycles)
const motionInput=distanceProbe.files.case.entities.at(-1).components.Mover.input
assert.deepEqual(motionInput[2],[.2,.45,1,1])
assert.equal(motionInput[3][3],.25)
assert.deepEqual(motionInput[5],[.4,0,2,0])
const parts={source:track,samples:{...samples,rows:{wait:samples.rows.wait}},samples2:{...samples,rows:{walk:samples.rows.walk}}}
const partial=execute('compile',{},parts)
assert.deepEqual(partial.files.entities,indexed.files.entities)
reject('compile',{},{...parts,samples2:samples},/duplicate/)
reject('compile',{},{...parts,samples2:{...parts.samples2,digest:'d'.repeat(64)}},/mismatch/)
reject('probe',{path:[[1,2],[3,4]]},cycles,/path/)
const invalid=[
  ['edit',{expectedSha256:'incorrect',patch:{id:'valid'}},guide,/stale/],
  ['edit',{patch:{quality:5}},guide,/unsupported/],
  ['edit',{replace:[{path:['joints',99],value:0}]},guide,/does not exist/],
  ['edit',{replace:[{path:['joints',0,'name'],value:'head'}]},guide,/ambiguous/],
  ['edit',{patch:{pairs:[['hip','hip']]}},guide,/symmetry/],
  ['edit',{replace:[{path:['joints',1,'parent'],value:'wrist.L'}]},guide,/cyclic/],
  ['edit',{patch:{springs:[{joint:'knee.L'}]}},guide,/free child/],
  ['edit',{patch:{digits:[{hand:'palmL',finger:1,joint:'head'}]}},guide,/descend/],
  ['edit',{patch:{scale:0}},guide,/scale/],
  ['edit',{patch:{joints:Array(49).fill({})}},guide,/48/],
  ['edit',{patch:{chains:Array(13).fill({})}},guide,/12/],
  ['edit',{replace:[{path:['joints',1,'position'],value:[0,1,0]}]},limb,/degenerate/],
  ['probe',{effector:'tail'},guide,/effector/],
  ['probe',{time:3},dialogue,/time/],
  ['edit',{patch:{duration:100,fps:120}},dialogue,/8192/],
  ['edit',{patch:{cues:[[.4,'EE',.1],[.3,'AA',.1]]}},dialogue,/order/],
  ['edit',{patch:{cues:[[.2,'unknown',.1]]}},dialogue,/viseme/],
  ['edit',{patch:{duration:80,cues:Array(65).fill([20,'AA',80])}},dialogue,/overlap/],
  ['edit',{patch:{cadences:[0]}},attention,/cadences/],
  ['edit',{patch:{plan:{owner:'gone'}}},attention,/selected/],
  ['edit',{patch:{apply:true}},attention,/unsupported/],
  ['edit',{patch:{profiles:{body:{options:{mesh:[1]}}}}},attention,/unsupported/],
  ['compile',{},{source:track},/samples/],
  ['compile',{},{source:track,samples:{...samples,digest:'b'.repeat(64)}},/mismatch/],
  ['probe',{mandatory:4},cycles,/mandatory/],
  ['edit',{patch:{fallback:'turn'}},cycles,/fallback/],
  ['edit',{replace:[{path:['rows','wait',1,'seconds'],value:.111}]},cycles,/uniform/],
  ['edit',{patch:{features:['unmapped']}},cycles,/missing feature/],
  ['validate',{},{source:{mime:'application/json',data:Buffer.alloc(524289,32)}},/byte limit/],
  ['validate',{},{source:{mime:'application/json',data:Buffer.from('[')}},/source/],
  ['validate',{source:guide.source},guide,/exactly one source/]
]
for (const [method,args,files,why] of invalid) reject(method,args,files,why)
if(process.argv.includes('--limits')){
  const maximum=execute('compile',{source:{...dialogue.source,duration:81.91,fps:100}})
  assert.equal(maximum.report.frames,8192)
  assert.equal(maximum.files.entities.length,129)
  const n=2048
  const rows=Array.from({length:n+1},(_,j)=>({seconds:j/64,looping:true,path:[0,j/64,0],points:{ankle:[.2,0,-.1]},contacts:['ankle']}))
  const maxMotion={version:1,kind:'motion',id:'complete',features:['ankle'],contacts:['ankle'],clips:[{name:'walk'}],fallback:'walk',rows:{walk:rows}}
  const pages=execute('compile',{},{source:maxMotion})
  assert.equal(pages.report.pages,128)
  assert.equal(pages.report.samples,2048)
  for(const row of rows)row.looping=false
  reject('compile',{},{source:maxMotion},/128 pages/)
}
console.log(JSON.stringify(observed))
