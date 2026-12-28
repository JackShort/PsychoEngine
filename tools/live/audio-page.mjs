// Injected into the verified main module by the development harness only.
// Keep this function self-contained. No actor can provide code or file names.
export function installGameAudio(readMixer,worklet){
  const own=(o,k)=>o&&Object.hasOwn(o,k)
  const samples=ctx=>Math.round(ctx.currentTime*ctx.sampleRate)
  const status=()=>globalThis.__surfaceSession?.status()||{}
  const error=e=>String(e?.message||e).slice(0,320)
  const digest=async b=>[...new Uint8Array(await crypto.subtle.digest('SHA-256',b))]
    .map(n=>n.toString(16).padStart(2,'0')).join('')
  const unpack=s=>Uint8Array.fromBase64?Uint8Array.fromBase64(s):Uint8Array.from(atob(s),c=>c.charCodeAt(0))
  let current,ready
  // Read and control the same compiled worker that feeds the hardware.
  // One reply port per operation avoids mixing receipts across attachments.
  async function request(m,command,bytes=new Uint8Array()){
    if(!m?.worker)return null
    await m.graphLoad
    if(!m.worker)return null
    const {port1,port2}=new MessageChannel()
    let timer
    try {
      const result=new Promise((resolve,reject)=>{
        timer=setTimeout(()=>reject(Error('Sound player did not respond')),30000)
        port1.onmessage=({data})=>data.error?reject(Error(data.error)):resolve(data)
        port1.onmessageerror=()=>reject(Error('Sound player transport error'))
      })
      m.worker.postMessage({audit:port2,command,bytes},[port2,bytes.buffer])
      const {answer,report}=await result
      if(m!==readMixer())throw Error('The game changed during the sound operation')
      m.report=report
      return answer
    }finally{clearTimeout(timer);port1.close()}
  }
  const snapshot=m=>{
    const ctx=m?.ctx
    const r=m?.report
    const listener=r?.listener
    const {tick,frame,phase}=status()
    return {sample:ctx?samples(ctx):null,tick:tick??r?.tick??null,frame:frame??null,
      mixerTick:r?.tick??null,phase:r?.phase??phase??null,timeMs:performance.now(),
      listener:listener?.eye?{eye:listener.eye,target:listener.target,roll:listener.roll??0}:null,
      voices:r?.active?.length??r?.active??0,stream:(r?.stream||r?.graphs?.continuous?.state)?.active?.length??null}
  }
  function inspect(m,listener){
    const ctx=m?.ctx
    const mixer=m?.inspect?.()
    const stamp=snapshot(m)
    const unavailable=listener!=='camera'?'Unknown listener. This game exposes camera.':
      !m?.worker||!mixer?'No live game Mixer in this player':
      !m.prefs.sound?'Game audio is disabled':
      !ctx?'Game audio has not been activated by a permitted gesture':
      ctx.state!=='running'?'Game context is '+ctx.state:
      !ctx.audioWorklet?'No AudioWorklet on this origin':
      !m.node||!mixer.tapBuses?.length||m.node.numberOfOutputs!==mixer.tapBuses.length?'Live audio taps are not connected':null
    const buses=mixer?.tapBuses||[]
    return {available:!unavailable,unavailable,stamp,
      listener:{id:'camera',...stamp.listener,spatial:!!stamp.listener},
      sampleRate:ctx?.sampleRate??null,buses,mixer,preview:mixer?.preview??null,
      clock:{domain:'AudioContext output samples',sample:stamp.sample,
        baseLatencySeconds:ctx?.baseLatency??null,outputLatencySeconds:ctx?.outputLatency??null,
        outputTimestamp:ctx?.getOutputTimestamp?.()??null},
      source:'live game mix',physicalOutput:'unmeasured',
      voices:mixer?.active??[],previewStream:mixer?.previewStream??null,
      routing:buses.map(bus=>({bus,tap:bus==='master'?'post-limiter':'post-fader dry'}))}
  }
  async function graphData(info,raw){
    const decode=b=>JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(b))
    if(!info.sampleBindings)return {bank:decode(raw)}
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
      const data=raw.subarray(offset,offset+bytes)
      if(await digest(data)!==sha256)throw Error('Graph sample hash mismatch')
      samples.set(file,{file,offset,bytes})
      offset+=bytes
    }
    if(offset!==raw.length)throw Error('Unexpected trailing sample bytes')
    return {bank:header.bank,files:[...samples.values()]}
  }

  async function replace(m,a,media){
    const {candidate,attachment}=a,raw=unpack(media)
    if(raw.length!==candidate.bytes||await digest(raw)!==candidate.sha256)throw Error('Candidate hash mismatch')
    const packet=candidate.kind==='graph'?await graphData(candidate,raw):{}
    if(m!==readMixer())throw Error('The game changed during preview transfer')
    await request(m,{op:'preview',attachment,candidate,...packet},raw)
    return inspect(m,'camera')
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
    const {buses}=a,source=m.node
    const inputs=buses.map(k=>initial.buses.indexOf(k))
    if(inputs.some(v=>v<0))throw Error('Selected bus is not present')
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
    const node=new AudioWorkletNode(ctx,'development-game-tap-v1',{
      numberOfInputs:inputs.length,numberOfOutputs:1,outputChannelCount:[2],
      channelCount:2,channelCountMode:'explicit',channelInterpretation:'speakers',
      processorOptions:{start,stop,buses}
    })
    const stamps=[snapshot(m)]
    let sampled,scheduled,timer
    const history=()=>{
      if(stamps.length<192){
        m.inspect()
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
      inputs.forEach((out,i)=>source.connect(node,out,i))
      node.connect(ctx.destination)
      if(a.events?.length){
        const answer=await request(m,{op:'schedule',events:a.events,frames:a.frames,start,now:samples(ctx)})
        if(answer?.unavailable||!answer)return failed(answer?.unavailable||'Sound player unavailable')
        scheduled=answer.scheduled
      }else scheduled=[]
      sampled=await result
    }finally{
      clearTimeout(timer)
      clearInterval(monitor)
      stamps.push(snapshot(m))
      try{source.disconnect(node)}catch{}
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
    await request(m)
    const final=inspect(m,'camera')
    const encoded=()=>{
      if(typeof pcm.toBase64==='function')return pcm.toBase64()
      let text=''
      for(let offset=0;offset<pcm.length;offset+=16383)
        text+=btoa(String.fromCharCode(...pcm.subarray(offset,offset+16383)))
      return text
    }
    const before=initial.mixer?.graphs?.continuous||initial.mixer?.stream
    const after=final.mixer?.graphs?.continuous||final.mixer?.stream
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
        lateStreamCommands:Number.isFinite(after?.late-before?.late)?after.late-before.late:null,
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
        physicalOutput:'unmeasured',deviceUnderruns:final.mixer?.underruns-initial.mixer?.underruns,processorTimingAvailable:!!tapProcessing},
      pcm:encoded()}
  }
  globalThis.__developmentAudio=async({op,args:a,media})=>{
    const m=readMixer()
    if(op==='detach')return request(m,{op,attachment:a.attachment})
    if(op==='audition'&&a.action==='restore'){
      const restored=await request(m,{op:'restore',attachment:a.attachment,preview:a.preview})
      if(!restored)throw Error('No live audition')
      return {...inspect(m,'camera'),restored}
    }
    await request(m)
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
      const reply=await request(m,{op:'schedule',events:a.events,now:samples(m.ctx)})
      if(!reply||reply.unavailable)throw Error(reply?.unavailable||'Sound player unavailable')
      return {...inspect(m,'camera'),scheduled:reply.scheduled}
    }
    throw Error('Unsupported sound operation')
  }
}
