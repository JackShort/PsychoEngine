// Runs in the development context only. Browser presentation here means a
// rendering opportunity, not a hardware scanout measurement.
export function instrument() {
  const frames=[],inputs=[],times=[],events=[],cpu=[],allocations=[],layout=[],marks=[],tickTimes=[]
  const now=()=>performance.timeOrigin+performance.now()
  let seq=0,ev=0,latest,count=0,active=false
  const bounded=(list,item,limit)=>{list.push(item);if(list.length>limit)list.splice(0,list.length-limit)}
  const stamp=(e,kind)=>{
    const node=e.target
    const key=node.id||node.dataset?.id||node.name||node.tagName
    bounded(inputs,{serial:++seq,kind,arrival:now(),before:latest?.frame,priorTick:latest?.tick,
      target:key,key:e.code,button:e.button,x:e.clientX,y:e.clientY,isTrusted:e.isTrusted},512)
  }
  for(const kind of ['keydown','keyup','pointerdown','pointerup','click','focusin','change'])addEventListener(kind,e=>stamp(e,kind),true)
  // Bound high-rate relative motion to a single row per uninterrupted
  // sequence of deltas before a submitted frame. Never revise a row after
  // the worker has observed its serial, even if presentation is delayed.
  let motion
  document.addEventListener('pointerlockchange',e=>{
    motion=null
    stamp(e,'pointerlockchange')
    inputs.at(-1).locked=!!document.pointerLockElement
    inputs.at(-1).target=document.pointerLockElement?.id||null
  },true)
  addEventListener('mousemove',e=>{
    if(!document.pointerLockElement||!(e.movementX||e.movementY))return
    if(!motion||inputs.at(-1)!==motion||motion.isTrusted!==e.isTrusted){
      stamp(e,'mousemove')
      motion=inputs.at(-1)
      Object.assign(motion,{locked:true,dx:0,dy:0,samples:0})
    }
    motion.dx+=e.movementX
    motion.dy+=e.movementY
    motion.samples++
    motion.lastArrival=now()
  },true)
  const Original=globalThis.Worker
  globalThis.Worker=class extends Original{
    postMessage(packet,...args){
      if(packet?.op==='frame'){
        motion=null
        const liveEdit=globalThis.__liveEdit?.framePayload?.()
        return super.postMessage({...packet,observedInput:seq,...(liveEdit?{liveEdit}:{})},...args)
      }
      return super.postMessage(packet,...args)
    }
    constructor(...args){
      super(...args)
      if(!String(args[0]).includes('runtime.mjs'))return
      globalThis.__liveEdit?.attachWorker?.(this)
      this.addEventListener('message',e=>{
        const data=e.data
        if(data?.type==='statistics'){
          const stride=data.spanWidth===36?36:24
          for(let i=0;i<data.spanLayout?.length;i+=stride)bounded(layout,[...data.spanLayout.slice(i,i+stride)],1024)
          for(let i=0;i<data.gpu.length;i+=12)bounded(times,[...data.gpu.slice(i,i+12)],2048)
          for(let i=0;i<data.cpu.length;i+=7)bounded(cpu,[...data.cpu.slice(i,i+7)],4096)
          bounded(allocations,{at:now(),frame:data.frame,bytes:data.bytes,gi:data.gi,internal:data.internal,profile:data.profile,
              device:data.device,slots:data.slots?.length},96)
        }
        if(data?.type!=='frame'||!data.observed)return
        for(const entry of data.surveys||[]){
          const match=frames.findLast(s=>s.frame===entry.frame)
          if(match){
            if(entry.unavailable)match.surveyUnavailable=entry.unavailable
            else{match.survey=entry;match.gpuFrame=entry.gpuFrame}
          }
        }
        const row=data.observed
        // Bind diagnostic results to the exact submitted frame. An inspect()
        // on the next animation callback could already see a newer camera.
        const arm=data.cameraArm
        if(arm&&arm.tick===row.tick&&arm.frame===row.gpuFrame&&arm.frame===data.frame&&arm.tick===data.tick)
          row.cameraArm=arm
        if(row.instrumentation){
          const {markers,ticks,...rest}=row.instrumentation
          for(const m of markers)bounded(marks,{...m,frame:row.frame,run:row.run},8192)
          for(const timing of ticks)bounded(tickTimes,{timing,frame:row.frame,run:row.run},4096)
          row.instrumentation=rest
        }
        row.arrival=now();row.inputSerial=row.inputCursor??seq;row.wasmBytes=data.memory;row.resident=data.complete
        row.simulationMs=data.simulation;row.encodeMs=data.encode;row.workerDurationMs=data.worker
        row.streamMs=data.stream;row.passCPU=[...data.breakdown]
        ev+=row.lostEvents||0
        for(const signal of row.events)bounded(events,{index:++ev,frame:row.frame,signal},1024)
        bounded(frames,row,720)
        latest=row
        requestAnimationFrame(()=>{
          row.renderOpportunity=now()
          row.superseded=latest.frame>row.frame
          if(active&&row.detailed){
            const current=globalThis.__observePage?.()
            row.screen={phase:document.body.dataset.phase||current?.phase,tick:current?.tick,input:current?.input,
              display:current?.display,hud:current?.hud,audio:current?.audio,ui:globalThis.__inspectUI?.({})}
          }
          requestAnimationFrame(()=>{row.presentedBy=now();count++})
        })
      })
    }
  }
  globalThis.__surfaceSession={
    status(){return {frame:latest?.frame,tick:latest?.tick,phase:document.body.dataset.phase,observed:count,lastInput:seq}},
    // Whether the game takes what a player does. Behind its loading screen it already draws, but it
    // drops every key, so that a game which was started there would wait in its menu for ever.
    opened(){
      const phase=document.body?.dataset.phase
      return phase==='failure'?'failed':count>=2&&phase!=='loading'&&'open'
    },
    engage(){active=true},
    async snapshot(frame){
      const limit=now()+2200
      let row=frames.find(s=>s.frame===frame)
      while(!row&&(!latest||latest.frame<frame)&&now()<limit){await new Promise(r=>setTimeout(r,4));row=frames.find(s=>s.frame===frame)}
      if(!row)return {unavailable:'The requested frame left the observation window'}
      while(!row.presentedBy&&now()<limit)await new Promise(r=>setTimeout(r,6))
      const {screen,...stamp}=row
      return {stamp,screen,arrival:inputs.filter(e=>e.serial<=row.inputSerial).slice(-20),
        measured:'Worker submission, game frame acknowledgement and browser animation-frame timestamps',
        unavailable:row.presentedBy&&!row.superseded?'Physical display scanout and speaker latency':row.superseded?'Superseded before browser presentation':'Presentation timestamp unavailable'}
    },
    observations({after=0,limit=60,mode='frames',kind,entity,interval=1}={}){
      const dataset=mode==='events'?events:mode==='inputs'?inputs:frames
      const cursor=mode==='events'?'index':mode==='inputs'?'serial':'frame'
      const first=dataset[0]?.[cursor]??0,last=dataset.at(-1)?.[cursor]??0
      const items=[]
      let next=after
      for(const item of dataset){
        if(item[cursor]<=after)continue
        next=item[cursor]
        if(mode==='frames'&&item.frame%interval!==0)continue
        if(kind&&(item.kind||item.signal?.kind)!==kind)continue
        if(entity&&mode==='events'&&item.signal?.entity!==entity&&!String(item.signal?.detail||'').includes(entity))continue
        const {screen,...data}=item
        items.push(data)
        if(items.length===limit)break
      }
      const missing=mode==='events'?dataset.some((v,i)=>i&&v.index>after&&v.index<=next&&dataset[i-1].index+1<v.index):false
      return {mode,first,last,next,rows:items,gap:missing||after>0&&first>after+1,status:this.status()}
    },
    samples({entity,after=0,profile=false}={}){
      const selected=frames.filter(row=>row.frame>=after)
      const summarize=({screen,watch,motion,ticks,survey,...f})=>{
        const timing=ticks?.reduce((s,t)=>s+(t.readMs||0),0)||0
        const visibility=survey?.subjects?.[entity]
        return {...f,timing,
          pose:motion?.[entity],
          visibility,depthSize:visibility?[survey.width,survey.height]:undefined,
          surveyLatencyMs:survey?.completedMs,
          ticks:entity?ticks?.map(({actors,...r})=>({...r,actor:actors[entity]})):undefined}
      }
      const data=profile?{layout,marks,tickTimes}:{}
      return {...data,gpu:times,cpu,allocations,inputs,frames:selected.map(summarize),oldest:frames[0]?.frame,now:now()}
    }
  }
}
