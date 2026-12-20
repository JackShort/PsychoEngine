// Matched ABBA/BAAB forward-cost breakdown across dynamic shading toggles.
// Runs at a fixed tick, time, camera and scale without advancing simulation
// or reading back images. Reports whole-frame GPU deltas (immune to Metal
// pass overlap) alongside raw forward and giUpdate pass deltas.
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'
import {passOverlapSummary} from './profile.mjs'

export const FORWARD_FEATURES=[
  'meshTracing',
  'softShadows',
  'localSoftShadows',
  'ambientOcclusion',
  'sunDetail',
  'lightClusters',
]
export const ALLOWED_FEATURES=new Set([
  ...FORWARD_FEATURES,
  'shadowCascades',
  'localShadowMaps',
  'areaLights',
  'lightProfiles',
  'refraction',
  'decals',
  'subsurface',
  'strands',
  'occlusionMaps',
  'parallax',
  'anisotropy',
  'decalMaps',
  'eyes',
  'layerBlend',
  'skinMaps',
  'vertexTangents',
  'wrinkles',
])

function dist(xs){
  const pooled=xs.filter(Number.isFinite).sort((a,b)=>a-b)
  const p=x=>pooled[Math.ceil(pooled.length*x)-1]??null
  const p25=p(.25),p75=p(.75)
  return {n:pooled.length,p05:p(.05),p25,p50:p(.5),p75,p95:p(.95),p99:p(.99),max:pooled.at(-1)??null,
    iqr:p25!=null&&p75!=null?p75-p25:null}
}

export function featureEnabledInReport(shading,feature){
  if(!shading)return false
  switch(feature){
    case 'meshTracing': return shading.meshTracing?.enabled===true
    case 'softShadows': return shading.sunShadows?.softShadows===true
    case 'shadowCascades': return (shading.sunShadows?.cascades??2)>2
    case 'localSoftShadows': return shading.localSoftShadows?.enabled===true
    case 'ambientOcclusion': return shading.ambientOcclusion?.enabled===true
    case 'sunDetail': return shading.sunDetail?.enabled===true
    case 'lightClusters': return shading.lightClusters?.enabled===true
    default: return shading[feature]?.enabled===true
  }
}

export function analyzeForward(rows,slots,baselineRows,featureMeta,profile){
  const byId=new Map(rows.map(row=>[row[0],row]))
  const baselineOverlap=passOverlapSummary(baselineRows)
  const baselineGpu=dist(baselineRows.map(r=>r[1]))
  const baselineForward=dist(baselineRows.map(r=>r[6]))
  const byFeature=new Map()
  for(const item of slots){
    const feature=item[1]
    if(!byFeature.has(feature))byFeature.set(feature,[])
    byFeature.get(feature).push(item)
  }
  const breakdown=[]
  let totalRequested=0,totalMatched=0
  for(const meta of featureMeta){
    const {feature,applicable}=meta
    if(!applicable){
      breakdown.push({feature,applicable:false,reason:meta.reason||'Inactive on this profile or scene',
        pairs:0,requested:0,coverage:1,gpuBlockMedianMs:0,forwardBlockMedianMs:0,giUpdateBlockMedianMs:0})
      continue
    }
    const list=byFeature.get(feature)||[]
    const pairs=[]
    for(let i=0;i<list.length;i+=2){
      const [a,b]=list.slice(i,i+2)
      if(!b||a[2]===b[2])throw Error('Malformed forward-cost trial order for '+feature)
      const [on,off]=(a[2]===1?[a,b]:[b,a]).map(x=>byId.get(x[0]))
      if(![on?.[1],off?.[1]].every(v=>Number.isFinite(v)&&v>=0))continue
      const forwardValid=Number.isFinite(on[6])&&Number.isFinite(off[6])
      const giValid=Number.isFinite(on[5])&&Number.isFinite(off[5])
      pairs.push({
        index:i/2,
        on:on[0],off:off[0],
        onGpu:on[1],offGpu:off[1],gpuDelta:on[1]-off[1],
        onForward:forwardValid?on[6]:null,offForward:forwardValid?off[6]:null,
        forwardDelta:forwardValid?on[6]-off[6]:NaN,
        giUpdateDelta:giValid?on[5]-off[5]:NaN,
      })
    }
    const gpuBlocks=[],fwdBlocks=[],giBlocks=[]
    for(let i=1;i<pairs.length;i++){
      const l=pairs[i-1],r=pairs[i]
      if(l.index%2||r.index!==l.index+1)continue
      gpuBlocks.push((l.gpuDelta+r.gpuDelta)/2)
      if(Number.isFinite(l.forwardDelta)&&Number.isFinite(r.forwardDelta))fwdBlocks.push((l.forwardDelta+r.forwardDelta)/2)
      if(Number.isFinite(l.giUpdateDelta)&&Number.isFinite(r.giUpdateDelta))giBlocks.push((l.giUpdateDelta+r.giUpdateDelta)/2)
    }
    const requested=list.length/2
    const coverage=requested>0?pairs.length/requested:0
    totalRequested+=requested
    totalMatched+=pairs.length
    const gpuDeltaMs=dist(pairs.map(p=>p.gpuDelta))
    const forwardDeltaMs=dist(pairs.map(p=>p.forwardDelta))
    const giUpdateDeltaMs=dist(pairs.map(p=>p.giUpdateDelta))
    const gpuBlockDelta=dist(gpuBlocks)
    const forwardBlockDelta=dist(fwdBlocks)
    const giUpdateBlockDelta=dist(giBlocks)
    breakdown.push({
      feature,applicable:true,pairs:pairs.length,requested,coverage,blocks:gpuBlocks.length,
      ...(meta.note?{note:meta.note}:{}),
      gpuBlockMedianMs:gpuBlockDelta.p50,
      gpuBlockIqrMs:gpuBlockDelta.iqr,
      forwardBlockMedianMs:forwardBlockDelta.p50,
      giUpdateBlockMedianMs:giUpdateBlockDelta.p50,
      onGpuP50Ms:dist(pairs.map(p=>p.onGpu)).p50,
      offGpuP50Ms:dist(pairs.map(p=>p.offGpu)).p50,
      onForwardP50Ms:dist(pairs.map(p=>p.onForward)).p50,
      offForwardP50Ms:dist(pairs.map(p=>p.offForward)).p50,
      gpuDeltaMs,forwardDeltaMs,giUpdateDeltaMs,
      gpuBlockDelta,forwardBlockDelta,giUpdateBlockDelta,
    })
  }
  breakdown.sort((a,b)=>(b.gpuBlockMedianMs??-Infinity)-(a.gpuBlockMedianMs??-Infinity))
  const coverage=totalRequested>0?totalMatched/totalRequested:1
  const explainedGpuMs=breakdown.reduce((s,b)=>s+(b.applicable&&Number.isFinite(b.gpuBlockMedianMs)&&b.gpuBlockMedianMs>0?b.gpuBlockMedianMs:0),0)
  const residualGpuMs=baselineGpu.p50!=null?Math.max(0,baselineGpu.p50-explainedGpuMs):null
  const verdict=totalRequested>0&&coverage<.9?'unavailable':'pass'
  return {
    profile,
    verdict,
    ...(verdict==='unavailable'?{reason:'Less than 90% of requested GPU timestamp pairs resolved'}:{}),
    baseline:{gpuMs:baselineGpu,forwardMs:baselineForward,overlap:baselineOverlap},
    coverage,
    pairs:{matched:totalMatched,requested:totalRequested},
    explainedGpuMs,
    residualGpuMs,
    breakdown,
  }
}

export async function measureForward({args,page,report,camera}){
  const features=Array.isArray(args.features)&&args.features.length?args.features:FORWARD_FEATURES
  for(const f of features){
    if(!ALLOWED_FEATURES.has(f))throw Error('Unknown shading feature '+f)
  }
  const pairs=args.pairs??8
  const config={...await camera(),scale:args.scale??1,jitter:false,debug:0,effects:true,audit:false,
    gi:0,rays:0,cut:false,clearGi:false,filmActors:{},mask:[0,0,0,0]}
  report.camera=config
  report.forwardCostHarness=createHash('sha256').update(readFileSync(new URL(import.meta.url))).digest('hex')
  const data=await page.evaluate(async({config,tick,pairs,features})=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    if(tick>0)g.advance(tick)
    const digest=g.digest(),slots=[],rows=[],baselineIds=[]
    function drain(){
      const raw=r.timings()
      if(raw.length%12)throw Error('Unrecognized GPU timing row')
      for(let i=0;i<raw.length;i+=12)rows.push([...raw.subarray(i,i+12)])
    }
    async function submit(shading){
      for(let i=0;i<8;i++){
        await new Promise(requestAnimationFrame)
        const payload=shading&&Object.keys(shading).length?{...config,shading}:config
        if(!r.draw(g,JSON.stringify(payload)))continue
        drain()
        return r.frame_number()
      }
      throw Error('Could not acquire surface')
    }
    for(let i=0;i<32;i++){
      const id=await submit(null)
      if(i>=8)baselineIds.push(id)
    }
    const baseline=JSON.parse(r.report()),stamp=baseline.device.timestampsAvailable
    const enabledIn=(sh,f)=>{
      if(!sh)return false
      if(f==='meshTracing')return sh.meshTracing?.enabled===true
      if(f==='softShadows')return sh.sunShadows?.softShadows===true
      if(f==='shadowCascades')return (sh.sunShadows?.cascades??2)>2
      return sh[f]?.enabled===true
    }
    const featureMeta=[],controls={}
    if(stamp!==false){
      const mappedLocalLights=baseline.localLightShadowModes?.map??null
      for(const feature of features){
        const active=enabledIn(baseline.shading,feature)
        const note=active&&feature==='localSoftShadows'&&mappedLocalLights===0
          ?'Feature is enabled on this profile, but 0 local lights use shadow maps in this view (expected ~0 ms delta).'
          :null
        featureMeta.push({feature,applicable:active,reason:active?null:'Already disabled on this profile or scene',...(note?{note}:{})})
        if(!active)continue
        for(let i=0;i<pairs/2;i++){
          for(const on of i%2?[false,true,true,false]:[true,false,false,true]){
            const shading=on?null:{[feature]:false}
            await submit(shading) // 1 settling frame per toggle
            const id=await submit(shading)
            slots.push([id,feature,on?1:0])
            if(!on&&!controls[feature])controls[feature]=JSON.parse(r.report())
          }
        }
      }
      while(r.frame_number()%32)await submit(null)
      const last=slots.length?slots.at(-1)[0]:baselineIds.at(-1)
      for(let i=0;i<40&&!rows.some(row=>row[0]===last);i++){
        await new Promise(requestAnimationFrame)
        drain()
      }
    }else{
      for(const feature of features)featureMeta.push({feature,applicable:false,reason:'GPU timestamps unavailable'})
    }
    const slotIds=new Set(slots.map(s=>s[0]))
    const baseSet=new Set(baselineIds)
    const final=JSON.parse(r.report())
    return {
      samples:{slots,rows:rows.filter(row=>slotIds.has(row[0])),baselineRows:rows.filter(row=>baseSet.has(row[0]))},
      featureMeta,
      detail:{baseline,controls,final},
      summary:{
        digest,tick:g.tick(),unchanged:digest===g.digest(),scale:config.scale,
        internal:baseline.internal,profile:baseline.profile,stamp,
        opaqueTriangles:baseline.opaqueTriangles??null,
        overdraw:baseline.overdraw??null,
        localLightShadowModes:baseline.localLightShadowModes??null,
        sunCascadeRefresh:baseline.sunCascadeRefresh??null,
        timing:final.timing??baseline.timing??null,
      },
    }
  },{config,tick:report.tick,pairs,features})
  const {samples,featureMeta,detail,summary}=data
  const checks=[
    {assert:'simulation',pass:summary.unchanged&&summary.tick===report.tick},
    {assert:'profile',pass:summary.profile===report.profile},
  ]
  for(const [feature,ctrl] of Object.entries(detail.controls)){
    const matched=['internal','matrix','sun','tick'].every(k=>JSON.stringify(detail.baseline[k])===JSON.stringify(ctrl[k]))
    const toggledOff=!featureEnabledInReport(ctrl.shading,feature)
    checks.push({assert:'toggle.'+feature,pass:matched&&toggledOff,observed:{matched,toggledOff}})
  }
  Object.assign(report,{
    samples,summary,checks,
    counters:{
      opaqueTriangles:summary.opaqueTriangles,
      overdraw:summary.overdraw,
      localLightShadowModes:summary.localLightShadowModes,
      sunCascadeRefresh:summary.sunCascadeRefresh,
      timing:summary.timing,
    },
    notes:[
      'Matched ABBA/BAAB shading toggle trials at a fixed tick, time, camera and scale without image readback or simulation advance.',
      'gpuBlockMedianMs measures whole-frame GPU duration delta (on - off) and is immune to async/TBDR pass overlap; forwardBlockMedianMs measures the raw forward pass delta.',
      'Residual GPU time represents base opaque/transparent shading, overdraw, shadow depth passes and post-processing not toggled off.',
    ],
  })
  if(summary.stamp===false){
    report.verdict='unavailable'
    report.reason='GPU timestamp queries unavailable on this adapter'
    return
  }
  const analysis=analyzeForward(samples.rows,samples.slots,samples.baselineRows,featureMeta,report.profile)
  Object.assign(report,analysis)
  if(checks.some(c=>!c.pass)){
    report.verdict='fail'
    report.reason='The camera, tick, profile or shading toggle control did not match'
  }
}
