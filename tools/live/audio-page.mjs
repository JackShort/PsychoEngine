// Injected into the verified main module by the development harness only.
// Keep this function self-contained. No actor can provide code or file names.
export function installGameAudio(readMixer,mainUrl,worklet,sealed){
  const own=(o,k)=>o&&Object.hasOwn(o,k)
  const samples=ctx=>Math.round(ctx.currentTime*ctx.sampleRate)
  const status=()=>globalThis.__surfaceSession?.status()||{}
  const error=e=>String(e?.message||e).slice(0,320)
  const digest=async b=>[...new Uint8Array(await crypto.subtle.digest('SHA-256',b))]
    .map(n=>n.toString(16).padStart(2,'0')).join('')
  const unpack=s=>Uint8Array.from(atob(s),c=>c.charCodeAt(0))
  let current,ready,preview,playerModule
  const snapshot=m=>{
    const ctx=m?.ctx
    const listener=m?.camera
    const {tick,frame,phase}=status()
    return {sample:ctx?samples(ctx):null,tick:tick??m?.tick??null,frame:frame??null,
      mixerTick:m?.tick??null,phase:m?.phase??phase??null,timeMs:performance.now(),
      listener:listener?.eye?{eye:listener.eye,target:listener.target,roll:listener.roll??0}:null,
      voices:m?.active?.size??0,stream:m?.graphs?.stream?.status?.state?.active?.length??null}
  }
  function inspect(m,listener){
    const ctx=m?.ctx
    const mixer=m?.inspect?.()
    const stamp=snapshot(m)
    const unavailable=listener!=='camera'?'Unknown listener. This game exposes camera.':
      !m||!mixer?'No live game Mixer in this player':
      !m.prefs.sound?'Game audio is disabled':
      !ctx?'Game audio has not been activated by a permitted gesture':
      ctx.state!=='running'?'Game context is '+ctx.state:
      !ctx.audioWorklet?'No AudioWorklet on this origin':null
    const buses=m?.bus?['master',...Object.keys(m.bus)]:[]
    return {available:!unavailable,unavailable,stamp,
      listener:{id:'camera',...stamp.listener,spatial:!!stamp.listener},
      sampleRate:ctx?.sampleRate??null,buses,mixer,preview:preview?.info??null,
      clock:{domain:'AudioContext output samples',sample:stamp.sample,
        baseLatencySeconds:ctx?.baseLatency??null,outputLatencySeconds:ctx?.outputLatency??null,
        outputTimestamp:ctx?.getOutputTimestamp?.()??null},
      source:'live game mix',physicalOutput:'unmeasured',
      voices:mixer?.active??[],previewStream:preview?.graph?.stream?.status??null,
      routing:buses.map(bus=>({bus,tap:bus==='master'?'post-limiter':'post-fader dry'}))}
  }
  function silence(m,cue){
    for(const [id,v] of m.instances)if(v.name===cue){
      m.stopCursor(v)
      m.instances.delete(id)
    }
    for(const v of m.active)if(v.name===cue&&!v.ending)m.release(v)
  }
  async function swapFile(m,info,raw){
    const {cue}=info
    const config=m.config
    const prior=own(config.cues,cue)?config.cues[cue]:null
    if(!prior?.file||prior.graph)throw Error('A WAV preview needs an existing WAV cue')
    const {frames,channels,sampleRate}=info.pcm
    const used=[...m.files.values()].reduce((n,b)=>n+b.length*b.numberOfChannels*4,0)
    const remaining=24*1024*1024-used
    if(frames*channels*4>remaining||raw.byteLength>Math.min(8388608,remaining))
      throw Error('Preview source exceeds decode budget')
    // A pre-existing sealed player may predate Mixer.decodePcm. Its
    // decoder must still reproduce the validated source clock exactly.
    const next=m.decodePcm?m.decodePcm(raw.buffer,remaining)
      :await new OfflineAudioContext(channels,1,sampleRate).decodeAudioData(raw.buffer)
    if(next.sampleRate!==sampleRate||next.length!==frames||next.numberOfChannels!==channels)
      throw Error('Preview source clock mismatch')
    if(m!==readMixer())throw Error('The game changed during decode')
    const local=info.preview
    if(m.files.has(local))throw Error('Preview identity collision')
    const binding={...prior,file:local}
    silence(m,cue)
    m.files.set(local,next)
    m.config={...config,cues:{...config.cues,[cue]:binding}}
    return {info:{...info,prior:prior.file,decodedFrames:next.length,rate:next.sampleRate},restore(){
      silence(m,cue)
      m.config=config
      m.files.delete(local)
    }}
  }

  async function loadPlayer(m){
    if(m.graphs?.stream?.module)return m.graphs.stream.module
    if(!playerModule){
      const response=await fetch(new URL('player_bg.wasm',mainUrl),{mode:'same-origin',redirect:'error'})
      const bytes=await response.arrayBuffer()
      if(!response.ok||await digest(bytes)!==sealed.sha256)throw Error('Incorrect sound runtime')
      playerModule=await WebAssembly.compile(bytes)
    }
    return playerModule
  }
  async function graphData(info,raw){
    const decode=b=>JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(b))
    if(!info.sampleBindings)return {config:decode(raw)}
    // Only the development host can supply this packet. Verify the graph's
    // complete ordered payload and each replacement identity before a swap.
    const n=raw.length>=4?new DataView(raw.buffer,raw.byteOffset,4).getUint32(0,true):0
    if(!n||n+4>=raw.length)throw Error('Incomplete graph sample packet')
    const header=decode(raw.subarray(4,n+4)),samples=new Map()
    const files=header.files
    if(header.version!==1||!header.bank||!Array.isArray(files)||!files.length||
        files.length!==Object.keys(info.sampleBindings).length)
      throw Error('Invalid graph sample packet')
    let offset=4+n
    for(const {file,asset,bytes,sha256} of files){
      const expected=own(info.sampleBindings,file)&&info.sampleBindings[file]
      if(!expected||samples.has(file)||expected.asset!==asset||expected.sha256!==sha256||
          expected.bytes!==bytes||!Number.isSafeInteger(bytes)||bytes<=0||offset+bytes>raw.length)
        throw Error('Graph sample identity mismatch')
      const data=raw.slice(offset,offset+bytes)
      if(await digest(data)!==sha256)throw Error('Graph sample hash mismatch')
      samples.set(file,data)
      offset+=bytes
    }
    if(offset!==raw.length)throw Error('Unexpected trailing sample bytes')
    return {config:header.bank,samples}
  }

  async function swapGraph(m,info,raw){
    const parent=m.graphs
    const {cue}=info
    const before=parent?.plan.bindings[cue]
    if(!before)throw Error('A graph preview needs an existing graph cue')
    const {config,samples}=await graphData(info,raw)
    const continuous=config.graphs[info.graph]?.continuous===true
    if(continuous&&!sealed.worklet)throw Error('Continuous audio is unavailable in this build')
    if(continuous){
      for(const [name,v] of Object.entries(config.parameters||{})){
        const live=m.config.parameters?.[name]
        if(!live||live.min!==v.min||live.max!==v.max)
          throw Error('Preview parameters require matching live declarations')
      }
    }
    const [module,{prepare,sampleLibraryVersion},{spatial}]=await Promise.all([
      loadPlayer(m),import(new URL('audio-graphs.mjs',mainUrl)),import(new URL('audio.mjs',mainUrl))])
    if(m!==readMixer())throw Error('The game changed during graph preparation')
    const proxy=Object.assign(Object.create(m),{config,plugins:{},waiting:[],running:false})
    if(samples&&sampleLibraryVersion!==1)
      throw Error('Running player cannot bind graph samples. Open a build with sample library v1')
    await prepare(proxy,module,spatial,samples)
    const graph=proxy.graphs
    const stop=()=>{
      graph.reset()
      graph.stream?.node?.port.postMessage({dispose:true})
      graph.stream?.node?.disconnect()
      graph.stream?.node?.port.close()
      for(const [id,node]of graph.meters||[]){
        try{(id==='master'?m.master:m.bus[id]).disconnect(node)}catch{}
        try{m.placed?.[id]?.disconnect(node)}catch{}
      }
    }
    try{
      await graph.stream?.load
      if(continuous&&(!graph.stream?.node||graph.stream.status.error))throw Error('Could not activate preview worklet')
      if(m!==readMixer())throw Error('The game changed during graph decode')
    }catch(e){stop();throw e}
    const {play,listener,reset}=parent
    silence(m,cue)
    parent.play=function(id,event,when){
      if(id===cue)return graph.play(id,event,when)
      if(id==null&&(event.stop||own(config.parameters,event.parameter)))graph.play(null,event,when)
      return play.call(this,id,event,when)
    }
    parent.listener=function(camera,time){
      graph.listener(camera,time)
      return listener.call(this,camera,time)
    }
    parent.reset=function(){graph.reset();return reset.call(this)}
    graph.listener(m.camera,m.ctx.currentTime)
    return {info:{...info,prior:before.graph,continuous,appliesTo:'new cue starts'},graph,restore(){
      Object.assign(parent,{play,listener,reset})
      silence(m,cue)
      stop()
    }}
  }
  async function replace(m,a,media){
    if(preview)throw Error('Restore the active audition before replacing another cue')
    const info=a.candidate,raw=unpack(media)
    if(raw.length!==info.bytes||await digest(raw)!==info.sha256)throw Error('Candidate hash mismatch')
    const next=info.kind==='graph'?await swapGraph(m,info,raw):await swapFile(m,info,raw)
    preview={...next,owner:a.attachment,m}
    return inspect(m,'camera')
  }
  function undo(a,detach){
    if(!preview || preview.owner!==a.attachment){
      if(detach)return null
      throw Error('This attachment does not own an active audition')
    }
    const {info}=preview
    if(!detach&&a.preview!==info.preview)throw Error('Preview ID has changed')
    preview.restore()
    preview=null
    return info
  }
  function validate(m,events,n){
    const queue=[]
    for(const spec of events){
      const {cue,repeat=1,offset=0,...params}=spec
      const binding=own(m.config.cues,cue)?m.config.cues[cue]:null
      const bank=preview?.graph&&preview.info.cue===cue?preview.graph:m.graphs
      const graph=own(bank?.plan.bindings,cue)?bank.plan.bindings[cue]:null
      if(spec.parameter){
        const p=own(m.config.parameters,spec.parameter)&&m.config.parameters[spec.parameter]
        if(!p||spec.value<p.min||spec.value>p.max)throw Error('Missing or out-of-range stream parameter')
      }
      if(cue&&!binding&&!graph)throw Error('Unknown cue '+cue)
      const source=binding?.file&&m.files.get(binding.file)
      if(binding?.file&&!source)throw Error('Cue is not decoded')
      if((spec.parameter||spec.stop)&&!m.graphs?.stream?.node&&!preview?.graph?.stream?.node)
        throw Error('Continuous DSP is not active')
      if(graph&&bank.stream?.live.has(graph.graph)){
        if(!spec.instance)throw Error('Continuous DSP needs a stable instance')
        if(!bank.stream.node)throw Error('Continuous DSP has not finished loading')
      }
      if(repeat>1&&!source)throw Error('Repeat requires a recorded WAV cue')
      const pitch=Math.max(.22,Math.min(4,(params.pitch??1)*(binding?.pitch??1)))
      for(let k=0;k<repeat;k++){
        const sample=offset+(k?Math.round(k*source.length*m.ctx.sampleRate/(source.sampleRate*pitch)):0)
        if(sample>=n||queue.length>=64)throw Error('Expanded triggers exceed interval or event limit')
        queue.push({cue,params,offset:sample})
      }
    }
    return queue.sort((a,b)=>a.offset-b.offset)
  }
  function schedule(m,start,queue){
    const events=[]
    for(const {cue,params,offset} of queue){
      const sample=start+offset
      const when=sample/m.ctx.sampleRate
      const prior=m.history.at(-1)
      if(cue)m.play(cue,params,when)
      else m.graphs.play(null,params,when)
      const issued=m.history.at(-1)
      const accepted=!cue||issued!==prior
      events.push({cue,...params,offset,sample,accepted,
        scheduledSample:!accepted?null:Math.round((cue?issued.time:when)*m.ctx.sampleRate)})
    }
    return events
  }
  async function setup(ctx){
    if(current!==ctx){
      current=ctx
      const url=URL.createObjectURL(new Blob([worklet],{type:'text/javascript'}))
      ready=ctx.audioWorklet.addModule(url).finally(()=>URL.revokeObjectURL(url))
    }
    return ready
  }
  async function capture(m,a,initial){
    const started=performance.now()
    const ctx=m.ctx,rate=ctx.sampleRate
    const queue=validate(m,a.events,a.frames)
    const {buses}=a
    const inputs=buses.map(k=>k==='master'?m.analyser:k==='music'?m.duck:m.bus[k])
    if(inputs.some(v=>!v))throw Error('Selected bus is not present')
    try{await setup(ctx)}catch(e){
      return {...initial,available:false,unavailable:'Capture worklet unavailable: '+error(e),
        droppedRanges:a.range?[a.range]:[],missingFrames:a.frames}
    }
    const setupMs=performance.now()-started
    const start=a.range?.[0]??(samples(ctx)+a.leadSamples)
    const stop=start+a.frames
    const requested=[start,stop]
    const now=samples(ctx)
    const failed=unavailable=>({...initial,buses,requested,available:false,unavailable,
      droppedRanges:[requested],missingFrames:a.frames})
    if(stop<=now)return failed('Requested output has already elapsed. No retrospective recording.')
    // Keep the worklet allocation bounded, including explicit future ranges.
    if(!Number.isSafeInteger(a.frames)||a.frames<1||a.frames>Math.max(rate,48000)*600||
       !Number.isSafeInteger(start)||start<0||stop-now>Math.max(rate,48000)*660)
      throw Error('Invalid game audio interval')
    if(queue.length&&start+queue[0].offset<now+Math.ceil(.015*rate))
      return failed('Earliest trigger needs 15 ms scheduling lead')
    const node=new AudioWorkletNode(ctx,'development-game-tap-v1',{
      numberOfInputs:inputs.length,numberOfOutputs:1,outputChannelCount:[2],
      channelCount:2,channelCountMode:'explicit',channelInterpretation:'speakers',
      processorOptions:{start,stop,buses}
    })
    const stamps=[snapshot(m)]
    let sampled,scheduled,timer
    const history=()=>{
      if(stamps.length<192){
        const s=snapshot(m)
        if(s.sample!==stamps.at(-1).sample)stamps.push(s)
      }
    }
    const monitor=setInterval(history,Math.max(66,Math.ceil(1000*(stop-now)/(rate*191))))
    try{
      const result=new Promise(resolve=>{
        timer=setTimeout(()=>resolve({failure:'Timeout or suspended audio clock'}),
          Math.round(1000*(stop-now)/rate)+2500)
        node.onprocessorerror=()=>resolve({failure:'Audio tap failed'})
        node.port.onmessage=e=>resolve(e.data)
      })
      inputs.forEach((src,i)=>src.connect(node,0,i))
      node.connect(ctx.destination)
      scheduled=schedule(m,start,queue)
      sampled=await result
    }finally{
      clearTimeout(timer)
      clearInterval(monitor)
      stamps.push(snapshot(m))
      for(const source of inputs)try{source.disconnect(node)}catch{}
      node.disconnect()
      node.port.postMessage('stop')
      node.port.close()
    }
    if(sampled.failure||!sampled.frames)return {...failed(sampled.failure||'No committed audio samples'),scheduled,stamps}
    const {first,last,frames,quantum,gap,blocks,tapProcessing}=sampled
    // A worklet's final message can precede the main thread's clock
    // publication by one device quantum. Wait for a real timestamp beyond
    // the captured interval. Never invent a sample time on a frozen clock.
    const clockLagAtMessage=Math.max(0,last-stamps.at(-1).sample)
    if(clockLagAtMessage){
      const until=performance.now()+100
      while(ctx.state==='running'&&samples(ctx)<last&&performance.now()<until)
        await new Promise(resolve=>setTimeout(resolve,4))
      stamps.push(snapshot(m))
    }
    const pcm=new Uint8Array(sampled.staging,0,frames*8)
    const droppedRanges=[]
    if(first>start)droppedRanges.push([start,first])
    if(last<stop)droppedRanges.push([last,stop])
    const meters=sampled.meters.map(({bus,sum,peak,inactive})=>({bus,peak,
      rmsDbfs:sum>0?10*Math.log10(sum/(2*frames)):null,inactiveFrames:inactive}))
    const final=inspect(m,'camera')
    const before=initial.mixer?.graphs?.continuous,after=final.mixer?.graphs?.continuous
    const count=read=>{
      const a=read(before?.timing),b=read(after?.timing)
      return Number.isSafeInteger(a)&&Number.isSafeInteger(b)&&b>=a?b-a:null
    }
    return {available:true,source:'live game mix',listener:initial.listener,channels:2,
      sampleRate:rate,requested,range:[first,last],frames,missingFrames:a.frames-frames,
      droppedRanges,complete:!droppedRanges.length,buses,meters,stamps,scheduled,
      tap:buses[0]==='master'?'post-limiter game output':'selected dry post-fader sum',
      preview:initial.preview,clock:initial.clock,gap,quantum,blocks,tapProcessing,setupMs,
      elapsedMs:performance.now()-started,activeAfter:final.voices,
      diagnostics:{before,after,previewStream:final.previewStream,
        clockLagAtMessage,clockBracketed:stamps[0].sample<=first&&stamps.at(-1).sample>=last,
        captureDiscontinuity:sampled.discrepancy,
        lateStreamCommands:before&&after?after.late-before.late:null,
        lateListenerCommands:count(v=>v?.listener?.late),
        lateTransportCommands:count(v=>v?.transport?.late),
        listenerCommands:count(v=>v?.listener?.received),
        transportCommands:count(v=>v?.transport?.received),
        listenerCuts:count(v=>v?.listener?.cuts),
        listenerClockReversals:count(v=>v?.listener?.backward),
        streamDiscontinuities:count(v=>v?.device?.discontinuities),
        streamCatchUpSamples:count(v=>v?.device?.catchUpSamples),
        streamReanchors:count(v=>v?.device?.reanchors),
        streamResets:count(v=>v?.epoch),
        physicalOutput:'unmeasured',deviceUnderruns:null,processorTimingAvailable:!!tapProcessing},
      pcm}
  }
  globalThis.__developmentAudio=async({op,args:a,media})=>{
    if(op==='detach')return undo(a,true)
    const m=readMixer()
    if(op==='audition'&&a.action==='restore'){
      const restored=undo(a,false)
      return {...inspect(m,'camera'),restored}
    }
    const info=inspect(m,a.listener)
    if(op==='audio')return info
    if(op==='audioPrepare'){
      if(!info.available)return info
      try{await setup(m.ctx)}catch(e){
        return {...info,available:false,unavailable:'Capture worklet unavailable: '+error(e)}
      }
      return info
    }
    if(!info.available)return {...info,missingFrames:a.frames,droppedRanges:a.range?[a.range]:[]}
    if(op==='audioCapture')return capture(m,a,info)
    if(op==='audioTap')return capture(m,{...a,events:[]},info)
    if(a.action==='preview')return replace(m,a,media)
    if(a.action==='play'){
      const queue=validate(m,a.events,m.ctx.sampleRate*8)
      const scheduled=schedule(m,samples(m.ctx)+Math.round(.05*m.ctx.sampleRate),queue)
      return {...inspect(m,'camera'),scheduled}
    }
    throw Error('Unsupported sound operation')
  }
}
