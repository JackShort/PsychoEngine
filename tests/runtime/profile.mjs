// Passive, local measurements from the shipped player. Drive only public game controls.
import {delay} from './harness.mjs'
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'

const columns={
 frames:['frame','stamp','tick','interval','simulation','encode','streaming','pose','instances','lightingCpu','worker','receipt','hud','wasm','scale','speed','interpolation','sequence','targetHz','displayMs','busyCallbacks','heldCallbacks','submitDelay','resumeDelay'],
 cpu:['tick','simulationTick','vm','orders','steering','crowd','resolution'],
 gpu:['frame','gpu','culling','shadowNear','shadowFar','giUpdate','forward','pyramid','atmosphere','reconstruct','bloom','transfer']
}
function dist(values){
  const s=values.filter(Number.isFinite).sort((a,b)=>a-b)
  const q=p=>s.length?s[Math.max(0,Math.ceil(p*s.length)-1)]:null
  return {n:s.length,min:q(0),p50:q(.5),p95:q(.95),p99:q(.99),max:q(1),over50:s.filter(v=>v>50).length,over100:s.filter(v=>v>100).length}
}
// Timing rows are joined by frame identity, never by arrival order. Device
// replacement can restart the counter and older exports lack callback counts.
// Distinguish animation timestamps, the instant controls are sampled, and
// receipt of a worker reply. All three use the browser main thread clock.
// Only join consecutive submissions within one target and device epoch.
function deliveryGaps(rows){
  const inputs=[],replies=[],resumed=[]
  let previous
  for(const row of rows){
    const [frame,time]=row,sequence=row[17],delay=row[22],resume=row[23]??0,latency=row[11]
    if(![time,delay,resume,latency].every(Number.isFinite)||resume<0||delay<resume||latency<0||
       !Number.isSafeInteger(frame)||!Number.isSafeInteger(sequence)){
      previous=null
      continue
    }
    const input=time+delay-resume,reply=input+latency
    if(resume>0)resumed.push(resume)
    if(previous&&frame===previous.frame+1&&sequence===previous.sequence+1&&
       input>=previous.reply&&reply>=input){
      inputs.push(input-previous.input)
      replies.push(reply-previous.reply)
    }
    previous={frame,sequence,input,reply}
  }
  return {inputGap:dist(inputs),replyGap:dist(replies),resumed:dist(resumed)}
}

export function passOverlapSummary(gpu,buffers=[]){
  const passCols=columns.gpu.slice(2)
  const totals=[],sums=[],ratios=[]
  const rawByPass=Object.fromEntries(passCols.map(k=>[k,[]]))
  const shareByPass=Object.fromEntries(passCols.map(k=>[k,[]]))
  const normByPass=Object.fromEntries(passCols.map(k=>[k,[]]))
  let overlappedFrames=0
  for(const row of gpu){
    const total=row[1]
    if(!Number.isFinite(total)||total<=0)continue
    let sum=0
    const finite=[]
    for(let i=0;i<passCols.length;i++){
      const v=row[2+i]
      if(Number.isFinite(v)&&v>=0){
        sum+=v
        finite.push([passCols[i],v])
        rawByPass[passCols[i]].push(v)
      }
    }
    if(sum<=0)continue
    const ratio=sum/total
    totals.push(total)
    sums.push(sum)
    ratios.push(ratio)
    if(ratio>1.15)overlappedFrames++
    for(const [name,v] of finite){
      const share=v/sum
      shareByPass[name].push(share)
      normByPass[name].push(total*share)
    }
  }
  const overlapRatio=dist(ratios)
  const overlapped=(overlapRatio.p50??0)>1.15||(overlapRatio.p95??0)>1.25
  const mean=xs=>xs.length?xs.reduce((a,b)=>a+b,0)/xs.length:null
  const passes=passCols.map(name=>({
    name,
    raw:dist(rawByPass[name]),
    meanRawMs:mean(rawByPass[name]),
    meanShare:mean(shareByPass[name]),
    meanNormalizedMs:mean(normByPass[name]),
    normalizedShare:dist(shareByPass[name]),
    normalizedMs:dist(normByPass[name]),
  })).filter(p=>p.raw.n>0).sort((a,b)=>(b.meanNormalizedMs??0)-(a.meanNormalizedMs??0))
  // Aggregate exact sweep-line interval attribution from renderer.report().timing when present.
  const timedSnapshots=buffers.map(b=>b?.timing).filter(t=>t&&Array.isArray(t.passes)&&Number.isFinite(t.totalMs)&&t.totalMs>0)
  let intervals=null
  if(timedSnapshots.length){
    const byPass=new Map()
    for(const snap of timedSnapshots){
      for(const p of snap.passes){
        const passName=p.name??p.label
        if(!passName)continue
        let entry=byPass.get(passName)
        if(!entry){entry={raw:[],exclusive:[],attributed:[],share:[],watermark:[]};byPass.set(passName,entry)}
        entry.raw.push(p.rawMs);entry.exclusive.push(p.exclusiveMs);entry.attributed.push(p.attributedMs)
        entry.share.push(p.attributedShare);entry.watermark.push(p.watermarkDeltaMs)
      }
    }
    intervals={
      snapshots:timedSnapshots.length,
      totalMs:dist(timedSnapshots.map(t=>t.totalMs)),
      unionMs:dist(timedSnapshots.map(t=>t.unionMs)),
      overlapRatio:dist(timedSnapshots.map(t=>t.overlapRatio)),
      passes:[...byPass.entries()].map(([name,v])=>({
        name,rawMs:dist(v.raw),exclusiveMs:dist(v.exclusive),attributedMs:dist(v.attributed),
        attributedShare:dist(v.share),watermarkDeltaMs:dist(v.watermark),
      })).sort((a,b)=>(b.watermarkDeltaMs.p50??b.attributedMs.p50??b.rawMs.p50??0)-(a.watermarkDeltaMs.p50??a.attributedMs.p50??a.rawMs.p50??0)),
    }
  }
  const stagesByName=new Map()
  for(const b of buffers){
    for(const st of b?.programs?.stages??[]){
      const ms=st?.timing?.gpuMs
      if(st?.id&&Number.isFinite(ms)&&ms>=0){
        let xs=stagesByName.get(st.id)
        if(!xs){xs=[];stagesByName.set(st.id,xs)}
        xs.push(ms)
      }
    }
  }
  const stages=[...stagesByName.entries()].map(([name,xs])=>({
    name,raw:dist(xs),meanMs:mean(xs),
  })).sort((a,b)=>(b.meanMs??0)-(a.meanMs??0))
  return {
    available:totals.length>0,
    frames:totals.length,
    totalMs:dist(totals),
    meanTotalMs:mean(totals),
    passSumMs:dist(sums),
    overlapRatio,
    overlappedFrames,
    overlappedFraction:totals.length?overlappedFrames/totals.length:0,
    overlapped,
    passes,
    ...(intervals&&{intervals}),
    ...(stages.length&&{stages}),
    ...(overlapped&&{note:'Sum of raw GPU pass durations exceeds total GPU frame time (async/TBDR pass overlap). Use normalizedMs, intervals.attributedMs/watermarkDeltaMs, or profile.forward to attribute per-feature cost.'}),
  }
}

export function pacingSummary(frames,gpu){
  if(!frames.length||!frames.every(row=>row.length>=23&&Number.isFinite(row[18])&&row[18]>0&&Number.isFinite(row[19])&&row[19]>0))
    return {available:false,reason:'Player did not record per-frame pacing'}
  const byId=new Map(), seen=new Set(),groups=new Map()
  for(const [id,cost] of gpu){
    if(byId.has(id))byId.set(id,null)
    else if(Number.isFinite(cost)&&cost>0)byId.set(id,cost)
  }
  for(const frame of frames){
    const id=frame[0],hz=frame[18]
    if(seen.has(id))byId.set(id,null)
    seen.add(id)
    if(!groups.has(hz))groups.set(hz,[])
    groups.get(hz).push(frame)
  }
  const results=[]
  for(const [targetHz,rows] of groups){
    const column=i=>dist(rows.map(row=>row[i]))
    const sum=i=>rows.reduce((t,r)=>t+r[i],0)
    const costs=dist(rows.map(row=>byId.get(row[0])))
    const durationMs=sum(3)
    results.push({targetHz,frames:rows.length,durationMs,
      meanRate:durationMs>0?1000*rows.length/durationMs:null,
      busyCallbacks:sum(20),heldCallbacks:sum(21),
      displayMs:column(19),submitDelay:column(22),interval:column(3),worker:column(10),
      receipt:column(11),gpu:costs,unmatchedGpu:rows.length-costs.n,...deliveryGaps(rows)})
  }
  return {available:true,groups:results}
}

const timed=async(page)=>await page.evaluate(()=>performance.now())
// Count one cold startup, including on a warm run with a priming navigation.
// Charge the actual representation for each request. Keep an allowance for
// every startup item even when the browser has not requested it by the menu.
export function startupTransfer(manifest,files,firstBytes){
  const discovery='/app-'+manifest.build+'/manifest.json'
  const entries=new Map([['/'+manifest.entry.path,manifest.entry]])
  for(const item of Object.values(manifest.files)){
    if(item.startup)entries.set('/'+item.path,item)
  }
  const encodings=new Set()
  const seen=new Set(),direct=[]
  let received=0,repeats=0
  for(const {name,size,encoding} of files){
    const key=name.endsWith('.br')?name.slice(0,-3):name
    if(key!==discovery&&!entries.has(key))continue
    if(!Number.isSafeInteger(size)||size<0)throw Error('Invalid transfer length')
    if(key!==name)direct.push(name)
    else encodings.add(encoding)
    if(seen.has(key))repeats+=size
    seen.add(key)
    received+=size
  }
  const brotli=encodings.has('br')
  const gzip=brotli||encodings.has('gzip')
  const estimates=[]
  for(const [name,item] of entries){
    if(seen.has(name))continue
    const br=brotli&&item.brotli
    estimates.push({name,encoding:br?'br':gzip?'gzip':'identity',bytes:br?br.bytes:gzip?item.transfer:item.bytes})
  }
  const estimated=estimates.reduce((n,r)=>n+r.bytes,0)
  const encoding=(brotli?'br+gzip':gzip?'gzip':'identity')+(direct.length?'+sidecars':'')
  const valid=seen.has(discovery)&&seen.has('/'+manifest.entry.path)&&Number.isSafeInteger(firstBytes)
  const wire=valid?Math.max(received+estimated,firstBytes):null
  return {wire,encoding,received,estimated,firstBytes,repeats,direct,estimates,records:files.length}
}
export function profileCheck(observed,expected,own=false){
  return {assert:'profile',observed,pass:own?Boolean(observed):observed===expected}
}
export function formatCaptureAtLabel(seconds){
  const rounded=Number(seconds.toFixed(3))
  const text=Object.is(rounded,-0)?'0':String(rounded)
  return 'at-'+text+'s'
}

export function buildGameplayTimeline(schedule,captureAt,duration){
  const events=[]
  for(let i=0;i<schedule.length;i++){
    const action=schedule[i]
    events.push({kind:'action',timeMs:action.at*duration*1000,order:i,action})
  }
  if(captureAt!=null){
    if(!Array.isArray(captureAt)||captureAt.length>64)throw Error('captureAt accepts up to 64 timestamps')
    const normalized=[]
    for(const raw of captureAt){
      const sec=Number(raw)
      if(!Number.isFinite(sec)||sec<0||sec>duration)throw Error(`Invalid captureAt timestamp ${raw} (must be between 0 and ${duration} seconds)`)
      normalized.push(sec)
    }
    normalized.sort((a,b)=>a-b)
    const seen=new Set()
    let j=0
    for(const sec of normalized){
      const label=formatCaptureAtLabel(sec)
      if(seen.has(label))continue
      seen.add(label)
      events.push({kind:'capture',timeMs:sec*1000,order:100000+j++,sec,label})
    }
  }
  events.sort((a,b)=>a.timeMs-b.timeMs||a.order-b.order)
  return events
}

// `show(label)` takes a picture of the menu and of the running game. A picture holds the page up, so a measurement has none.
// With `own` the page keeps the quality that it chooses for a visitor.
export async function profileRelease({page,report,url,manifest,args,transfer,show,own}){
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
  const captureAt=args.captureAt??[]
  const timeline=buildGameplayTimeline(schedule,captureAt,duration)
  report.profileHarness=createHash('sha256').update(readFileSync(new URL(import.meta.url))).digest('hex')
  const scale=args.scale??'auto'
  const frameLimit=args.frameLimit??'auto'
  if(frameLimit!=='auto'&&(!portable||![30,40,60,90,120].includes(frameLimit)))throw Error('Fixed frameLimit requires a supported cap and portable UI')
  report.settings={warm,duration,link,scale,frameLimit,route:args.actions?'custom':workload.name||'play',
    project:manifest.project,startNode,schedule,motion:true,portable,protocol:3,
    ...(captureAt.length&&{captureAt})}
  await page.addInitScript(({profile,scale,frameLimit,own})=>{
     if(!own){
        if(frameLimit!=='auto')localStorage.setItem('game.renderer.cadence',String(frameLimit))
        localStorage.setItem('game.renderer.profile',profile)
        localStorage.setItem('game.renderer.resolution',String(scale))
        localStorage.setItem('banner-preferences',JSON.stringify({profile,scale,sound:true,volume:0}))
     }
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
  },{profile:report.profile,scale,frameLimit,own})
  let cold
  const load=async()=>{
    const bytes=transfer.bytes
    await page.goto(url,{waitUntil:'domcontentloaded'})
    await page.waitForFunction(()=>['menu','failure'].includes(document.body.dataset.phase),null,{timeout:150000})
    const message=await page.evaluate(()=>document.body.dataset.phase==='failure'?document.querySelector('#failure-message,#startup')?.textContent||'Player failed':null)
    if(message)throw Error(message)
    const time=await page.evaluate(()=>performance.getEntriesByName('first-playable')[0].startTime)
    const sent=transfer.bytes-bytes
    cold??=startupTransfer(manifest,transfer.files,sent)
    return {time,bytes:sent}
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
  await show?.('menu')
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
  for(const ev of timeline){
     const wait=start+ev.timeMs-performance.now()
     if(wait>0)await delay(wait)
     if(ev.kind==='action'){
        const action=ev.action
        if(action.key)await page.keyboard.press(action.key)
        else if(action.up)await page.keyboard.up(action.up)
        else if(action.down)await page.keyboard.down(action.down)
        else await click(action.node)
        actions.push({...action,elapsed:performance.now()-start})
     }else if(ev.kind==='capture'&&show){
        await show(ev.label,0,{atSeconds:ev.sec,elapsedMs:performance.now()-start})
     }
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
  await show?.('playing')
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
  report.coldTransfer=cold
  report.settings.encoding=cold.encoding
  const limits=compact?{p95:35,p99:50,simulation:5,vm:1.25,gpu:24,gi:5,probeBytes:20*1048576,gpuBytes:192*1048576,wasm:128*1048576,firstMs:7000,wire:6000000}:
    {p95:18,p99:25,simulation:3,vm:.75,gpu:12,gi:3,probeBytes:40*1048576,gpuBytes:384*1048576,wasm:192*1048576,firstMs:5000,wire:8000000}
  const metrics={
     p50:interval.p50,p95:interval.p95,p99:interval.p99,frames:interval.n,over50:interval.over50,over100:interval.over100,
     simulation:simulationTick.p95,vm:vmActive.p95,gpu:quantiles.gpu.p95,gi:quantiles.giUpdate.p95,
     gpuBytes,probeBytes:indirectBytes,wasm:quantiles.wasm.max,wire:cold.wire,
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
  checks.push(profileCheck(raw.load.profile,report.profile,own))
  if(portable){
     const state=await inspect()
     checks.push({assert:'player.errors',observed:[...state.errors,...(state.failure?[state.failure]:[])],pass:!state.errors.length&&!state.failure})
     report.resolution=state.metrics.resolution
     report.qualityRelief=state.metrics.qualityRelief??state.metrics.resolution?.relief??null
     report.cadence=state.metrics.cadence??null
     report.finish={tick:state.tick,phase:state.phase,frame:state.metrics.presented}
  }
  report.pacing=pacingSummary(frames,gpu)
  report.gpuPasses=passOverlapSummary(gpu,peaks)
  if(frameLimit!=='auto'){
    const caps=report.pacing.groups?.map(group=>group.targetHz)??[]
    checks.push({assert:'frameLimit',expected:frameLimit,observed:{mode:report.cadence?.mode??null,caps},
      pass:report.cadence?.mode===frameLimit&&caps.every(hz=>hz===frameLimit)})
  }
  if(typeof scale==='number')checks.push({assert:'scale',expected:scale,observed:[metrics.minScale,metrics.maxScale],
      pass:Math.abs(metrics.minScale-scale)<.002&&Math.abs(metrics.maxScale-scale)<.002})
  checks.push({assert:'simulation.progress',observed:metrics.ticks,pass:metrics.ticks>duration*55})
  const verdict=checks.some(c=>c.pass===false)?'fail':checks.some(c=>c.pass==null)?'unavailable':'pass'
  Object.assign(report,{verdict,checks,metrics,adapter,settings:{...report.settings,seed:raw.load.seed??null},
     startup:raw.load,adjustments:raw.adjustments,columns,quantiles,actions,samples:{frames,cpu,gpu},allocations:peaks,transfers:transfer.files,
     notes:['Frame intervals use the player clock. inputGap and replyGap track consecutive input samples and worker replies. None establish display scanout.',
       'Pacing groups use the target selected at submission. Busy and held counts refer to callbacks, not missed scanouts. Submit delay runs from the animation timestamp to input collection. A resumed frame uses its later player time, recorded as resumeDelay after the animation timestamp.',
       'GPU passes may overlap. The gi metric is the probe update only. Run gi.cost to measure the combined budget in matched forward passes.',
       'GPU and CPU samples use their own frame and tick counters. A null metric means no samples were available.',
       'GPU bytes estimate the engine allocations. Browser and driver-private memory are excluded.']})
}
