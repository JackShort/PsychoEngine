// What `pe verify --play` says about an export: whether it starts and runs. How fast it is depends on the
// computer, so the limits of a measurement decide nothing here. A busy one still makes some of the 60 steps
// a second, and a game that makes next to none stands still.
const deciding=new Set(['player.errors'])

export function summarizeGpuPassTimings(gpuPasses){
  if(!gpuPasses||typeof gpuPasses!=='object')return null
  const passes=(gpuPasses.passes||[]).map(p=>({
    name:p.name,
    minMs:p.raw?.min??null,
    p50Ms:p.raw?.p50??null,
    p95Ms:p.raw?.p95??null,
    meanMs:p.meanRawMs??p.meanNormalizedMs??null,
    maxMs:p.raw?.max??null,
    normalizedP50Ms:p.normalizedMs?.p50??null,
    normalizedP95Ms:p.normalizedMs?.p95??null,
    normalizedMeanMs:p.meanNormalizedMs??null,
    share:p.meanShare??null,
    samples:p.raw?.n??0,
  }))
  const summary={
    available:Boolean(gpuPasses.available),
    frames:gpuPasses.frames??0,
    totalMs:{
      p50:gpuPasses.totalMs?.p50??null,
      p95:gpuPasses.totalMs?.p95??null,
      mean:gpuPasses.meanTotalMs??null,
      max:gpuPasses.totalMs?.max??null,
    },
    overlapped:Boolean(gpuPasses.overlapped),
    overlapRatioP50:gpuPasses.overlapRatio?.p50??null,
    passes,
  }
  if(gpuPasses.intervals?.passes?.length){
    summary.intervals={
      snapshots:gpuPasses.intervals.snapshots,
      totalMsP50:gpuPasses.intervals.totalMs?.p50??null,
      unionMsP50:gpuPasses.intervals.unionMs?.p50??null,
      passes:gpuPasses.intervals.passes.map(p=>({
        name:p.name,
        rawP50Ms:p.rawMs?.p50??null,
        rawP95Ms:p.rawMs?.p95??null,
        exclusiveP50Ms:p.exclusiveMs?.p50??null,
        attributedP50Ms:p.attributedMs?.p50??null,
        watermarkDeltaP50Ms:p.watermarkDeltaMs?.p50??null,
        samples:p.rawMs?.n??0,
      })),
    }
  }
  if(gpuPasses.stages?.length){
    summary.stages=gpuPasses.stages.map(s=>({
      name:s.name,
      p50Ms:s.raw?.p50??null,
      p95Ms:s.raw?.p95??null,
      meanMs:s.meanMs??null,
      maxMs:s.raw?.max??null,
      samples:s.raw?.n??0,
    }))
  }
  return summary
}

export function startReport({checks=[],metrics={},errors=[],external=[],gpuPasses,shaderOverrides,unmatchedShaders,seenShaderLabels,replay}){
  const failed=checks.filter(c=>c.pass===false&&deciding.has(c.assert)).map(c=>c.assert)
  if(replay?!replay.complete:!(metrics.ticks>(metrics.seconds??0)*3))failed.push('simulation.progress')
  const hasOverrides=Array.isArray(shaderOverrides)&&shaderOverrides.length>0
  const unmatched=hasOverrides
    ?(Array.isArray(unmatchedShaders)?unmatchedShaders:shaderOverrides.filter(s=>!(s.matchedCount>0)).map(s=>s.name))
    :[]
  if(unmatched.length)failed.push('shader.unmatched')
  const out={
    verdict:failed.length||errors.length||external.length?'fail':'pass',failed,
    firstPlayableMs:metrics.firstPlayableMs??null,ticks:metrics.ticks??0,framesPerSecond:metrics.rate??null,
  }
  if(gpuPasses&&typeof gpuPasses==='object'){
    out.gpuPassTimings=summarizeGpuPassTimings(gpuPasses)
  }
  if(hasOverrides){
    out.shaderOverrides=shaderOverrides
    if(unmatched.length){
      out.unmatchedShaders=unmatched
      const hint=Array.isArray(seenShaderLabels)&&seenShaderLabels.length
        ?` (compiled labels: ${seenShaderLabels.slice(0,24).join(', ')}${seenShaderLabels.length>24?', ...':''})`
        :''
      out.reason=`Unmatched shader override(s): ${unmatched.join(', ')}${hint}`
    }
  }
  return out
}
