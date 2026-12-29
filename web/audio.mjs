// Browser output adapter. The exported player owns the score, sound graph,
// clocks, asset policy, captions, voice priorities, effects and stereo mix.
import {playerBindings} from './input.mjs'
import {BrowserSpatialVoip} from './webrtc_voip.mjs'
export {BrowserSpatialVoip}
export const audioConfig=(base,overlay,effects)=>({base,overlay,effects})
export const words=(caption,lang='')=>playerBindings().SoundPlayer.words(JSON.stringify(caption??''),lang)

export class Mixer {
  constructor(config,prefs,build,caption,module,budgets) {
    this.prefs=prefs
    this.caption=caption
    this.errors=[]
    this.report={}
    this.connection=0
    this.spatialMode='legacy'
    this.voip=null
    this.graphLoad=new Promise(done=>{this.loaded=done})
    if(!module){this.failed("Compiled sound player unavailable");return}
    try {
      const worker=this.worker=new Worker(new URL('./audio-graphs.mjs',import.meta.url),{type:'module',name:'PsychoEngine sound'})
      worker.onmessage=({data})=>{
        if(data.error)this.error(data.error)
        if(data.failure){this.failed(data.failure);return}
        if(data.captions)for(const [line,ms] of data.captions)
          this.caption?.(words(line,this.prefs.locale||document.documentElement.lang||navigator.language),ms)
        if(data.report){this.report=data.report;this.waiting=false}
        if(data.ready){this.occlusion=data.probe;this.loaded()}
      }
      worker.onerror=e=>this.failed(e.message)
      worker.onmessageerror=()=>this.failed('Audio transport error')
      worker.postMessage({module,build,options:{...config,budgets,prefs,rate:48000}})
    } catch(e) {this.failed(e.message)}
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
    this.worker?.postMessage({op:'spatialMode',mode:this.spatialMode})
  }
  enableVoip(options={}){
    if(this.voip)return this.voip
    this.voip=new BrowserSpatialVoip({
      audioContext:this.ctx??null,
      onError:e=>this.error(e?.message??e),
      ...options
    })
    return this.voip
  }
  receiveVoipPacket(rawBytes){
    if(!this.voip)this.enableVoip()
    return this.voip?.receiveVoipPacket(rawBytes)??false
  }
  setVoipListenerPose(pos,forward,up){this.voip?.setListenerPose(pos,forward,up)}
  setVoipSeatSpatial(seatId,opts){this.voip?.setRemoteSeatSpatial(seatId,opts)}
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
      voip:this.voip?.telemetry??null,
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
