// In-memory live observer only. All times are measured in milliseconds.
// CPU samples share performance.timeOrigin. WebGPU has a separate timebase.
import {gzipSync} from 'node:zlib'
const passes=['visibility','shadowNear','shadowFar','indirect','forward','depthHistory','atmosphere','temporal','bloom','transfer','interface','custom0','custom1','custom2','custom3','particles','volumeLighting']
const stages=['prepareInputs','script','prepareAfterScript','physics','commit','trail']
const finite=Number.isFinite
const last=(a)=>a[a.length-1]
const at=(list,p)=>list[Math.max(0,Math.ceil(list.length*p)-1)]
export function statistics(samples,unit='ms'){
  const v=samples.filter(finite)
  const n=v.length
  if(!n)return {count:0,unit,unavailable:'No measured samples in this window'}
  const sum=v.reduce((a,b)=>a+b,0),mean=sum/n
  const variance=v.reduce((s,x)=>s+(x-mean)**2,0)/n
  const sorted=v.slice().sort((a,b)=>a-b),median=at(sorted,.5)
  const mad=at(v.map(x=>Math.abs(x-median)).sort((a,b)=>a-b),.5)
  const changes=v.slice(1).map((x,i)=>Math.abs(x-v[i])).sort((a,b)=>a-b)
  return {unit,count:n,min:sorted[0],mean,p50:median,p95:at(sorted,.95),p99:at(sorted,.99),max:last(sorted),
    variance,stddev:Math.sqrt(variance),mad,p95AbsoluteStep:at(changes,.95)??null}
}
function rowsByFrame(list){
  const by=new Map()
  for(const row of list){
    if(!by.has(row.frame))by.set(row.frame,[])
    by.get(row.frame).push(row)
  }
  return by
}
const sum=(list,fn)=>list.reduce((v,x)=>v+(fn(x)||0),0)
const markerKey=r=>r.kind==='module'?'module.'+r.name:r.kind+'.'+r.module.replaceAll('.','%2E')+'.'+r.name
function summarize(history){
  const gpu=new Map(history.gpu.map(r=>[r[0],r]))
  const detail=new Map(history.layout.map(r=>[r[0],r]))
  const tickTimes=rowsByFrame(history.tickTimes)
  const marks=rowsByFrame(history.marks)
  let prev
  return history.frames.map(f=>{
    const {frame,tick,prior,run,gpuFrame}=f
    const m=marks.get(frame)||[]
    const sample=gpu.get(gpuFrame)
    const timestamps=detail.get(gpuFrame)
    const ticks=(tickTimes.get(frame)||[]).map(x=>x.timing)
    const a=history.allocations.findLast(x=>x.frame<=gpuFrame)
    const values=Object.create(null)
    const put=(name,v)=>{if(finite(v))(values[name]??=[]).push(v)}
    put('cpu.worker',f.workerDurationMs)
    put('cpu.advance',f.simulationMs)
    put('cpu.encode',f.encodeMs)
    put('cpu.stream',f.streamMs)
    put('cpu.poses',f.passCPU?.[0])
    put('cpu.instances',f.passCPU?.[1])
    put('cpu.lighting',f.passCPU?.[2])
    put('observer.draw',f.observerMs)
    put('observer.telemetry',f.instrumentation?.hostCallbackMs)
    put('observer.visibilityIssue',f.surveyIssueMs)
    put('observer.motionRead',f.timing)
    put('memory.wasm',f.wasmBytes)
    if(a?.frame===gpuFrame&&a)put('memory.gpuEstimate',a.bytes)
    if(prev)put('frame.interval',f.frameStart-prev.frameStart)
    if(!f.superseded)put('frame.toOpportunity',f.renderOpportunity-f.frameStart)
    put('gpu.total',sample?.[1])
    for(let i=0;i<passes.length;i++)put('gpu.'+passes[i],timestamps?.[i*2+3]??sample?.[i+2])
    for(const row of ticks){
      put('cpu.tick',row[7]-row[1])
      for(let i=0;i<stages.length;i++){
        const d=row[i+2]-row[i+1]
        if(d>=0&&row[i+1]>=f.frameStart-1)put('cpu.'+stages[i],d)
      }
    }
    for(const r of m){
      const name=markerKey(r)
      put(name,r.value)
      if(r.kind==='extension'){
        for(const [phase,ms] of Object.entries(r.costs?.time||{}))put(name+'.'+phase,ms)
      }else if(r.kind==='module'){
        put('selfModule.'+r.name,r.selfMs)
        for(const [phase,ms] of Object.entries(r.costs?.vm||{}))put('vm.'+r.name+'.'+phase,ms)
      }
      else if(r.kind==='span')put('self.'+name.slice(5),r.selfMs??r.selfSteps)
    }
    prev=f
    return {frame,tick,prior,run,gpuFrame,values,ticks,markers:m,timestamps,allocation:a,raw:f}
  })
}
function range(history,a){
  const all=summarize(history)
  if(!all.length)throw new Error('Waiting for the first frame')
  const oldest=all[0].frame,newest=last(all).frame
  const from=a.after??0,through=a.through??newest
  let rows=all.filter(x=>x.frame>from&&x.frame<=through)
  if(!rows.length)throw new Error('The selected frame range is empty or has expired')
  let center=a.center,spike
  if(a.spike){
    if(a.center!=null)throw new Error('Select center or spike')
    for(const row of rows){
      for(const v of row.values[a.spike]||[]){
        if(!spike||v>spike.value)spike={name:a.spike,frame:row.frame,tick:row.tick,value:v}
      }
    }
    if(!spike)throw new Error('No samples for '+a.spike+'. Use runtime.window to discover measured metrics')
    center=spike.frame
  }
  if(center!=null){
    const radius=a.radius??12
    if(radius<0||radius>360||!rows.some(r=>r.frame===center))throw new Error('Use a retained center frame and radius 0..360')
    rows=rows.filter(r=>Math.abs(r.frame-center)<=radius)
  }
  const first=rows[0],end=last(rows)
  const window={oldest,newest,first:first.frame,last:end.frame,fromTick:first.tick,toTick:end.tick,frames:rows.length,
      firstRun:first.run,lastRun:end.run,gap:from>0&&from+1<oldest,pending:through>newest,
      clipped:!!center&&(first.frame>center-(a.radius??12)||end.frame<center+(a.radius??12)),center,spike}
  return {window,rows}
}
function report(rows,window,history,a){
  const grouped=new Map(),labels=new Map(),tracked=new Map()
  const counters=new Set()
  for(const r of rows){
    for(const [k,list] of Object.entries(r.values)){
      if(!grouped.has(k))grouped.set(k,[])
      grouped.get(k).push(...list)
    }
    for(const m of r.markers){
      const k=markerKey(m)
      labels.set(k,m.unit)
      if(m.kind==='span')labels.set('self.'+k.slice(5),m.unit)
      if(m.kind==='counter')counters.add(k)
      if(m.kind==='track')tracked.set(k,{value:m.value,tick:m.tick,frame:r.frame,unit:m.unit})
    }
  }
  const metrics={}
  for(const [name,values] of grouped){
    const unit=labels.get(name)??(name.startsWith('memory.')?'bytes':'ms')
    const stats=statistics(values,unit)
    if(counters.has(name))stats.delta=sum(values,v=>v)
    metrics[name]=stats
  }
  const first=rows[0],end=last(rows)
  const inputs=history.inputs.filter(i=>i.arrival>=first.raw.frameStart&&i.arrival<=end.raw.arrival)
  const report={window,metrics,tracked:Object.fromEntries(tracked),inputs:inputs.length,
    measured:{mode:'live development game',cpuClock:'performance.timeOrigin + performance.now',
      gpuClock:'WebGPU timestamp-query, independent relative clock and delayed readback',
      observedTicks:sum(rows,r=>r.ticks.length),gpuFrames:metrics['gpu.total']?.count||0,
      scriptFrames:rows.filter(r=>r.markers.length).length,
      markerErrors:sum(rows,r=>r.raw.instrumentation?.dropped),
      markerExpiry:sum(rows,r=>r.raw.instrumentation?.expired),
      markerCallbacks:sum(rows,r=>r.raw.instrumentation?.callbacks),
      markerWindowStart:history.marks[0]?.frame,profiledFrames:rows.filter(r=>r.raw.instrumentation).length,
      allocationSample:end.allocation,
      variance:'population variance, squared units',mad:'median absolute deviation',
      overhead:'observer.draw, observer.motionRead and observer.telemetry are measured subsets. Includes no estimate for IPC or scheduling.',
      attribution:'Allocation snapshots are estimates shared across draws. Worker includes encode and submit. Module times include VM marshalling. Step spans subtract nested fuel in selfSteps and share the enclosing module timestamp. Batch overhead is shared. Frame intervals include waits.',
      unavailable:[!metrics['gpu.total']&&'No GPU timestamp queries returned for these frames',
        !metrics['cpu.tick']&&'Detailed tick boundaries require a profile subscription and compatible build',
        !metrics['memory.gpuEstimate']&&'No new allocation report in range',
        'Physical scanout, device clock alignment, exact driver residency and per-draw timestamps'].filter(Boolean)}}
  if(a.raw){
    const start=a.start||0,limit=a.limit||32
    const page=[]
    let bytes=0
    for(const r of rows.slice(start,start+limit)){
      const {frame,run,tick,prior,gpuFrame,values,markers,ticks,timestamps,raw}=r
      const sample={frame,run,tick,prior,gpuFrame,values,ticks,passOffsets:timestamps?.slice(2),deviceMs:timestamps?.[1],
        workerStart:raw.frameStart,workerRendered:raw.workerMs,arrival:raw.arrival,opportunity:raw.renderOpportunity,
        superseded:raw.superseded,markers:markers.slice(0,256),omittedMarkers:Math.max(0,markers.length-256)}
      const size=JSON.stringify(sample).length
      if(page.length&&bytes+size>350000)break
      page.push(sample);bytes+=size
    }
    report.raw={rows:page,next:start+page.length<rows.length?start+page.length:null,passes,
        boundaries:['tick','start','beforeScript','afterScript','beforePhysics','afterPhysics','beforeCommitTrail','end'],
        convention:'Pass offsets are pairs of relative start and duration in ms. Null means unavailable. Reuse through and after to pin the range for later pages.'}
  }
  return report
}
function trace({rows,window},history,id){
  const traceEvents=[]
  const mark=(pid,tid,name)=>traceEvents.push({ph:'M',name:tid?'thread_name':'process_name',pid,tid,ts:0,args:{name}})
  const origin=rows[0].raw.frameStart
  if(!finite(origin))throw Error('No compatible frame timeline')
  const deviceStart=rows.find(r=>finite(r.timestamps?.[1]))?.timestamps[1]
  mark(1,0,'Game '+id.build)
  mark(1,1,'Worker')
  mark(1,2,'Browser opportunities')
  mark(1,3,'Counters and memory')
  mark(1,4,'Psychoscript')
  mark(1,7,'Portable extensions')
  mark(2,0,'GPU relative time, origin uncalibrated')
  mark(2,1,'WebGPU')
  const micros=v=>Math.round(v*1000)
  const x=(tid,name,at,duration,args,cat='cpu')=>{
    if(!finite(at)||!finite(duration)||duration<0)return
    const pid=cat==='gpu'?2:1
    const ts=micros(at-(pid===2?deviceStart:origin))
    if(ts<0)return
    // Round script endpoints in a shared timebase so nested spans that
    // end together don't appear to protrude one microsecond past a parent.
    const dur=cat==='script'?Math.max(0,micros(at+duration-origin)-ts):micros(duration)
    traceEvents.push({ph:'X',pid,tid,name,ts,dur,cat,args})
  }
  const event=(name,at,args,tid=2)=>{
    if(finite(at)&&at>=origin)traceEvents.push({ph:'i',s:'t',pid:1,tid,name,ts:micros(at-origin),args})
  }
  const counter=(name,at,args)=>traceEvents.push({ph:'C',pid:1,tid:3,name,ts:micros(at-origin),args})
  const totals=new Map()
  for(const r of rows){
    const {raw:f,frame,tick,gpuFrame,run,timestamps,markers,ticks}=r
    const ref={frame,tick,gpuFrame,run}
    const start=f.frameStart
    x(1,'Worker frame',start,f.workerDurationMs,ref)
    x(1,'Advance',start,f.simulationMs,ref)
    x(1,'Prepare and submit',start+f.simulationMs,f.encodeMs,ref)
    x(1,'Streaming',start+f.simulationMs+f.encodeMs,f.streamMs,ref)
    for(const row of ticks){
      const t={...ref,tick:row[0]}
      x(1,'Fixed step',row[1],row[7]-row[1],t)
      for(let i=0;i<stages.length;i++){
        if(row[i+1]>=start-.01)x(1,stages[i],row[i+1],row[i+2]-row[i+1],t)
      }
    }
    const sorted=markers.slice().sort((a,b)=>a.at-b.at||(a.call??0)-(b.call??0)||(a.id??0)-(b.id??0)||
      Number(b.kind==='module')-Number(a.kind==='module')||(a.depth||0)-(b.depth||0))
    for(const m of sorted){
      const key=m.module.replaceAll('.','%2E')+'.'+m.name
      const tags={...ref,owner:m.owner,module:m.module,tick:m.tick,unit:m.unit,depth:m.depth,rows:m.rows,
        call:m.call,id:m.id,parent:m.parent,selfMs:m.selfMs,shared:m.shared,phase:m.phase}
      if(m.kind==='extension')x(7,key,m.at,m.value,{...tags,costs:m.costs},'extension')
      else if(m.kind==='span'&&m.unit==='steps')event(key,m.at,{...tags,value:m.value,selfSteps:m.selfSteps,timeBasis:m.timeBasis},4)
      else if(m.kind==='span'||m.kind==='module')x(4,m.name,m.at,m.value,{...tags,costs:m.costs},'script')
      else if(m.kind==='track')event(key,m.at,{...tags,value:m.value},4)
      else{
        const series=m.owner&&m.owner!=='world'?key+' ['+m.owner+']':key
        const v=m.kind==='counter'?(totals.get(series)||0)+m.value:m.value
        totals.set(series,v)
        counter(series+(m.unit?' ('+m.unit+')':''),m.at,{value:v})
      }
    }
    if(finite(f.wasmBytes))counter('Wasm bytes',start,{bytes:f.wasmBytes})
    if(r.allocation&&r.allocation.frame===gpuFrame)counter('Estimated GPU bytes',start,{bytes:r.allocation.bytes})
    event(f.superseded?'Superseded':'Render opportunity',f.renderOpportunity,ref)
    if(timestamps){
      const d=timestamps[1]
      x(1,'Device frame',d,r.values['gpu.total']?.[0],ref,'gpu')
      for(let i=0;i<passes.length;i++){
        const [offset,dur]=timestamps.slice(i*2+2,i*2+4)
        if(finite(offset))x(1,passes[i],d+offset,dur,ref,'gpu')
      }
    }
  }
  for(const input of history.inputs)if(input.arrival<=last(rows).raw.arrival)event(input.kind,input.arrival,{serial:input.serial,code:input.key,button:input.button})
  const metadata={...id,window,cpuOrigin:origin,deviceOrigin:deviceStart,alignment:'Independent relative clocks. Correlate by gpuFrame. GPU-to-CPU latency is unavailable.'}
  const bytes=Buffer.from(JSON.stringify({traceEvents,metadata,displayTimeUnit:'ms'}))
  const compressed=gzipSync(bytes,{level:4})
  if(compressed.length>4*1024*1024)throw Error('Trace too large. Narrow the frame interval.')
  return {window,events:traceEvents.length,uncompressed:bytes.length,format:'Chrome trace events, Perfetto compatible',alignment:metadata.alignment,gzip:compressed.toString('base64')}
}
export function profileWindow(history,a,asTrace=false,id={}){
  const found=range(history,a)
  return asTrace?trace(found,history,id):report(found.rows,found.window,history,a)
}
