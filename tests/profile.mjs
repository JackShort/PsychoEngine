// Passive, local measurements from the shipped player. Drive only public game controls.
import {delay} from './harness.mjs'
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'

const columns={
 frames:['frame','stamp','tick','interval','simulation','encode','streaming','pose','instances','lightingCpu','worker','receipt','hud','wasm','scale','speed','interpolation','sequence'],
 cpu:['tick','simulationTick','vm','orders','steering','crowd','resolution'],
 gpu:['frame','gpu','culling','shadowNear','shadowFar','giUpdate','forward','pyramid','atmosphere','reconstruct','bloom','transfer']
}
function dist(values){
  const s=values.filter(Number.isFinite).sort((a,b)=>a-b)
  const q=p=>s.length?s[Math.max(0,Math.ceil(p*s.length)-1)]:null
  return {n:s.length,min:q(0),p50:q(.5),p95:q(.95),p99:q(.99),max:q(1),over50:s.filter(v=>v>50).length,over100:s.filter(v=>v>100).length}
}
const timed=async(page)=>await page.evaluate(()=>performance.now())
export async function profileRelease({page,report,url,manifest,args,transfer}){
  const compact=report.profile==='compact', warm=!!args.warm
  const duration=Math.max(3,args.seconds??15)
  const link=compact?{mbps:10,rtt:80}:{mbps:20,rtt:50}
  const portable=!!manifest.files['interface.pui']
  const workload=manifest.presentation?.workload||{}
  const startNode=args.start??workload.start??(portable?'begin':'observe')
  const schedule=args.actions??workload.actions??[]
  let prior=0
  if(!Array.isArray(schedule)||schedule.length>128)throw Error('A profile takes up to 128 input actions')
  const valid=s=>typeof s==='string'&&s.length>0&&s.length<128
  if(!valid(startNode))throw Error('Choose a start node ID')
  for(const item of schedule){
    if(!Number.isFinite(item?.at)||item.at<prior||item.at>1||
       ['node','key','up','down'].filter(k=>valid(item[k])).length!==1)throw Error('Invalid scheduled input')
    prior=item.at
  }
  report.profileHarness=createHash('sha256').update(readFileSync(new URL(import.meta.url))).digest('hex')
  const scale=args.scale??'auto'
  report.settings={warm,duration,link,scale,route:args.actions?'custom':workload.name||'play',
    project:manifest.project,startNode,schedule,motion:true,portable,protocol:3}
  await page.addInitScript(({profile,scale})=>{
     localStorage.setItem('game.renderer.profile',profile)
     localStorage.setItem('game.renderer.resolution',String(scale))
     localStorage.setItem('banner-preferences',JSON.stringify({profile,scale,sound:true,volume:0}))
     const hist=window.sampled={frames:[],cpu:[],gpu:[],buffers:[],adjustments:[],capture:{},skips:[]}
     const split=(items,N,out)=>{for(let i=0;i<items.length;i+=N)out.push(Array.from(items.subarray(i,i+N)))}
     new PerformanceObserver(list=>{
         for(const {name,detail,startTime} of list.getEntries()){
            if(name==='game-load')hist.load=detail
            if(name==='first-playable')hist.ready=startTime
            if(name==='game-resolution')hist.adjustments.push(detail)
            if(name==='game-frames')hist.frames.push(...detail)
            if(name==='game-passes'){
               const {cpu,gpu,...frame}=detail
               split(cpu,7,hist.cpu)
               split(gpu,12,hist.gpu)
               hist.buffers.push(frame)
            }
         }
     }).observe({type:'mark',buffered:true})
  },{profile:report.profile,scale})
  const load=async()=>{
    const bytes=transfer.bytes
    await page.goto(url,{waitUntil:'domcontentloaded'})
    await page.waitForFunction(()=>['menu','failure'].includes(document.body.dataset.phase),null,{timeout:35000})
    const message=await page.evaluate(()=>document.body.dataset.phase==='failure'?document.querySelector('#failure-message,#startup')?.textContent||'Player failed':null)
    if(message)throw Error(message)
    const time=await page.evaluate(()=>performance.getEntriesByName('first-playable')[0].startTime)
    return {time,bytes:transfer.bytes-bytes}
  }
  if(warm){
    report.prime=await load()
    await delay(1500)
  }
  const first=await load()
  const inspect=()=>page.evaluate(async()=> (await import(document.querySelector('script[type=module]').src)).inspect())
  async function click(id){
     if(!portable){
        if(id!=='observe')throw Error('Legacy player requires observe')
        return page.locator('#observe').click()
     }
     let snapshot,node
     const deadline=performance.now()+1800
     do{
        snapshot=await inspect()
        node=snapshot.ui.semantics.find(n=>n.id===id&&n.interactive&&!n.disabled)
        if(!node?.bounds)await delay(15)
     }while(!node?.bounds&&performance.now()<deadline)
     if(!node?.bounds)throw Error('No enabled player node '+id+' in '+snapshot.phase+' among '+snapshot.ui.semantics.map(n=>n.id).join(','))
     const {x,y,width,height}=node.bounds
     if(!(width>0&&height>0))throw Error('Empty player node '+id)
     return page.mouse.click(x+width/2,y+height/2)
  }
  const beginInput=await timed(page)
  await click(startNode)
  await page.waitForFunction(()=>['game','playing','failure'].includes(document.body.dataset.phase),null,{timeout:6000})
  if(await page.evaluate(()=>document.body.dataset.phase==='failure'))throw Error('Failed to start game')
  const accepted=await timed(page)
  const start=performance.now()
  const size=duration*1000
  const actions=[]
  async function at(fraction){
      const wait=start+fraction*size-performance.now()
      if(wait>0)await delay(wait)
  }
  for(const action of schedule){
     await at(action.at)
     if(action.key)await page.keyboard.press(action.key)
     else if(action.up)await page.keyboard.up(action.up)
     else if(action.down)await page.keyboard.down(action.down)
     else await click(action.node)
     actions.push({...action,elapsed:performance.now()-start})
  }
  await at(1)
  const end=await timed(page)
  // Receive trailing samples after the window closes. Exclude their later frames.
  // Timestamp-query batches are asynchronous. Wait for a complete later batch
  // or a terminal state, limiting how long slower adapters hold the request.
  await page.waitForFunction(({end,compact})=>{
     const hist=window.sampled,last=hist.frames.at(-1)
     return last?.[1]>=end+(compact?2150:1110)||['result','failure','paused'].includes(document.body.dataset.phase)
  },{end,compact},{timeout:5500}).catch(()=>{})
  const raw=await page.evaluate(()=>window.sampled)
  if(!raw.frames.length||!raw.load)throw Error('No timing marks recorded')
  const frames=raw.frames.filter(r=>r[1]>accepted&&r[1]<end&&r[15]>0&&r[3]>0)
  if(!frames.length)throw Error('No active gameplay frames')
  const gpu=raw.gpu.filter(r=>r[0]>=frames[0][0]&&r[0]<=frames.at(-1)[0])
  const cpu=raw.cpu.filter(r=>r[0]>0&&r[0]<=frames.at(-1)[2])
  const quantiles={}
  for(const [key,data] of Object.entries({frames,gpu,cpu})){
     columns[key].forEach((name,i)=>{quantiles[name]=dist(data.map(r=>r[i]))})
  }
  quantiles.vmActive=dist(cpu.map(r=>r[2]).filter(n=>n>0))
  const {interval,simulationTick,vmActive}=quantiles
  const peaks=raw.buffers.filter(s=>s.frame>=frames[0][0]&&s.frame<=frames.at(-1)[0]+31)
  const gpuBytes=peaks.length?Math.max(...peaks.map(s=>s.bytes)):null
  const indirectBytes=peaks.length?Math.max(...peaks.map(s=>s.gi)):null
  const startupItems=Object.values(manifest.files).filter(v=>v.startup)
  const brotli=transfer.files.some(f=>f.encoding==='br')
  const startup=startupItems.reduce((n,v)=>n+(brotli&&v.brotli?v.brotli.bytes:v.transfer),manifest.entry.transfer)
  const manifestBytes=transfer.files.find(f=>f.name.endsWith('manifest.json'))?.size
  report.settings.encoding=brotli?'br+gzip':'gzip'
  const limits=compact?{p95:35,p99:50,simulation:5,vm:1.25,gpu:24,gi:5,probeBytes:20*1048576,gpuBytes:192*1048576,wasm:128*1048576,firstMs:7000,wire:6000000}:
    {p95:18,p99:25,simulation:3,vm:.75,gpu:12,gi:3,probeBytes:40*1048576,gpuBytes:384*1048576,wasm:192*1048576,firstMs:5000,wire:8000000}
  const metrics={
     p50:interval.p50,p95:interval.p95,p99:interval.p99,frames:interval.n,over50:interval.over50,over100:interval.over100,
     simulation:simulationTick.p95,vm:vmActive.p95,gpu:quantiles.gpu.p95,gi:quantiles.giUpdate.p95,
     gpuBytes,probeBytes:indirectBytes,wasm:quantiles.wasm.max,wire:manifestBytes?startup+manifestBytes:null,
     observedBytes:first.bytes,firstMs:accepted,firstPlayableMs:first.time,inputMs:accepted-beginInput,
     minScale:quantiles.scale.min,maxScale:quantiles.scale.max,ticks:frames.at(-1)[2],
     seconds:(end-accepted)/1000,rate:interval.n*1000/(end-accepted)
  }
  const checks=Object.entries(limits).map(([k,limit])=>({assert:k,observed:metrics[k],limit,pass:metrics[k]==null?null:metrics[k]<=limit}))
  const adapter=await page.evaluate(async()=>{
     const a=await navigator.gpu?.requestAdapter({powerPreference:'high-performance'})
     if(!a)return null
     return {vendor:a.info.vendor,arch:a.info.architecture,description:a.info.description,fallback:a.info.isFallbackAdapter??null}
  })
  for(const [key,expected] of Object.entries(workload.expect||{})){
     const observed=manifest.counts[key]
     checks.push({assert:'counts.'+key,expected,observed,pass:JSON.stringify(expected)===JSON.stringify(observed)})
  }
  checks.push({assert:'profile',observed:raw.load.profile,pass:raw.load.profile===report.profile})
  if(portable){
     const state=await inspect()
     checks.push({assert:'player.errors',observed:[...state.errors,...(state.failure?[state.failure]:[])],pass:!state.errors.length&&!state.failure})
     report.resolution=state.metrics.resolution
     report.cadence=state.metrics.cadence??null
     report.finish={tick:state.tick,phase:state.phase,frame:state.metrics.presented}
  }
  if(typeof scale==='number')checks.push({assert:'scale',expected:scale,observed:[metrics.minScale,metrics.maxScale],
      pass:Math.abs(metrics.minScale-scale)<.002&&Math.abs(metrics.maxScale-scale)<.002})
  checks.push({assert:'simulation.progress',observed:metrics.ticks,pass:metrics.ticks>duration*55})
  const verdict=checks.some(c=>c.pass===false)?'fail':checks.some(c=>c.pass==null)?'unavailable':'pass'
  Object.assign(report,{verdict,checks,metrics,adapter,settings:{...report.settings,seed:raw.load.seed??null},
     startup:raw.load,adjustments:raw.adjustments,columns,quantiles,actions,samples:{frames,cpu,gpu},allocations:peaks,transfers:transfer.files,
     notes:['Frame intervals are measured between animation callbacks submitted to the game worker. They do not establish display scanout.',
       'GPU passes may overlap. The gi metric is the probe update only. Run gi.cost to measure the combined budget in matched forward passes.',
       'GPU and CPU samples use their own frame and tick counters. A null metric means no samples were available.',
       'GPU bytes estimate the engine allocations. Browser and driver-private memory are excluded.']})
}
