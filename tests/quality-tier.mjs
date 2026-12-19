// Prove that Standard and Compact render exactly as a reference player does,
// then check that the Mobile tier shrinks what it claims to shrink.
//
// The same deterministic shot runs in each player and profile: a moving
// camera with a lens (bokeh depth of field and motion blur on), temporal
// jitter and the scene's own grade. Each run records the pre-temporal
// linear image, the resolved HDR image, a screenshot of the presented
// canvas and the renderer's memory report. Reference and candidate must
// match byte for byte in Standard and Compact.
//
//   node tests/quality-tier.mjs --reference=<client folder under root>
//     [--client=client] [--root=target] [--content=demo]
//     [--width=1366] [--height=632] [--timing=120] [--rounds=3] [--out=target/quality-tier]
//
// --timing adds rounds that alternate the candidate's three tiers and time
// that many frames each with GPU timestamps. Proof runs are never timed.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {fixture} from './harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const root=opts.root??'target',content=opts.content??'demo',client=opts.client??'client',reference=opts.reference
const width=Number(opts.width??1366),height=Number(opts.height??632),timing=Number(opts.timing??0),rounds=Number(opts.rounds??3)
const out=path.resolve(opts.out??'target/quality-tier')
assert(reference,'--reference=<folder with player.js and player_bg.wasm under root> is required')
fs.mkdirSync(out,{recursive:true})
const sha=bytes=>createHash('sha256').update(bytes).digest('hex')
// The host scales main.mjs uses for each profile.
const profiles={standard:{compact:false,scale:.9},compact:{compact:true,scale:.85},mobile:{compact:true,scale:.8,options:{tier:'mobile'}}}

async function run(player,name,timing=0){
  const {compact,scale,options}=profiles[name]
  let result
  await fixture(async page=>{
    result=await page.evaluate(async({scale,timing})=>{
      const hex=async data=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',data)),b=>b.toString(16).padStart(2,'0')).join('')
      for(const p of meta.pages.slice(1))await load(p.id)
      const cam=world.scene.entities.find(e=>e.components.Camera)
      const eye=cam?.components.Transform.translation??[11,53,58]
      const target=cam?.components.Camera.target??[0,0,0]
      const fov=cam?.components.Camera.fov??48
      const focusMeters=Math.hypot(eye[0]-target[0],eye[1]-target[1],eye[2]-target[2])
      // A short lens and an open shutter, so both lens passes have work.
      const optics={focusMeters,aperture:1.4,blades:6,shutterAngle:270}
      const shot=i=>JSON.stringify({eye:[eye[0]+.06*i,eye[1]+.01*i,eye[2]],target,fov,seconds:i/60,scale,
        jitter:true,cut:i===0,clearGi:i===0,gi:0,debug:0,optics})
      for(let i=0;i<20;i++){
        await new Promise(requestAnimationFrame)
        if(!r.draw(g,shot(i)))throw Error('frame not presented')
      }
      const report=JSON.parse(r.report())
      const [iw,ih,fw,fh]=report.internal
      const linear=new Float32Array(await r.linearPixels(0,0,iw,ih))
      const resolved=new Float32Array(await r.resolvedPixels(0,0,fw,fh))
      let luminance=0
      for(let i=0;i<resolved.length;i+=3)luminance+=.2126*resolved[i]+.7152*resolved[i+1]+.0722*resolved[i+2]
      const keep={internal:report.internal,display:report.display,profile:report.profile,tier:report.tier??null,
        memoryEstimate:report.memoryEstimate,materialBytes:report.materialBytes,allocations:report.allocations,
        textureCompression:report.device.textureCompression??null}
      const sample={report:keep,linear:await hex(linear),resolved:await hex(resolved),luminance:luminance/(resolved.length/3)}
      if(timing>0){
        // GPU frame time from timestamp queries: every 12th value is a frame total.
        r.timings()
        for(let i=20;i<20+timing;i++){
          await new Promise(requestAnimationFrame)
          r.draw(g,shot(i))
        }
        for(let i=0;i<4;i++)await new Promise(requestAnimationFrame)
        // Rows of 12: frame, total, then ten timed passes. Motion blur and
        // depth of field run untimed between temporal and bloom.
        const rows=r.timings(),ms=[],passes=Array.from({length:10},()=>[])
        for(let i=0;i+12<=rows.length;i+=12){
          if(!(rows[i+1]>0&&rows[i+1]<1000))continue
          ms.push(rows[i+1])
          for(let k=0;k<10;k++)if(Number.isFinite(rows[i+2+k]))passes[k].push(rows[i+2+k])
        }
        const median=xs=>xs.length?[...xs].sort((a,b)=>a-b)[xs.length>>1]:null
        ms.sort((a,b)=>a-b)
        const names=['cull','sunNear','sunFar','gi','forward','occlusion','compose','temporal','bloom','present']
        sample.gpu={frames:ms.length,medianMs:ms[ms.length>>1]??null,p90Ms:ms[Math.floor(ms.length*.9)]??null,
          passes:Object.fromEntries(names.map((n,k)=>[n,median(passes[k])]))}
      }
      return sample
    },{scale,timing})
    // The canvas as the compositor shows it, after bloom, grade and lens.
    result.presented=sha(await page.locator('canvas').screenshot())
  },{width,height,compact,scale,root,content,client:player,options})
  console.log(player.padEnd(10),name.padEnd(8),'internal',result.report.internal.join('x'),'memory',result.report.memoryEstimate,
    'presented',result.presented.slice(0,12),result.gpu?`gpu median ${result.gpu.medianMs?.toFixed(2)} ms p90 ${result.gpu.p90Ms?.toFixed(2)} ms`:'')
  return result
}

const results={reference:{},candidate:{}}
for(const name of ['standard','compact']){
  results.reference[name]=await run(reference,name)
  results.candidate[name]=await run(client,name)
}
results.candidate.mobile=await run(client,'mobile')
fs.writeFileSync(path.join(out,'summary.json'),JSON.stringify({width,height,reference,client,content,results},null,1))

// 1. Standard and Compact are unchanged.
for(const name of ['standard','compact']){
  const a=results.reference[name],b=results.candidate[name]
  for(const key of ['linear','resolved','presented'])assert.equal(b[key],a[key],`${name} ${key} image changed`)
  for(const key of ['internal','display','profile','memoryEstimate','materialBytes','allocations'])
    assert.deepEqual(b.report[key],a.report[key],`${name} ${key} changed`)
  assert.equal(b.report.tier.name,name)
}
assert.notEqual(results.candidate.standard.presented,results.candidate.compact.presented,'the two profiles differ')

// 2. Mobile keeps Compact's content and shrinks its targets.
const mobile=results.candidate.mobile.report,compact=results.candidate.compact.report
const image=(report,id)=>report.allocations.find(a=>a.id===id)
assert.equal(mobile.profile,'mobile')
assert.deepEqual(mobile.tier,{name:'mobile',sunShadow:768,froxels:[48,28,24],textureEdge:256,materialDetail:false,
  maxScale:.8,maxInternalPixels:518400,motionBlur:false,depthOfField:false,bloom:true})
assert.equal(mobile.materialBytes,compact.materialBytes)
for(const id of ['near sun','far sun'])assert.equal(image(mobile,id).width,768,id)
assert.equal(image(mobile,'volumeGrid').bytes,48*28*24*8*3)
for(const id of ['motion blur hdr','velocity tile max','velocity neighbor max','dof prefilter coc','dof near bokeh','dof far bokeh'])
  assert.deepEqual([image(mobile,id).width,image(mobile,id).height],[1,1],id)
const [iw,ih,fw,fh]=mobile.internal
assert(iw*ih<=960*540*1.01,`Mobile renders ${iw}x${ih}`)
assert(iw<=Math.ceil(fw*.8)+2&&ih<=Math.ceil(fh*.8)+2)
assert(mobile.memoryEstimate<compact.memoryEstimate,'Mobile uses less GPU memory than Compact')
const ratio=results.candidate.mobile.luminance/results.candidate.compact.luminance
assert(ratio>.8&&ratio<1.25,`Mobile shows a comparable picture, mean luminance ratio ${ratio.toFixed(3)}`)
if(timing>0){
  // Alternate tiers so machine load spreads over all three.
  const gpu={standard:[],compact:[],mobile:[]}
  for(let round=0;round<rounds;round++)for(const name of Object.keys(gpu))gpu[name].push((await run(client,name,timing)).gpu)
  const median=xs=>[...xs].sort((a,b)=>a-b)[xs.length>>1]
  results.timing=Object.fromEntries(Object.entries(gpu).map(([name,runs])=>[name,{runs,medianMs:median(runs.map(r=>r.medianMs)),p90Ms:median(runs.map(r=>r.p90Ms)),
    passes:Object.fromEntries(Object.keys(runs[0].passes).map(k=>[k,median(runs.map(r=>r.passes[k]??NaN))]))}]))
  fs.writeFileSync(path.join(out,'summary.json'),JSON.stringify({width,height,reference,client,content,results},null,1))
  for(const [name,t] of Object.entries(results.timing)){
    console.log('gpu',name.padEnd(8),'median of run medians',t.medianMs.toFixed(2),'ms, p90',t.p90Ms.toFixed(2),'ms over',rounds,'runs')
    console.log('   ',Object.entries(t.passes).map(([k,v])=>k+' '+(v??NaN).toFixed(2)).join('  '))
  }
}
console.log('memory',{standard:results.candidate.standard.report.memoryEstimate,compact:compact.memoryEstimate,mobile:mobile.memoryEstimate},
  'luminance ratio mobile/compact',ratio.toFixed(3))
console.log('quality tiers ok')
