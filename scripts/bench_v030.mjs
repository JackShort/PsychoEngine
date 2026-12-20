// PsychoEngine v0.3.0 Rendering Showcase & Verification Harness.
// Runs identically on Apple Metal and Linux Vulkan (AMD RDNA / etc.) over SSH.
// Supports --mode=v030 (full v0.3.0 features + quantitative assertions) and
// --mode=v020 (compatible v0.2.0 baseline capture on the exact same scene).
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createRequire} from 'node:module'
import {fixture} from '../tests/runtime/harness.mjs'

const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const root=path.resolve(opts.root??'target')
const client=opts.client??'client'
const content=opts.content??'v030-showcase'
const out=path.resolve(opts.out??'target/v030-showcase-out')
const mode=opts.mode==='v020'?'v020':'v030'
const profile=opts.profile==='compact'?'compact':'standard'
const compact=profile==='compact'
const width=Number(opts.width??(compact?854:1280))
const height=Number(opts.height??(compact?480:720))

fs.mkdirSync(out,{recursive:true})

function regionStats(png,rx,ry,rw,rh){
  const x0=Math.max(0,Math.floor(rx*png.width)),y0=Math.max(0,Math.floor(ry*png.height))
  const x1=Math.min(png.width,Math.floor((rx+rw)*png.width)),y1=Math.min(png.height,Math.floor((ry+rh)*png.height))
  let r=0,g=0,b=0,n=0,grad=0,lumaSq=0
  for(let y=y0;y<y1;y++){
    for(let x=x0;x<x1;x++){
      const i=4*(y*png.width+x)
      const cr=png.data[i]/255,cg=png.data[i+1]/255,cb=png.data[i+2]/255
      const yv=.2126*cr+.7152*cg+.0722*cb
      r+=cr;g+=cg;b+=cb;lumaSq+=yv*yv;n++
      if(x>x0){
        const j=i-4
        const py=.2126*png.data[j]/255+.7152*png.data[j+1]/255+.0722*png.data[j+2]/255
        grad+=Math.abs(yv-py)
      }
    }
  }
  const mr=r/n,mg=g/n,mb=b/n,my=.2126*mr+.7152*mg+.0722*mb
  return {rgb:[mr,mg,mb],luma:my,rms:Math.sqrt(Math.max(0,lumaSq/n-my*my)),grad:grad/Math.max(1,n)}
}

function diffRegions(a,b,rx,ry,rw,rh){
  const x0=Math.max(0,Math.floor(rx*a.width)),y0=Math.max(0,Math.floor(ry*a.height))
  const x1=Math.min(a.width,Math.floor((rx+rw)*a.width)),y1=Math.min(a.height,Math.floor((ry+rh)*a.height))
  let sum=0,peak=0,changed=0,n=0
  for(let y=y0;y<y1;y++){
    for(let x=x0;x<x1;x++){
      const i=4*(y*a.width+x)
      const d=(Math.abs(a.data[i]-b.data[i])+Math.abs(a.data[i+1]-b.data[i+1])+Math.abs(a.data[i+2]-b.data[i+2]))/(3*255)
      sum+=d;peak=Math.max(peak,d);if(d>0.03)changed++;n++
    }
  }
  return {mean:sum/Math.max(1,n),peak,changedFrac:changed/Math.max(1,n),n}
}

await fixture(async(page,errors)=>{
  const info=await page.evaluate(async()=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const adapter=await navigator.gpu.requestAdapter({powerPreference:'high-performance'})
    const cameras=Object.fromEntries(world.scene.entities.filter(e=>e.components.Camera).map(e=>[
      e.id,{eye:e.components.Transform.translation,target:e.components.Camera.target,fov:e.components.Camera.fov??48}
    ]))
    return {
      adapter:{vendor:adapter.info.vendor,arch:adapter.info.architecture},
      device:JSON.parse(r.report()).device,
      cameras,
    }
  })

  const results={mode,profile,width,height,adapter:info.adapter,device:info.device,shots:{},checks:{}}

  async function renderShot(name,camCfg,ticks=0,settle=14){
    const report=await page.evaluate(async({camCfg,ticks,settle})=>{
      g.reset(1,0)
      if(ticks>0)g.advance(ticks)
      const base={...camCfg,seconds:g.tick()/60,jitter:true,alpha:1,debug:0,scale:1}
      await draw({...base,cut:true,clearGi:true},1)
      if(settle>1)await draw({...base,cut:false,clearGi:false},settle-1)
      return {report:JSON.parse(r.report()),graph:JSON.parse(r.frame_graph())}
    },{camCfg,ticks,settle})
    const pngPath=path.join(out,`${name}-${mode}-${profile}.png`)
    await page.screenshot({path:pngPath})
    results.shots[name]={png:path.basename(pngPath),internal:report.report.internal,medium:report.graph.atmosphere?.medium??null}
    return {png:PNG.sync.read(fs.readFileSync(pngPath)),...report}
  }

  // 1. Glass SSR + Snell Refraction + Beer-Lambert Absorption + Frosted Glass
  const sGlass=await renderShot('glass_ssr',info.cameras.glass_ssr,10,16)
  const glassEmerald=regionStats(sGlass.png,0.44,0.34,0.12,0.30)
  const glassClear=regionStats(sGlass.png,0.22,0.38,0.12,0.26)
  const glassFrosted=regionStats(sGlass.png,0.66,0.34,0.12,0.30)
  const floorSsr=regionStats(sGlass.png,0.25,0.78,0.50,0.18)
  results.checks.glass_ssr={emerald:glassEmerald,clear:glassClear,frosted:glassFrosted,floorSsr}

  // 2. Water Refraction, 3D World-Space Caustics & Cellular Shoreline Foam
  const sWater=await renderShot('water_caustics',info.cameras.water_caustics,24,14)
  const waterShallows=regionStats(sWater.png,0.20,0.52,0.60,0.28)
  results.checks.water_caustics={shallows:waterShallows}

  // 3. Temporal Froxel Volumetric Fog (CSM shafts + lamp haze) & 3D Raymarched Clouds
  const volCam={...info.cameras.volumetrics_clouds,fog:1.15}
  const sVol=await renderShot('volumetrics_clouds',volCam,18,18)
  const sVolDry=await renderShot('volumetrics_dry',{...info.cameras.volumetrics_clouds,fog:0},18,12)
  const volShaftDiff=diffRegions(sVol.png,sVolDry.png,0.18,0.36,0.52,0.45)
  const skyRegion=regionStats(sVol.png,0.10,0.04,0.80,0.32)
  results.checks.volumetrics_clouds={
    mediumActive:Boolean(sVol.graph.atmosphere?.medium?.active),
    mediumGrid:sVol.graph.atmosphere?.medium?.grid??null,
    shaftDiff:volShaftDiff,
    skyRegion,
  }

  // 4. Two-Layer Bokeh DoF (Foreground Bleed + Hexagonal Background Bokeh)
  const dofOptics=mode==='v030'
    ?{focusMeters:2.8,aperture:1.0,maxRadiusPx:18,blades:6}
    :{focusMeters:2.8,aperture:1.0,maxRadiusPx:18}
  const sDof=await renderShot('bokeh_dof',{...info.cameras.bokeh_dof,optics:dofOptics},10,14)
  const sDofSharp=await renderShot('bokeh_sharp',info.cameras.bokeh_dof,10,10)
  const dofMidDiff=diffRegions(sDof.png,sDofSharp.png,0.44,0.36,0.14,0.22)
  const dofBgDiff=diffRegions(sDof.png,sDofSharp.png,0.65,0.28,0.13,0.34)
  const dofFgEdgeDiff=diffRegions(sDof.png,sDofSharp.png,0.20,0.20,0.18,0.55)
  results.checks.bokeh_dof={midDiff:dofMidDiff,bgDiff:dofBgDiff,fgEdgeDiff:dofFgEdgeDiff}

  // 5. Per-Object Motion Blur (Shuttle moving at 0.55 m/tick across x=34 at tick=30)
  async function renderMotion(enableBlur){
    const camBase=info.cameras.motion_blur
    const grade=enableBlur?{motionBlur:{shutterAngle:270,maxRadiusPx:28}}:undefined
    const report=await page.evaluate(async({camBase,grade})=>{
      g.reset(1,0)
      g.advance(27)
      // Draw ticks 27, 28, 29, 30 sequentially so per-object previous transforms match motion!
      const base={...camBase,...(grade?{grade}:{}),jitter:false,alpha:1,debug:0,scale:1}
      await draw({...base,seconds:27/60,cut:true,clearGi:true},1)
      for(const t of [28,29,30]){
        g.advance(1)
        await draw({...base,seconds:t/60,cut:false,clearGi:false},1)
      }
      return JSON.parse(r.report())
    },{camBase,grade})
    const tag=enableBlur?`motion_blur-${mode}-${profile}.png`:`motion_still-${mode}-${profile}.png`
    const pngPath=path.join(out,tag)
    await page.screenshot({path:pngPath})
    return {png:PNG.sync.read(fs.readFileSync(pngPath)),pngPath:tag,report}
  }
  const sMbOn=await renderMotion(mode==='v030')
  const sMbOff=mode==='v030'?await renderMotion(false):sMbOn
  results.shots.motion_blur={png:sMbOn.pngPath,internal:sMbOn.report.internal}
  const mbShuttleDiff=diffRegions(sMbOn.png,sMbOff.png,0.34,0.36,0.34,0.24)
  const mbStaticDiff=diffRegions(sMbOn.png,sMbOff.png,0.68,0.44,0.12,0.34)
  results.checks.motion_blur={shuttleDiff:mbShuttleDiff,staticDiff:mbStaticDiff}

  // Quantitative v0.3.0 assertions
  if(mode==='v030'){
    const emGtoR=glassEmerald.rgb[1]/Math.max(1e-4,glassEmerald.rgb[0])
    const clGtoR=glassClear.rgb[1]/Math.max(1e-4,glassClear.rgb[0])
    assert(emGtoR>1.05&&emGtoR>clGtoR*1.25,'Emerald Beer-Lambert glass should retain strong green wavelength transmittance vs clear glass')
    assert(glassFrosted.grad<glassClear.grad*1.15,'Frosted glass should soften high-frequency refraction detail')
    assert(waterShallows.rms>0.03,'Water lagoon should show rich caustics, refraction and shoreline foam contrast')
    assert(results.checks.volumetrics_clouds.mediumActive,'Global height fog should activate the temporal 3D froxel grid')
    assert(volShaftDiff.mean>0.025,'Volumetric froxel fog should produce clear visible scattering & shafts vs dry air')
    assert(skyRegion.rms>0.020,'3D raymarched cumulus clouds should create strong sunlit-vs-sky contrast')
    assert(dofBgDiff.mean>0.015&&dofBgDiff.peak>0.12,'Two-layer bokeh DoF should strongly defocus background orbs')
    assert(dofFgEdgeDiff.mean>0.015,'Two-layer foreground dilation should bleed foreground post softly over edges')
    assert(dofMidDiff.mean<dofBgDiff.mean*0.9,'In-focus midground subject must stay sharper than defocused background')
    assert(mbShuttleDiff.mean>0.008&&mbShuttleDiff.peak>0.35,'Per-object motion blur must produce visible directional streaks on fast shuttle')
    assert(mbStaticDiff.mean<0.01,'Static foreground cobalt pillar must stay sharp under per-object motion blur')
  }

  assert.deepEqual(errors,[],'Zero console/WebGPU validation errors expected')
  const reportPath=path.join(out,`showcase-${mode}-${profile}.json`)
  fs.writeFileSync(reportPath,JSON.stringify(results,null,2))
  console.log(`v0.3.0 showcase (${mode}/${profile}) PASSED -> ${reportPath}`)
  console.log('Summary:',JSON.stringify({
    glassEmeraldGtoR:(glassEmerald.rgb[1]/Math.max(1e-4,glassEmerald.rgb[0])).toFixed(2),
    waterRms:waterShallows.rms.toFixed(4),
    froxelActive:results.checks.volumetrics_clouds.mediumActive,
    volShaftMean:volShaftDiff.mean.toFixed(4),
    skyCloudRms:skyRegion.rms.toFixed(4),
    dofBgMean:dofBgDiff.mean.toFixed(4),
    dofFgMean:dofFgEdgeDiff.mean.toFixed(4),
    dofMidMean:dofMidDiff.mean.toFixed(4),
    mbShuttleMean:mbShuttleDiff.mean.toFixed(4),
    mbShuttlePeak:mbShuttleDiff.peak.toFixed(4),
    mbStaticMean:mbStaticDiff.mean.toFixed(4),
  }))
},{root,client,content,width,height,compact})
