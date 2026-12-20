// This trial times only the marginal cost of the indirect() calls in forward
// shading. Mode 3 leaves the entire transport and the forward shader running.
// Never qualify release pacing from this camera or subtract whole-frame times.
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'

function dist(xs){
  const pooled=xs.filter(Number.isFinite).sort((a,b)=>a-b)
  const p=x=>pooled[Math.ceil(pooled.length*x)-1]??null
  return {n:pooled.length,p05:p(.05),p50:p(.5),p95:p(.95),p99:p(.99),max:pooled.at(-1)??null}
}
export function analyze(rows,slots,profile){
  const byId=new Map(rows.map(row=>[row[0],row]))
  const pairs=[]
  for(let i=0;i<slots.length;i+=2){
    const [a,b]=slots.slice(i,i+2)
    if(!b||a[1]===b[1])throw Error('Malformed GI trial order')
    const [on,off]=(a[1]===0?[a,b]:[b,a]).map(x=>byId.get(x[0]))
    if(![on?.[1],on?.[5],on?.[6],off?.[1],off?.[5],off?.[6]].every(v=>Number.isFinite(v)&&v>=0))continue
    const integration=on[6]-off[6] // keep signed results including timestamp noise
    pairs.push({index:i/2,on:on[0],off:off[0],forward:on[6],direct:off[6],
       update:on[5],controlUpdate:off[5],integration,combined:integration+on[5],gpu:on[1]})
  }
  const quantiles=Object.fromEntries(['forward','direct','update','controlUpdate','integration','combined','gpu']
    .map(k=>[k,dist(pairs.map(p=>p[k]))]))
  // The signed ABBA average dampens drift over a block. Never filter slow pairs.
  const blocks=[]
  for(let i=1;i<pairs.length;i++){
    const l=pairs[i-1],r=pairs[i]
    if(l.index%2||r.index!==l.index+1)continue
    blocks.push((l.integration+r.integration)/2)
  }
  quantiles.blockDelta=dist(blocks)
  const count=slots.length/2,coverage=pairs.length/count,limit=profile==='compact'?5:3
  const metrics={pairs:pairs.length,requested:count,coverage,blocks:blocks.length,limit,
    gi:quantiles.combined.p95,giUpdate:quantiles.update.p95,
    integration:quantiles.integration.p95,blockMedian:quantiles.blockDelta.p50,
    fullGpu:quantiles.gpu.p95}
  const verdict=coverage<.95?'unavailable':metrics.gi>limit?'fail':'pass'
  return {pairs,metrics,quantiles,verdict,...(coverage<.95?{reason:'Less than 95% of the requested GPU timestamp pairs available'}:{})}
}
export async function measureLighting({args,page,report,camera}){
  const config={...await camera(),scale:args.scale??1,jitter:false,debug:0,effects:true,audit:false,
                 gi:0,rays:0,cut:false,clearGi:false,filmActors:{},mask:[0,0,0,0]}
  report.camera=config
  report.costHarness=createHash('sha256').update(readFileSync(new URL(import.meta.url))).digest('hex')
  const {samples,summary,detail}=await page.evaluate(async({config,tick,pairs})=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    if(tick>0)g.advance(tick)
    const digest=g.digest(),slots=[],rows=[]
    function drain(){
      const data=r.timings()
      if(data.length%12)throw Error('Unrecognized GPU timing row')
      for(let i=0;i<data.length;i+=12)rows.push([...data.subarray(i,i+12)])
    }
    async function submit(gi){
      for(let i=0;i<8;i++){
        await new Promise(requestAnimationFrame)
        if(!r.draw(g,JSON.stringify({...config,gi})))continue
        drain()
        return r.frame_number()
      }
      throw Error('Could not acquire surface')
    }
    for(let i=0;i<32;i++)await submit(0)
    const a=JSON.parse(r.report()),stamp=a.device.timestampsAvailable
    let b
    if(stamp!==false){
      for(let i=0;i<pairs/2;i++){
        for(const mode of i%2?[3,0,0,3]:[0,3,3,0]){
          await submit(mode) // allow transport to settle after every toggle
          slots.push([await submit(mode),mode])
          if(!b&&mode===3)b=JSON.parse(r.report())
        }
      }
      while(r.frame_number()%32)await submit(0)
      const last=slots.at(-1)[0]
      for(let i=0;i<40&&!rows.some(row=>row[0]===last);i++){
        await new Promise(requestAnimationFrame)
        drain()
      }
    }
    const ids=new Set(slots.map(row=>row[0]))
    const final=JSON.parse(r.report())
    return {samples:{slots,rows:rows.filter(row=>ids.has(row[0]))},detail:{full:a,control:b,last:final},
      summary:{digest,tick:g.tick(),unchanged:digest===g.digest(),scale:config.scale,internal:a.internal,profile:a.profile,
        probeBytes:a.lighting.bytes,memoryEstimate:a.memoryEstimate,people:a.cast.soldiers,mounts:a.cast.mounts,siege:a.cast.vehicles,
        probes:a.lighting.probes,rays:[a.lighting.raysScheduled,b?.lighting.raysScheduled],stamp}}
  },{config,tick:report.tick,pairs:args.pairs??48})
  const checks=[
    {assert:'simulation',pass:summary.unchanged&&summary.tick===report.tick},
    {assert:'profile',pass:summary.profile===report.profile},
    {assert:'transport',pass:summary.probes>0&&summary.rays.every(x=>x>0)},
    {assert:'control',pass:detail.full.mode===0&&detail.control?.mode===3&&
      ['internal','matrix','sun','tick','grid'].every(k=>JSON.stringify(detail.full[k])===JSON.stringify(detail.control[k]))}
  ]
  Object.assign(report,{samples,summary,checks,detail,notes:[
    'Matched direct and full forward passes at a fixed tick, time, camera and scale, with probe updates and all effects active. No image readback.',
    'A=full B=direct plus sky. Alternate ABBA and BAAB. Discard one draw per arm, then measure adjacent pairs.',
    'Units are GPU milliseconds. Combined = full update + full forward − control forward. Negative differences reflect noise. Raw rows use the profile.measure GPU columns.',
    'The p95 budget applies to combined samples. Test actual release timing separately.']})
  if(!samples.slots.length){
    report.reason='GPU timestamp queries unavailable on this adapter'
    return
  }
  Object.assign(report,analyze(samples.rows,samples.slots,report.profile))
  if(checks.some(c=>!c.pass)){
    report.verdict='fail'
    report.reason='The camera, tick, profile or lighting control did not match'
  }
  checks.push({assert:'p95.combined',observed:report.metrics.gi,limit:report.metrics.limit,
               pass:report.metrics.coverage>=.95?report.metrics.gi<=report.metrics.limit:null})
}
