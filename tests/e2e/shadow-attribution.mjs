// scripts/with-env python3 -B scripts/author.py tests/fixtures/bench-courtyard.venom --out target/cache
// scripts/with-env node tests/e2e/shadow-attribution.mjs target/cache
// Reconcile each submitted cascade with the renderer. Freeze one sample,
// highlight one row in the actual GPU overlay, then finish compiling the
// remaining surface variants without advancing the simulation.
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const {export:root,build}=JSON.parse(await readFile(join(process.argv[2],'author.json')))
const content='app-'+build
await fixture(async page=>{
  const output=await page.evaluate(async({client})=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const c=world.scene.entities.find(e=>e.components.Camera).components
    const base={eye:c.Transform.translation,target:c.Camera.target,fov:c.Camera.fov??50,alpha:1,debug:0,
      jitter:false,shadowCacheMiB:32,shadowAttribution:true}
    const profile=g.digest()
    const next=async opts=>{
      await draw({...base,...opts})
      const s=JSON.parse(r.report())
      return {a:s.sunShadowAttribution,visuals:s.geometry?.visuals?.shadowTriangles}
    }
    const first=await next({cut:true})
    const frozen=await next({freezeShadowAttribution:true,sun:[-.5,.8,.3]})
    const row=first.a.cascades.flatMap(l=>l.rows).filter(row=>row.bucket==='static').sort((a,b)=>a.instanceCount-b.instanceCount)[0]
    const diag=await r.diagnosticFrame(g,JSON.stringify({passes:['color'],overlays:['shadowCasters'],xray:true,
      shadowHighlight:row&&{rowId:row.rowId}}))
    const d=JSON.parse(diag.report)
    let blue=0
    for(let i=0;i<diag.shadowCasters.length;i+=4)if(diag.shadowCasters[i+3]&&diag.shadowCasters[i+2]>128)blue++
    const warm=await next({sun:[-.5,.8,.3]})
    const stamp=await next({sun:[-.5,.8,.3]})
    const toggled=await next({shadowAttribution:false})
    const kinds=[]
    const {compileLater}=await import('./'+client+'/pipelines.mjs')
    const original=GPUDevice.prototype.createRenderPipelineAsync
    let compiled=0,turns=0
    GPUDevice.prototype.createRenderPipelineAsync=function(desc) {
      compiled++
      return original.call(this,desc)
    }
    try {
      await compileLater(r,()=>true,step=>{
        if(++turns>=16)throw Error('Deferred surface compilation never completed')
        const kind=r.laterPipeline()
        if(kind!==undefined&&!kinds.includes(kind))kinds.push(kind)
        return step()
      })
    } finally { GPUDevice.prototype.createRenderPipelineAsync=original }
    if(compiled<1||r.laterPipeline()!==undefined)throw Error('Deferred surface pipeline not compiled')
    await next({shadowAttribution:false})
    return {first,frozen,warm,stamp,blue,kinds,row,diag:d,disabled:!toggled.a,unchanged:profile===g.digest()}
  },{client:content})
  const {first,frozen,warm,stamp,blue,kinds,row,diag,disabled,unchanged}=output
  for(const {a,visuals} of [first,frozen,warm,stamp]) {
    assert.equal(a.reconciliation.reconciles,true)
    assert.equal(a.reconciliation.deltaTriangles,0)
    assert.equal(a.reconciliation.visualsAttributedTriangles,a.frozen?first.visuals:visuals)
    for(const layer of a.cascades) {
      assert.equal(layer.submittedTriangles,layer.rows.reduce((n,row)=>n+row.submittedTriangles,0))
      for(let k=1;k<layer.rows.length;k++) assert.ok(layer.rows[k-1].submittedTriangles>=layer.rows[k].submittedTriangles)
    }
  }
  assert.ok(first.a.totalSubmittedTriangles>0)
  assert.deepEqual(frozen.a,{...first.a,frozen:true})
  assert.deepEqual(diag.sunShadowAttribution,frozen.a)
  assert.ok(warm.a.frame>first.a.frame)
  assert.equal(disabled,true)
  assert.equal(unchanged,true)
  assert.ok(row)
  assert.equal(diag.overlays.shadowCasters.strokes,12*row.instanceCount)
  assert.equal(diag.overlays.shadowCasters.available,true)
  assert.ok(blue>0)
  assert.ok(kinds.length>0)
  console.log('shadow attribution',first.a.reconciliation,'blue',blue,'kinds',kinds)
},{root,client:content,content,width:960,height:540,compact:false})
