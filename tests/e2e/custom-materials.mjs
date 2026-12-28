// Phase 1-3 Custom Material System browser WebGPU E2E test.
// Verifies decoupled thin G-buffer deferred opaque/masked/WPO/true-unlit
// masters, zero-compile MaterialInstances, and forward translucent custom
// masters inside real Chromium hardware WebGPU on both standard and compact
// profiles.
//   python3 scripts/author.py tests/fixtures/custom-materials.venom --out target/custom-materials --browser
//   node tests/e2e/custom-materials.mjs target/custom-materials
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [folder]=process.argv.slice(2)
check(folder,'usage: node tests/e2e/custom-materials.mjs <authored-folder>')
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const [width,height]=[960,540]
const view={eye:[0,1.2,7.6],target:[0,1.2,0],fov:42}

const grid=(xs,ys,z,n=5)=>{
  const pts=[]
  for(let iy=0;iy<n;iy++){
    const fy=n>1?iy/(n-1):.5
    const y=ys[0]+(ys[1]-ys[0])*fy
    for(let ix=0;ix<n;ix++){
      const fx=n>1?ix/(n-1):.5
      pts.push([xs[0]+(xs[1]-xs[0])*fx,y,z])
    }
  }
  return pts
}

const regions={
  pbr:grid([-3.92,-3.28],[0.82,1.58],0.08,7),
  maskSolid:[
    ...grid([-2.52,-2.28],[1.33,1.62],0,5),
    ...grid([-2.02,-1.78],[0.78,1.07],0,5),
  ],
  maskCutout:[
    ...grid([-2.52,-2.28],[0.78,1.07],0,5),
    ...grid([-2.02,-1.78],[1.33,1.62],0,5),
  ],
  wpoUpper:grid([-1.04,-0.36],[1.30,1.56],0.08,5),
  wpoLower:grid([-1.04,-0.36],[0.58,0.84],0.08,5),
  unlitBlack:grid([0.40,1.04],[0.82,1.58],0.08,5),
  unlitCyan:grid([1.70,2.34],[0.82,1.58],0.08,5),
  glass:grid([3.12,3.68],[0.88,1.52],0.10,5),
  glassBackdrop:grid([4.26,4.52],[0.85,1.55],-0.40,5),
}

function project(camera,point,aspect){
  const sub=(a,b)=>a.map((v,i)=>v-b[i])
  const dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
  const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
  const unit=a=>{const l=Math.hypot(...a);return a.map(v=>v/l)}
  const dir=unit(sub(camera.target,camera.eye))
  const right=unit(cross(dir,[0,1,0]))
  const up=cross(right,dir)
  const v=sub(point,camera.eye)
  const z=dot(v,dir)
  const t=Math.tan(camera.fov*Math.PI/360)
  return [.5+dot(v,right)/(2*z*t*aspect),.5-dot(v,up)/(2*z*t)]
}

function sampleRegion(shot,points){
  const aspect=shot.w/shot.h
  const samples=[]
  let sr=0,sg=0,sb=0
  for(const p of points){
    const [fx,fy]=project(view,p,aspect)
    const x=Math.max(0,Math.min(shot.w-1,Math.floor(fx*shot.w)))
    const y=Math.max(0,Math.min(shot.h-1,Math.floor(fy*shot.h)))
    const k=3*(y*shot.w+x)
    const r=shot.px[k],g=shot.px[k+1],b=shot.px[k+2]
    sr+=r;sg+=g;sb+=b
    samples.push([r,g,b])
  }
  const n=Math.max(1,samples.length)
  const r=sr/n,g=sg/n,b=sb/n
  const luma=(r+g+b)/3
  let variance=0,minR=Infinity,maxR=-Infinity,minG=Infinity,maxG=-Infinity
  for(const [cr,cg,cb] of samples){
    variance+=((cr-r)**2+(cg-g)**2+(cb-b)**2)/(3*n)
    if(cr<minR)minR=cr;if(cr>maxR)maxR=cr
    if(cg<minG)minG=cg;if(cg>maxG)maxG=cg
  }
  return {r,g,b,luma,variance,spreadR:maxR-minR,spreadG:maxG-minG}
}

const rgbDist=(a,b)=>Math.hypot(a.r-b.r,a.g-b.g,a.b-b.b)

async function capture(page,extra){
  return page.evaluate(async({view,extra})=>{
    const c={...view,jitter:false,effects:false,...extra}
    await draw({...c,cut:true,clearGi:true},1)
    await draw(c,2)
    const report=JSON.parse(r.report())
    const [w,h]=report.internal.slice(0,2)
    return {w,h,px:Array.from(await r.linearPixels(0,0,w,h)),report}
  },{view,extra})
}

const deferredIds=['browser_pbr','browser_mask','browser_wpo','browser_unlit']
const out={}

for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  await fixture(async page=>{
    // Tick 1 overrides named and per-actor uniforms. The empty tick 2 response
    // retains both edits. Tick 3 clears them with null, restoring authored values.
    for(let tick=0;tick<=3;tick++){
      if(tick) await page.evaluate(()=>g.advance(1))
      const shot=await capture(page,{seconds:0.5})
      const named=sampleRegion(shot,regions.unlitCyan)
      const actor=sampleRegion(shot,regions.unlitBlack)
      const displaced=sampleRegion(shot,regions.wpoUpper)
      const label=`${profile} tick ${tick}`
      if(tick===1||tick===2){
        check(named.r>0.8&&named.g<0.15&&named.b<0.15,`${label}: named tint must be red`)
        check(actor.g>0.8&&actor.r<0.15&&actor.b<0.15,`${label}: wildcard actor tint must be green`)
        check(displaced.g<0.2,`${label}: zero WPO amplitude must restore the dark backdrop`)
      }else{
        check(named.r<0.2&&named.g>0.8&&named.b>0.8,`${label}: authored tint must be cyan`)
        check(Math.max(actor.r,actor.g,actor.b)<0.15,`${label}: authored actor tint must be black`)
        check(displaced.g>0.35,`${label}: authored WPO must reach the upper band`)
      }
    }
    await page.evaluate(()=>g.advance(7))
    const t0=await capture(page,{seconds:0.0})
    const t5=await capture(page,{seconds:0.5})
    const normals=await capture(page,{seconds:0.0,debug:5})

    const cm=t0.report.customMaterials
    check(cm&&typeof cm==='object',`${profile}: report.customMaterials must exist`)
    console.log(profile,'customMaterials telemetry',JSON.stringify({
      activeMasters:cm.activeMasters,
      deferredOpaqueMasters:cm.deferredOpaqueMasters,
      deferredResolveReady:cm.deferredResolveReady,
      totalPipelines:cm.totalPipelines,
      totalCompileMs:cm.totalCompileMs,
      masters:cm.masters?.map(m=>({
        id:m.id,blend:m.blend,path:m.path,
        gbufPipelines:m.gbufPipelines,forwardPipelines:m.forwardPipelines,
        hasSurface:m.hasSurface,hasMask:m.hasMask,hasVertex:m.hasVertex,
        maxDisplacementMeters:m.maxDisplacementMeters,compileMs:m.compileMs,
      })),
    },(k,v)=>typeof v==='number'?+v.toFixed(3):v))

    check.equal(cm.deferredResolveReady,true,`${profile}: deferredResolveReady must be true`)
    check(cm.deferredOpaqueMasters>=4,`${profile}: expected >= 4 deferredOpaqueMasters, got ${cm.deferredOpaqueMasters}`)
    check(Array.isArray(cm.masters),`${profile}: customMaterials.masters must be an array`)
    const byId=new Map(cm.masters.map(m=>[m.id,m]))

    for(const id of deferredIds){
      const m=byId.get(id)
      check(m,`${profile}: missing deferred custom master ${id}`)
      check.equal(m.path,'deferred',`${profile}: ${id} must route through deferred thin G-buffer (got ${m.path})`)
      check(m.gbufPipelines>=1,`${profile}: ${id} must compile >= 1 gbuf pipeline (got ${m.gbufPipelines})`)
      check.equal(m.forwardPipelines,0,`${profile}: ${id} must compile 0 forward pipelines (got ${m.forwardPipelines})`)
      check.equal(m.pipelineCount,m.gbufPipelines,`${profile}: ${id} pipelineCount must match gbufPipelines`)
    }
    check.equal(byId.get('browser_mask').blend,'masked',`${profile}: browser_mask must report blend=masked`)
    check.equal(byId.get('browser_mask').hasMask,true,`${profile}: browser_mask must report hasMask=true`)
    check.equal(byId.get('browser_wpo').hasVertex,true,`${profile}: browser_wpo must report hasVertex=true`)
    check(byId.get('browser_wpo').maxDisplacementMeters>=0.59,`${profile}: browser_wpo maxDisplacementMeters must be ~0.6`)

    const glassMaster=byId.get('browser_glass')
    check(glassMaster,`${profile}: missing translucent custom master browser_glass`)
    check.equal(glassMaster.blend,'translucent',`${profile}: browser_glass must report blend=translucent`)
    check(glassMaster.forwardPipelines>=1,`${profile}: browser_glass must compile >= 1 forward pipeline`)
    check.equal(glassMaster.gbufPipelines,0,`${profile}: browser_glass must compile 0 gbuf pipelines`)
    check.equal(glassMaster.path,'forward',`${profile}: browser_glass must use forward path`)

    const pbr=sampleRegion(t0,regions.pbr)
    const pbrNorm=sampleRegion(normals,regions.pbr)
    const maskSolid=sampleRegion(t0,regions.maskSolid)
    const maskCutout=sampleRegion(t0,regions.maskCutout)
    const maskAll=sampleRegion(t0,[...regions.maskSolid,...regions.maskCutout])
    const wpoUpper0=sampleRegion(t0,regions.wpoUpper)
    const wpoUpper5=sampleRegion(t5,regions.wpoUpper)
    const wpoLower0=sampleRegion(t0,regions.wpoLower)
    const wpoLower5=sampleRegion(t5,regions.wpoLower)
    const unlitBlack=sampleRegion(t0,regions.unlitBlack)
    const unlitCyan=sampleRegion(t0,regions.unlitCyan)
    const glass=sampleRegion(t0,regions.glass)
    const glassBackdrop=sampleRegion(t0,regions.glassBackdrop)

    const readings={
      pbr,
      pbrBumpNormalSpread:Math.max(pbrNorm.spreadR,pbrNorm.spreadG),
      mask:{solid:maskSolid,cutout:maskCutout,combinedVariance:maskAll.variance,separation:rgbDist(maskSolid,maskCutout)},
      wpo:{
        upper0:wpoUpper0,upper5:wpoUpper5,upperDelta:rgbDist(wpoUpper0,wpoUpper5),
        lower0:wpoLower0,lower5:wpoLower5,lowerDelta:rgbDist(wpoLower0,wpoLower5),
      },
      unlitBlack,
      unlitCyan,
      glass:{through:glass,backdrop:glassBackdrop,greenTransmitRatio:glass.g/Math.max(1e-6,glassBackdrop.g)},
    }
    console.log(profile,'customMaterials readings',JSON.stringify(readings,(k,v)=>typeof v==='number'?+v.toFixed(4):v))

    // 1. Deferred opaque PBR coral-red panel + procedural FBM bump normal perturbation.
    check(pbr.r>0.18&&pbr.r>pbr.b*1.5&&pbr.r>pbr.g*1.3,
      `${profile}: browser_pbr must render warm coral-red (r > g, b), got ${JSON.stringify(pbr)}`)
    check(readings.pbrBumpNormalSpread>0.015,
      `${profile}: browser_pbr oe_bump_height must perturb shading normals in debug=5, spread=${readings.pbrBumpNormalSpread}`)

    // 2. Deferred true-unlit MaterialInstances: zero dielectric Fresnel specular leak on black + bright cyan.
    check(unlitBlack.luma<0.03&&Math.max(unlitBlack.r,unlitBlack.g,unlitBlack.b)<0.04,
      `${profile}: browser_unlit_black must stay near-zero luminance under bright sun/sky, got ${JSON.stringify(unlitBlack)}`)
    check(unlitCyan.g>0.4&&unlitCyan.b>0.4&&unlitCyan.b>unlitCyan.r*3.0,
      `${profile}: browser_unlit_cyan must render bright unshaded cyan, got ${JSON.stringify(unlitCyan)}`)

    // 3. Deferred masked cutout checkerboard: distinct opaque golden cells & blue backdrop holes.
    check(maskSolid.r>0.35&&maskSolid.g>0.25&&maskSolid.r>maskSolid.b*2.0,
      `${profile}: browser_mask solid quadrants must render warm golden-yellow, got ${JSON.stringify(maskSolid)}`)
    check(maskCutout.b>0.35&&maskCutout.b>maskCutout.r*2.0,
      `${profile}: browser_mask cutout quadrants must pass through blue backdrop, got ${JSON.stringify(maskCutout)}`)
    check(maskAll.variance>0.02&&readings.mask.separation>0.4,
      `${profile}: browser_mask footprint must show crisp opaque/cutout contrast, sep=${readings.mask.separation}`)

    // 4. Deferred animated WPO panel: green silhouette visibly shifts upward between seconds=0.0 and seconds=0.5.
    check(wpoUpper0.g<0.20,`${profile}: browser_wpo upper band at t=0.0 must show dark backdrop, got ${JSON.stringify(wpoUpper0)}`)
    check(wpoUpper5.g>0.35&&wpoUpper5.g>wpoUpper5.r*2.0&&wpoUpper5.g-wpoUpper0.g>0.30,
      `${profile}: browser_wpo upper band at t=0.5 must shift to bright green, t0=${JSON.stringify(wpoUpper0)} t5=${JSON.stringify(wpoUpper5)}`)
    check(wpoLower0.g>0.35&&wpoLower0.g>wpoLower0.r*2.0,
      `${profile}: browser_wpo lower band at t=0.0 must show bright green rest silhouette, got ${JSON.stringify(wpoLower0)}`)
    check(wpoLower5.g<0.20&&wpoLower0.g-wpoLower5.g>0.30,
      `${profile}: browser_wpo lower band at t=0.5 must vacate to dark backdrop, t0=${JSON.stringify(wpoLower0)} t5=${JSON.stringify(wpoLower5)}`)

    // 5. Forward translucent magenta glass over contrasting bright green backdrop.
    check(glassBackdrop.g>0.45&&glassBackdrop.g>glassBackdrop.r*2.5,
      `${profile}: glass_backdrop must render bright green, got ${JSON.stringify(glassBackdrop)}`)
    check(glass.r>glassBackdrop.r+0.18&&glass.b>glassBackdrop.b+0.14,
      `${profile}: browser_glass must add magenta tint over backdrop, glass=${JSON.stringify(glass)} backdrop=${JSON.stringify(glassBackdrop)}`)
    check(readings.glass.greenTransmitRatio>0.30&&readings.glass.greenTransmitRatio<0.82,
      `${profile}: browser_glass must alpha-composite backdrop green through opacity=0.45, ratio=${readings.glass.greenTransmitRatio}`)

    out[profile]={customMaterials:cm,readings}
  },{root:game.export,client:content,content,width,height,compact})
}

await writeFile(join(folder,'custom-materials.json'),JSON.stringify(out,null,1)+'\n')
console.log('Verified custom materials',game.build)
