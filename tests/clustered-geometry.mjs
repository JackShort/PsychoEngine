import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {fixture} from './harness.mjs'
import {shots} from './shots.mjs'
import {geometrySweep} from './geometry-residency.mjs'

const out=path.resolve(process.argv[2])
const state=JSON.parse(fs.readFileSync(path.join(out,'state.json')))
const compact=process.argv.includes('--compact')
const stem=compact?'compact-':''
const battle=Boolean(state.battle)
const viewport={width:battle?800:640,height:battle?500:400}
const entity=battle?'arch':'ridge'
const view=battle?shots.arch:{eye:[0,2.25,7.5],target:[0,2.25,0],fov:45}
const source=Object.fromEntries(['player_bg.wasm','world.json','scenery.json','orders.psbc'].map(file=>
  [file,createHash('sha256').update(fs.readFileSync(path.join(state.app,file))).digest('hex')]))
await fixture(async page=>{
  const snap=async name=>page.screenshot({path:path.join(out,stem+name+'.png')})
  const info=await page.evaluate(async()=>{
    const a=await navigator.gpu.requestAdapter()
    return {vendor:a.info.vendor,architecture:a.info.architecture,device:JSON.parse(r.report()).device}
  })
  const report=await geometrySweep({page,view,entity,snap,overview:battle?shots.overview:null,extra:true})
  const record=name=>report.samples.find(s=>s.name===name)
  const check=(name,pass,observed)=>report.checks.push({assert:name,pass:Boolean(pass),observed})
  const compare=['parent','partial','leaves','coarse','near','return']
  const counts=compare.map(s=>record(s).indices/3)
  const cold=record('parent'),mixed=record('partial'),full=record('leaves'),off=record('depth-off'),on=record('depth-on')
  check('feedback',report.samples.every(s=>s.feedback.every(([,frame,failed])=>frame>0&&!failed)),cold.feedback)
  check('subject',cold.subjects>0&&mixed.subjects>0&&full.subjects>0,[cold.subjects,mixed.subjects,full.subjects])
  if(!battle){
    check('stable.albedo',report.geometry.repeated.changed===0,report.geometry.repeated)
    check('out-of-order',cold.indices===record('out-of-order')?.indices,record('out-of-order')?.indices)
    check('mixed-cut',mixed.levels.length>1&&mixed.substitutions>0&&mixed.refined>0,mixed.levels)
    check('depth.rejected',off.indices>on.indices&&on.occluded>0,[off.indices/3,on.indices/3,on.occluded])
    check('error',full.indices>record('near').indices&&record('near').indices>record('return').indices,counts)
    check('frustum',full.frustum>0,full.frustum)
  }else{
    check('roster',report.samples.every(s=>s.soldiers===200&&s.mounts===40&&s.vehicles===8),
      [full.soldiers,full.mounts,full.vehicles])
  }
  const steady=record('coarse')
  check('coarse',cold.indices-cold.supportIndices===steady.indices&&steady.supportIndices===0,
    {counts,supportTriangles:cold.supportIndices/3})
  check('support.onlyOnMiss',report.samples.every(v=>v.supportIndices%3===0&&v.supportIndices<=v.indices&&
    (!v.supportIndices||v.substitutions>0)),report.samples.map(v=>v.supportIndices/3))
  report.verdict=report.checks.every(c=>c.pass)?'pass':'fail'
  Object.assign(report,{source,viewport,info,browser:page.context().browser().version(),compact,build:state.build})
  fs.writeFileSync(path.join(out,stem+'geometry.json'),JSON.stringify(report,null,2))
  console.log(report.verdict,report.geometry,'triangle counts',counts)
  const errors=report.checks.filter(c=>!c.pass)
  assert.deepEqual(errors,[])
},{root:state.app,client:'.',content:'.',compact,...viewport})
