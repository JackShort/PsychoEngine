// Render one built scene with each material block format the adapter offers
// and with the RGBA8 fallback, forcing the choice through Renderer.connect.
// Checks the device report, the material memory and that every format shows
// the RGBA8 picture within a block-compression margin.
//
//   node tests/texture-formats.mjs [--root=target] [--content=demo] [--client=client] [--compact=1]
//     [--out=<folder for summary.json>]
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {fixture} from './harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const root=opts.root??'target',content=opts.content??'demo',client=opts.client??'client'
const compact=opts.compact==='1'
const names={bc7:'bc7-rgba-unorm',astc:'astc-4x4-unorm',etc2:'etc2-rgba8unorm',rgba8:'rgba8-unorm'}
const runs={}
for(const textures of [undefined,'bc7','astc','etc2','rgba8']){
  await fixture(async page=>{
    runs[textures??'auto']=await page.evaluate(async()=>{
      const cameras=world.scene.entities.filter(e=>e.components.Camera)
      const cam=cameras[0]
      const view=cam?{eye:cam.components.Transform.translation,target:cam.components.Camera.target,fov:cam.components.Camera.fov??48}:{}
      // Fixed camera, no jitter and frozen probes: the same frame every run.
      const fixed={...view,seconds:0,scale:1,jitter:false,cut:true,clearGi:true,gi:0,debug:0,effects:false}
      await draw(fixed,1)
      await draw({...fixed,cut:false,clearGi:false},15)
      await draw({...fixed,cut:false,clearGi:false,gi:2},1)
      const report=JSON.parse(r.report())
      const [w,h]=report.internal
      return {device:report.device,materialBytes:report.materialBytes,resident:[...r.residentMaterials()],
        pixels:[...await r.linearPixels(0,0,w,h)].map(v=>Math.round(v*4096)/4096)}
    })
  },{width:640,height:360,compact,root,content,client,options:textures&&{textures}})
}
const auto=runs.auto
const device=auto.device
console.log('adapter',device.name,{bc:device.bcAvailable,astc:device.astcAvailable,etc2:device.etc2Available},'auto',device.textureCompression)
const expected=device.bcAvailable?'bc7':device.astcAvailable?'astc':device.etc2Available?'etc2':'rgba8'
assert.equal(device.textureCompression,names[expected],'automatic choice follows BC, then ASTC, then ETC2')
assert.equal(device.bc7Enabled,expected==='bc7')
// Tone-mapped mean and peak difference of the opaque linear image.
const tone=v=>v/(.18+Math.max(v,0))
function difference(a,b){
  let sum=0,over=0
  for(let i=0;i<a.length;i++){
    const d=Math.abs(tone(a[i])-tone(b[i]))
    sum+=d;if(d>.1)over++
  }
  return {mean:sum/a.length,over:over/a.length}
}
// Every block format is measured against the uncompressed RGBA8 image, the
// one reference all four share. A format may lose detail, but no more than
// a small margin over BC7, the desktop format the scene was tuned on.
const rows={}
for(const key of ['bc7','astc','etc2','rgba8']){
  const run=runs[key]
  const available=key==='rgba8'||device[{bc7:'bcAvailable',astc:'astcAvailable',etc2:'etc2Available'}[key]]
  // A forced format the adapter lacks must fall back to RGBA8, never fail.
  const format=available?names[key]:names.rgba8
  const d=difference(run.pixels,runs.rgba8.pixels)
  rows[key]={format,available,materialBytes:run.materialBytes,ratio:run.materialBytes/runs.rgba8.materialBytes,
    vsAuto:difference(run.pixels,auto.pixels),vsRgba8:d,resident:run.resident}
  console.log(key.padEnd(5),format.padEnd(16),'materialBytes',run.materialBytes,'vs rgba8: mean',d.mean.toFixed(5),'texels over 0.1',(100*d.over).toFixed(3)+'%')
}
if(opts.out){
  fs.mkdirSync(opts.out,{recursive:true})
  fs.writeFileSync(path.join(opts.out,'summary.json'),JSON.stringify({device,rows},null,1))
}
for(const [key,row] of Object.entries(rows)){
  assert.equal(runs[key].device.textureCompression,row.format,key)
  assert.deepEqual(row.resident,auto.resident,key+' leaves the same layers resident')
  if(row.format!==names.rgba8)assert(row.ratio>.24&&row.ratio<.27,`${key} stores a quarter of RGBA8, got ${row.ratio.toFixed(3)}`)
  if(key===expected)assert.equal(row.vsAuto.mean,0,'forcing the automatic format changes nothing')
  if(row.format===names.rgba8){assert.equal(row.vsRgba8.mean,0,key+' matches the RGBA8 fallback');continue}
  // Absolute ceiling, and a margin over BC7 when the adapter has both. On
  // the demo, BC7 and ASTC sit near 0.0038 and ETC2 near 0.0045; a wrong
  // bit layout lands an order of magnitude higher.
  assert(row.vsRgba8.mean<.008&&row.vsRgba8.over<.008,`${key} drifts from RGBA8: ${JSON.stringify(row.vsRgba8)}`)
  const bc7=rows.bc7.format===names.bc7?rows.bc7.vsRgba8:null
  if(bc7)assert(row.vsRgba8.mean<=1.6*bc7.mean+.0002,`${key} loses much more than BC7: ${row.vsRgba8.mean} vs ${bc7.mean}`)
}
console.log('texture formats ok')
