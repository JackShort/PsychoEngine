// Browser output adapter. The exported player owns the score, sound graph,
// clocks, asset policy, captions, voice priorities, effects and stereo mix.
import {playerBindings} from './input.mjs'
import {BrowserSpatialVoip} from './webrtc_voip.mjs'
export {BrowserSpatialVoip}
export const audioConfig=(base,overlay,effects)=>({base,overlay,effects})
export const words=(caption,lang='')=>playerBindings().SoundPlayer.words(JSON.stringify(caption??''),lang)

const textEncoder=new TextEncoder()
function wasmExportsOf(target){
  if(!target)return null
  return target.exports??target.e??target
}
function callSpeakerU8(wasm,text,fn){
  const bytes=typeof text==='string'?textEncoder.encode(text):text
  if(wasm?.memory&&typeof wasm.blood_alloc==='function'&&typeof wasm.blood_free==='function'){
    const cap=Math.max(1,bytes.byteLength)
    const ptr=wasm.blood_alloc(cap,16)>>>0
    if(!ptr)return false
    try{
      if(bytes.byteLength>0)new Uint8Array(wasm.memory.buffer,ptr,bytes.byteLength).set(bytes)
      return Boolean(fn(ptr,bytes.byteLength))
    }finally{wasm.blood_free(ptr,cap)}
  }
  return Boolean(fn(bytes,bytes.byteLength))
}
function callSpeakerF32(wasm,pcm,fn){
  const f32=pcm instanceof Float32Array?pcm:new Float32Array(pcm||0)
  if(wasm?.memory&&typeof wasm.blood_alloc==='function'&&typeof wasm.blood_free==='function'){
    const bytes=Math.max(4,f32.byteLength)
    const ptr=wasm.blood_alloc(bytes,4)>>>0
    if(!ptr)return false
    try{
      if(f32.length>0)new Float32Array(wasm.memory.buffer,ptr,f32.length).set(f32)
      return Boolean(fn(ptr,f32.length))
    }finally{wasm.blood_free(ptr,bytes)}
  }
  return Boolean(fn(f32,f32.length))
}

export class Mixer {
  constructor(config,prefs,build,caption,module,budgets) {
    this.prefs=prefs
    this.caption=caption
    this.errors=[]
    this.report={}
    this.connection=0
    this.spatialMode=String(config?.overlay?.spatialMode||config?.base?.spatialMode||config?.spatialMode||'legacy')
    this.voip=null
    this.voipSubmittedFrames=0
    this.wasm=null
    this.speakerHandle=0n
    const directExports=wasmExportsOf(module)
    if(directExports&&typeof directExports.pe_speaker_set_spatial_mode==='function'){
      this.wasm=directExports
    }
    this.graphLoad=new Promise(done=>{this.loaded=done})
    if(!module){this.failed("Compiled sound player unavailable");return}
    if(typeof Worker!=='function'){this.loaded();return}
    try {
      const worker=this.worker=new Worker(new URL('./audio-graphs.mjs',import.meta.url),{type:'module',name:'PsychoEngine sound'})
      worker.onmessage=({data})=>{
        if(data.error)this.error(data.error)
        if(data.failure){this.failed(data.failure);return}
        if(data.captions)for(const [line,ms] of data.captions)
          this.caption?.(words(line,this.prefs.locale||document.documentElement.lang||navigator.language),ms)
        if(data.spatialMode)this.spatialMode=String(data.spatialMode)
        if(data.report){this.report=data.report;this.waiting=false}
        if(data.ready){this.occlusion=data.probe;this.loaded()}
      }
      worker.onerror=e=>this.failed(e.message)
      worker.onmessageerror=()=>this.failed('Audio transport error')
      worker.postMessage({module,build,options:{...config,budgets,prefs,rate:48000}})
    } catch(e) {this.failed(e.message)}
  }
  attachWasmSpeaker(wasm,handle){
    this.wasm=wasmExportsOf(wasm)
    this.speakerHandle=handle?BigInt(handle):0n
    return this
  }
  error(message){this.errors.push(String(message))}
  failed(message) {
    this.unavailable=true
    this.error(message)
    this.disconnect()
    this.loaded()
    this.worker?.terminate()
    this.worker=null
  }
  preload(){return this.graphLoad}
  unlock(){
    if(!this.prefs.sound||document.hidden||this.unavailable||!this.worker)return
    try{
      if(!this.ctx)this.install(new AudioContext({sampleRate:48000,latencyHint:'interactive'}))
      if(this.ctx.state!=='running')this.ctx.resume().catch(e=>this.error(e.message))
      if(this.suspended){this.worker.postMessage({op:'resume'});this.suspended=false}
    } catch(e){this.failed(e.message)}
  }
  install(ctx){
    this.disconnect()
    if(ctx.sampleRate!==48000)throw Error('Expected a 48 kHz output context')
    this.ctx=ctx
    const id=this.connection
    // A development attachment can meter the native dry outputs. Ordinary
    // pages request only the final stereo pair, with no additional packets.
    const taps=typeof globalThis.__developmentAudio==='function'
    const worklet=ctx.audioWorklet.addModule(new URL('./audio-worklet.mjs',import.meta.url))
    Promise.all([worklet,taps?this.graphLoad:null]).then(()=>{
      if(this.connection!==id||!this.worker||ctx.state==='closed')return
      const numberOfOutputs=taps?this.report.tapBuses.length:1
      const node=this.node=new AudioWorkletNode(ctx,'pe-stereo-output',{numberOfInputs:0,numberOfOutputs,outputChannelCount:Array(numberOfOutputs).fill(2)})
      node.onprocessorerror=()=>this.failed('Audio output error')
      const link=new MessageChannel()
      node.port.postMessage({line:link.port1},[link.port1])
      this.worker.postMessage({line:link.port2,rate:ctx.sampleRate,taps},[link.port2])
      node.connect(ctx.destination)
    }).catch(e=>{if(this.connection===id)this.failed(e.message)})
  }
  settings(){this.worker?.postMessage({op:'settings',prefs:this.prefs})}
  scene(phase,tick=0){this.worker?.postMessage({op:'scene',phase,tick})}
  play(cue,event){this.worker?.postMessage({op:'play',cue,event})}
  setSpatialMode(mode='ambisonicsFoa'){
    this.spatialMode=String(mode||'legacy')
    let called=false
    if(this.speakerHandle&&typeof this.wasm?.pe_speaker_set_spatial_mode==='function'){
      try{
        called=callSpeakerU8(this.wasm,this.spatialMode,(p,n)=>this.wasm.pe_speaker_set_spatial_mode(this.speakerHandle,p,n))
      }catch(e){this.error(e?.message??e)}
    }
    if(this.worker){
      this.worker.postMessage({op:'spatialMode',mode:this.spatialMode})
      called=true
    }
    return called
  }
  syncGameAcoustics(gameOrHandle){
    const raw=typeof gameOrHandle==='object'&&gameOrHandle!==null
      ?(gameOrHandle._handle??gameOrHandle.handle??0n)
      :gameOrHandle
    if(!raw)return false
    const gameHandle=BigInt(raw)
    if(this.speakerHandle&&typeof this.wasm?.pe_speaker_sync_game_acoustics==='function'){
      try{return Boolean(this.wasm.pe_speaker_sync_game_acoustics(this.speakerHandle,gameHandle))}
      catch(e){this.error(e?.message??e);return false}
    }
    if(this.worker){
      this.worker.postMessage({op:'syncGameAcoustics',gameHandle:Number(gameHandle)})
      return true
    }
    return false
  }
  applyAcousticsSnapshot(snapshotJson){
    const json=typeof snapshotJson==='string'?snapshotJson:(snapshotJson?JSON.stringify(snapshotJson):'')
    if(!json)return false
    let ok=false
    if(this.speakerHandle&&typeof this.wasm?.pe_speaker_apply_acoustics_json==='function'){
      try{ok=Boolean(callSpeakerU8(this.wasm,json,(p,n)=>this.wasm.pe_speaker_apply_acoustics_json(this.speakerHandle,p,n)))}
      catch(e){this.error(e?.message??e)}
    }
    if(this.worker){
      this.worker.postMessage({op:'applyAcoustics',snapshot:json})
      ok=true
    }
    return ok
  }
  enableVoip(options={}){
    const order=(options.order===2||options.order==='second'||this.spatialMode==='ambisonicsSoa')?2:1
    const maxSeats=Math.max(1,(options.maxSeats??16)>>>0)
    if(this.speakerHandle&&typeof this.wasm?.pe_speaker_voip_enable==='function'){
      try{this.wasm.pe_speaker_voip_enable(this.speakerHandle,order>>>0,maxSeats)}
      catch(e){this.error(e?.message??e)}
    }
    this.worker?.postMessage({op:'voipEnable',order,maxSeats})
    if(options.voip){
      this.voip=options.voip
      return this.voip
    }
    if(this.voip)return this.voip
    const userOnDecoded=typeof options.onDecodedSeatFrame==='function'?options.onDecodedSeatFrame:null
    const userOnSeatSpatial=typeof options.onRemoteSeatSpatial==='function'?options.onRemoteSeatSpatial:null
    this.voip=new BrowserSpatialVoip({
      audioContext:this.ctx??null,
      onError:e=>this.error(e?.message??e),
      ...options,
      onDecodedSeatFrame:(seatId,pcm,seat)=>{
        this.submitVoipPcm(seatId,pcm)
        userOnDecoded?.(seatId,pcm,seat)
      },
      onRemoteSeatSpatial:(seatId,seat)=>{
        this.#syncWasmVoipSeat(seatId,seat)
        userOnSeatSpatial?.(seatId,seat)
      },
    })
    return this.voip
  }
  #syncWasmVoipSeat(seatId,opts={}){
    const id=(seatId??0)>>>0
    const pos=Array.isArray(opts?.worldPos)?opts.worldPos:[0,0,-1]
    const gain=Number(opts?.gain??1)
    const muted=opts?.muted?1:0
    let ok=false
    if(this.speakerHandle&&typeof this.wasm?.pe_speaker_voip_seat==='function'){
      try{
        ok=Boolean(this.wasm.pe_speaker_voip_seat(this.speakerHandle,id,Number(pos[0]??0),Number(pos[1]??0),Number(pos[2]??-1),gain,muted))
      }catch(e){this.error(e?.message??e)}
    }
    if(this.worker){
      this.worker.postMessage({op:'voipSeat',seatId:id,worldPos:pos,gain,muted:Boolean(muted)})
      ok=true
    }
    return ok
  }
  submitVoipPcm(seatId,pcm){
    const f32=pcm instanceof Float32Array?pcm:new Float32Array(pcm||0)
    if(f32.length===0)return false
    const id=(seatId??0)>>>0
    let sent=false
    if(this.speakerHandle&&typeof this.wasm?.pe_speaker_voip_submit==='function'){
      try{
        sent=callSpeakerF32(this.wasm,f32,(p,n)=>this.wasm.pe_speaker_voip_submit(this.speakerHandle,id,p,n))
      }catch(e){this.error(e?.message??e)}
    }
    if(this.worker){
      const copy=f32.slice()
      this.worker.postMessage({op:'voipSubmit',seatId:id,pcm:copy},[copy.buffer])
      sent=true
    }
    if(sent)this.voipSubmittedFrames++
    return sent
  }
  receiveVoipPacket(rawBytes){
    if(!this.voip)this.enableVoip()
    return this.voip?.receiveVoipPacket(rawBytes)??false
  }
  setVoipListenerPose(pos,forward,up){this.voip?.setListenerPose(pos,forward,up)}
  setVoipSeatSpatial(seatId,opts={}){
    let synced=false
    if(this.voip){
      const prev=this.voip.onRemoteSeatSpatial
      this.voip.onRemoteSeatSpatial=null
      try{this.voip.setRemoteSeatSpatial(seatId,opts)}
      finally{this.voip.onRemoteSeatSpatial=prev}
    }
    synced=this.#syncWasmVoipSeat(seatId,opts)
    return synced
  }
  // Transport only the sound fields of the committed frame. Never serialize
  // the complete gameplay/UI tree to the device thread.
  state(tick,play,events,jump,acoustics){
    const {camera,soundFrame,tension,soundCursors}=play||{}
    this.worker?.postMessage({op:'state',tick,state:{camera,soundFrame,tension,soundCursors},events,jump,acoustics})
  }
  update(tick,state){this.state(tick,state)}
  suspend(){
    this.suspended=true
    this.worker?.postMessage({op:'suspend'})
    this.ctx?.suspend().catch(e=>this.error(e.message))
  }
  disconnect(){
    this.connection++
    if(this.node){
      this.worker?.postMessage({disconnect:true})
      this.node.port.postMessage({close:true})
      this.node.disconnect()
      this.node=null
    }
  }
  stop(){
    this.voip?.stop()
    this.voip=null
    this.disconnect()
    this.worker?.terminate()
    this.worker=null
    this.loaded()
  }
  inspect(){
    if(!this.waiting&&this.worker){this.waiting=true;this.worker?.postMessage({inspect:true})}
    return {...this.report,state:this.ctx?.state||(this.unavailable?'unavailable':'locked'),
      time:this.ctx?.currentTime,physicalOutput:'unmeasured',spatialMode:this.spatialMode,
      voip:this.voip?{...this.voip.telemetry,submittedFrames:this.voipSubmittedFrames}:null,
      errors:[...this.errors,...(this.report.errors||[])]}
  }
}

// The acoustic probe must run beside the simulation because it reads colliders.
export class Occlusion {
  constructor(SoundProbe,config){
    this.probe=SoundProbe.open(config)
    this.voices=0
  }
  measure(game,eye,events,clock){
    if(!this.probe||!eye)return
    try{
      const reply=JSON.parse(this.probe.measureEvents(game,JSON.stringify({eye,events,clock})))
      this.voices=reply.voices
      for(const [index,voice] of reply.labels)events[index].voice=voice
      return reply.rows
    }catch(e){this.error=String(e?.message||e);this.free()}
  }
  jump(){this.probe?.jump()}
  free(){this.probe?.free();this.probe=null}
}
