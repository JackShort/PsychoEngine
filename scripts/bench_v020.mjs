// Unified multi-device v0.2.0 rendering benchmark & visual regression runner.
// Uses existing PsychoEngine WebGPU harness (tests/runtime/harness.mjs + tests/runtime/gi-cost.mjs).
// Runs identically on Apple Metal and Linux Vulkan (AMD RDNA / etc.) over SSH.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {fixture} from '../tests/runtime/harness.mjs'
import {analyze} from '../tests/runtime/gi-cost.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const root=path.resolve(opts.root??'target')
const client=opts.client??'client'
const content=opts.content??'bench-courtyard'
const out=path.resolve(opts.out??'target/bench-v020')
const profile=opts.profile==='compact'?'compact':'standard'
const compact=profile==='compact'
const width=Number(opts.width??(compact?854:1280))
const height=Number(opts.height??(compact?480:720))
const scale=Number(opts.scale??1)
const pairs=Number(opts.pairs??48)
const tick=Number(opts.tick??30)
const skipTaa=opts.skipTaa==='1'

fs.mkdirSync(out,{recursive:true})

function dist(xs){
  const s=xs.filter(Number.isFinite).sort((a,b)=>a-b)
  const p=q=>s[Math.ceil(s.length*q)-1]??null
  return {n:s.length,p50:p(.5),p95:p(.95),p99:p(.99),max:s.at(-1)??null}
}

const PASS_NAMES=['visibility','shadowNear','shadowFar','giUpdate','forward','pyramid','compose','temporal','bloom','present']

await fixture(async page=>{
  const cameras=await page.evaluate(()=>{
    const list=world.scene.entities.filter(e=>e.components.Camera).map(e=>({
      id:e.id,eye:e.components.Transform.translation,
      target:e.components.Camera.target,fov:e.components.Camera.fov??48
    }))
    return list
  })
  assert(cameras.length>0,'Scene has no Camera entities')

  // Advance to benchmark tick and load all detail pages
  const metaInfo=await page.evaluate(async({tick})=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    if(tick>0)g.advance(tick)
    const adapter=await navigator.gpu.requestAdapter({powerPreference:'high-performance'})
    return {
      tick:g.tick(),digest:g.digest(),
      adapter:{vendor:adapter.info.vendor,arch:adapter.info.architecture,fallback:adapter.info.isFallbackAdapter},
      features:{
        timestamps:adapter.features.has('timestamp-query'),
        bc:adapter.features.has('texture-compression-bc'),
        astc:adapter.features.has('texture-compression-astc'),
        etc2:adapter.features.has('texture-compression-etc2'),
        f16:adapter.features.has('shader-f16'),
      }
    }
  },{tick})

  const shotResults={}
  for(const cam of cameras){
    const baseCam={eye:cam.eye,target:cam.target,fov:cam.fov,seconds:tick/60,jitter:true,cut:false,alpha:1,debug:0,scale}
    const timing=await page.evaluate(async({baseCam})=>{
      // Warmup 24 frames (drain any earlier timestamps)
      await draw({...baseCam,cut:true,clearGi:true},1)
      await draw(baseCam,23)
      r.timings()
      const rows=[]
      const collect=()=>{
        const data=r.timings()
        for(let i=0;i<data.length;i+=12)rows.push([...data.subarray(i,i+12)])
      }
      // Run 64 measured frames (2 full 32-frame batches)
      for(let i=0;i<64;i++){
        await new Promise(requestAnimationFrame)
        r.draw(g,JSON.stringify(baseCam))
        collect()
      }
      for(let i=0;i<36&&rows.length<64;i++){
        await new Promise(requestAnimationFrame)
        r.draw(g,JSON.stringify(baseCam))
        collect()
      }
      const report=JSON.parse(r.report())
      return {rows:rows.slice(-64),report}
    },{baseCam})

    const shotPng=path.join(out,`${cam.id}-${profile}.png`)
    await page.screenshot({path:shotPng})

    const gpuTotal=dist(timing.rows.map(row=>row[1]))
    const passes=Object.fromEntries(PASS_NAMES.map((name,idx)=>[name,dist(timing.rows.map(row=>row[2+idx]))]))
    shotResults[cam.id]={
      screenshot:path.basename(shotPng),
      gpuTotal,passes,
      internal:timing.report.internal,
      memoryEstimate:timing.report.memoryEstimate,
      materialBytes:timing.report.materialBytes,
      lightingBytes:timing.report.lighting?.bytes,
      localShadows:timing.report.localShadows,
      exposure:timing.report.exposureMultiplier??timing.report.exposure,
    }
  }

  // GI ABBA/BAAB paired cost on the primary camera (cameras[0])
  const giCam=cameras[0]
  const giRaw=await page.evaluate(async({cam,scale,pairs,tick})=>{
    const config={eye:cam.eye,target:cam.target,fov:cam.fov,seconds:tick/60,scale,
                  jitter:false,debug:0,effects:true,audit:false,gi:0,rays:0,cut:false,clearGi:false,filmActors:{},mask:[0,0,0,0]}
    const slots=[],rows=[]
    const drain=()=>{
      const data=r.timings()
      for(let i=0;i<data.length;i+=12)rows.push([...data.subarray(i,i+12)])
    }
    const submit=async(gi)=>{
      for(let i=0;i<8;i++){
        await new Promise(requestAnimationFrame)
        if(!r.draw(g,JSON.stringify({...config,gi})))continue
        drain()
        return r.frame_number()
      }
      throw Error('surface unavailable')
    }
    for(let i=0;i<32;i++)await submit(0)
    const stamp=JSON.parse(r.report()).device.timestampsAvailable
    if(stamp!==false){
      for(let i=0;i<pairs/2;i++){
        for(const mode of i%2?[3,0,0,3]:[0,3,3,0]){
          await submit(mode)
          slots.push([await submit(mode),mode])
        }
      }
      while(r.frame_number()%32)await submit(0)
      const last=slots.at(-1)[0]
      for(let i=0;i<40&&!rows.some(row=>row[0]===last);i++){
        await new Promise(requestAnimationFrame)
        drain()
      }
    }
    const ids=new Set(slots.map(s=>s[0]))
    return {slots,rows:rows.filter(row=>ids.has(row[0])),stamp}
  },{cam:giCam,scale,pairs,tick})
  const giCost=giRaw.slots.length?analyze(giRaw.rows,giRaw.slots,profile):{verdict:'unavailable'}

  // Temporal reconstruction + upscaling check at scale 1.0 and 0.80 (same metrics as tests/reconstruction.mjs)
  const temporal={}
  if(!skipTaa){
    for(const tScale of [1,0.8]){
      temporal[`scale_${tScale}`]=await page.evaluate(async({cam,tScale,width,height,tick})=>{
        const camera={eye:cam.eye,target:cam.target,fov:cam.fov,seconds:tick/60,jitter:true,cut:false,alpha:1,debug:0,scale:tScale}
        const span=width*height
        const pan=pixels=>{
          const a=Math.atan(2*pixels*Math.tan(camera.fov*Math.PI/360)/height)
          const x=camera.target[0]-camera.eye[0],z=camera.target[2]-camera.eye[2]
          return {...camera,target:[camera.eye[0]+Math.cos(a)*x-Math.sin(a)*z,camera.target[1],camera.eye[2]+Math.sin(a)*x+Math.cos(a)*z]}
        }
        const tone=y=>y/(.18+y)
        const luma=(data,j)=>.2126*data[j]+.7152*data[j+1]+.0722*data[j+2]
        const read=async()=>{
          const image=await r.resolvedPixels(0,0,width,height)
          return Float32Array.from({length:span},(_,i)=>tone(luma(image,3*i)))
        }
        const error=(a,b)=>{
          let sum=0,sq=0,peak=0,over=0
          for(let i=0;i<span;i++){
            const d=Math.abs(a[i]-b[i])
            sum+=d;sq+=d*d;peak=Math.max(peak,d);if(d>.05)over++
          }
          return {mae:sum/span,rmse:Math.sqrt(sq/span),peak,over}
        }
        const energy=a=>{
          let total=0
          for(let i=width;i<a.length;i++)if(i%width)total+=Math.abs(a[i]-a[i-1])+Math.abs(a[i]-a[i-width])
          return total/(2*(width-1)*(height-1))
        }
        async function reference(location){
          const direct={...pan(location),scale:1}
          await draw({...direct,cut:true},8)
          const samples=new Float32Array(span)
          for(let phase=0;phase<8;phase++){
            await draw(direct)
            const raw=await r.diagnosticHistory(g)
            const values=new Float16Array(raw.input.buffer,raw.input.byteOffset,raw.input.byteLength/2)
            for(let i=0;i<span;i++)samples[i]+=luma(values,4*i)/8
          }
          return samples.map(tone)
        }
        await draw({...camera,cut:true,clearGi:true},24)
        const still=[],path=[]
        for(let k=0;k<8;k++){await draw(camera);still.push(await read())}
        const offsets=[.35,1.4,2.8,4.2]
        for(let idx=1;idx<=12;idx++){
          await draw(pan(.35*idx))
          if(idx===1||idx%4===0)path.push(await read())
        }
        const original=await reference(0)
        const refContrast=energy(original)
        const stability=still.map((v,i)=>error(v,still[(i+1)%still.length]))
        const quality=still.map(s=>({...error(s,original),contrast:energy(s)}))
        const moving=[]
        for(let i=0;i<path.length;i++){
          const ref=await reference(offsets[i])
          moving.push({...error(path[i],ref),contrast:energy(path[i]),refContrast:energy(ref)})
        }
        const mean=(arr,k)=>arr.reduce((a,b)=>a+b[k],0)/arr.length
        return {
          staticChange:mean(stability,'rmse'),
          staticError:mean(quality,'rmse'),
          movingError:mean(moving,'rmse'),
          highChange:mean(stability,'over')/span,
          edgeRetention:mean(quality,'contrast')/refContrast,
          motionEdgeRetention:mean(moving,'contrast')/mean(moving,'refContrast'),
        }
      },{cam:giCam,tScale,width,height,tick})
    }
  }

  // Draw determinism audit (6 consecutive frozen-GI, fixed-camera, zero-jitter draws)
  const determinism=await page.evaluate(async({cam,tick})=>{
    const fixed={eye:cam.eye,target:cam.target,fov:cam.fov,seconds:tick/60,scale:1,jitter:false,cut:true,clearGi:true,gi:0,debug:0}
    await draw(fixed,1)
    await draw({...fixed,cut:false,clearGi:false,gi:0},15)
    // Freeze GI (mode 2) and repeat identical draws, reading opaque linear HDR pixels
    const frozen={...fixed,cut:false,clearGi:false,gi:2}
    const [w,h]=JSON.parse(r.report()).internal
    let base=null,maxDiff=0,diffChannels=0,runsWithDiff=0
    const samples=[]
    for(let i=0;i<6;i++){
      await draw(frozen,1)
      const px=await r.linearPixels(0,0,w,h)
      if(!base){base=px;samples.push({run:i,diffChannels:0,maxDiff:0});continue}
      let dc=0,md=0
      for(let j=0;j<px.length;j++){
        const d=Math.abs(px[j]-base[j])
        if(d>0){dc++;if(d>md)md=d}
      }
      if(dc>0)runsWithDiff++
      diffChannels=Math.max(diffChannels,dc)
      maxDiff=Math.max(maxDiff,md)
      samples.push({run:i,diffChannels:dc,maxDiff:md})
    }
    return {internal:[w,h],totalChannels:base.length,runsWithDiff,maxDiffChannels:diffChannels,maxDiff,samples}
  },{cam:giCam,tick})

  const summary={
    scene:content,profile,width,height,scale,tick,
    playerSha256:createHash('sha256').update(fs.readFileSync(path.join(root,client,'player_bg.wasm'))).digest('hex'),
    meta:metaInfo,
    shots:shotResults,
    giCost:giCost.metrics?{verdict:giCost.verdict,metrics:giCost.metrics,quantiles:giCost.quantiles}:giCost,
    temporal,
    determinism,
  }
  fs.writeFileSync(path.join(out,`summary-${profile}.json`),JSON.stringify(summary,null,2)+'\n')
  console.log('SUMMARY',profile,JSON.stringify({
    adapter:metaInfo.adapter,
    primaryGpuP50:shotResults[giCam.id].gpuTotal.p50,
    primaryGpuP95:shotResults[giCam.id].gpuTotal.p95,
    giP95:summary.giCost.metrics?.gi,
    giUpdateP95:summary.giCost.metrics?.giUpdate,
    giIntegrationP95:summary.giCost.metrics?.integration,
    taa1:temporal.scale_1,
    taa08:temporal['scale_0.8'],
    determinism:{runsWithDiff:determinism.runsWithDiff,maxDiff:determinism.maxDiff},
    memoryMiB:+(shotResults[giCam.id].memoryEstimate/1048576).toFixed(2),
  }))
},{width,height,compact,scale,root,client,content})
