// One consumer for a peer's committed event cursor. Recovering a baseline,
// repainting the view and correcting a prediction cannot trigger a second
// presentation. Transient sounds that are too old follow the mixer's policy.
import {Mixer,audioConfig,words} from './audio.mjs'
import {NetEvents} from './player.js'

const prefs=()=>({sound:true,volume:.76,ambient:.78,music:.55,effects:.94,ui:.7,dialogue:1,captions:true})

export function openAudio(){
  // Run inside the join gesture, before fetching the simulation or graphics.
  try{
    const context=new AudioContext({sampleRate:48000,latencyHint:'interactive'})
    context.resume().catch(()=>{})
    return context
  }catch{return null}
}
export class NetworkEffects{
  #policy
  #target
  #call(op,value=null){return JSON.parse(this.#policy.command(op,JSON.stringify(value)))}
  constructor(peer,manifest,description,context,target=document){
    this.#target=target
    const bindings=manifest.effects||{}
    this.#policy=new NetEvents(JSON.stringify(bindings))
    this.settings=prefs()
    const cfg=audioConfig(description.audio,manifest.presentation?.audio,bindings)
    this.mixer=new Mixer(cfg,this.settings,manifest.build,
      (text,ms)=>this.caption(text,ms),peer.module,description.budgets)
    if(context)this.mixer.install(context)
    else this.settings.sound=false
    this.prepared=this.mixer.preload().catch(error=>this.mixer.error(error.message))
    this.mixer.scene('playing',peer.tick)
    // Occlusion under graphMix.spatial, measured against the peer's game.
    // Sound plays without it if this cannot start.
    this.mixer.graphLoad?.then(async()=>{
      const config=this.mixer.occlusion
      if(!config||this.closed)return
      const [{SoundProbe},{Occlusion}]=await Promise.all([import('./player.js'),import('./audio.mjs')])
      if(!this.closed)this.occlusion=new Occlusion(SoundProbe,config)
    }).catch(()=>{})
  }
  caption(text,ms){
    this.#call('caption',{text:words(text||'',document.documentElement.lang),ms,now:performance.now()})
  }
  get text(){return this.#call('text',performance.now())}
  get recent(){return this.#call('recent')}
  setSound(enable){
    this.settings.sound=!!enable
    this.mixer.settings()
    if(enable)this.mixer.unlock()
  }
  consume(peer){
    const first=this.#call('begin',peer.events.length)
    const play=peer.confirmedHUD?.play||{}
    const {batch,plan}=this.#call('consume',{tick:peer.tick,rows:peer.events.slice(first)})
    for(const [i,event] of batch.entries()){
      const {label,duration,recovered}=plan[i]
      if(label!==undefined)this.caption(label,duration)
      // A listener receives a copy and cannot modify subsequent mixer input.
      this.#target.dispatchEvent(new CustomEvent('network-event',{detail:structuredClone({...event,recovered})}))
    }
    // Colliders come from the predicted game, time from the confirmed tick,
    // since a prediction can rewind. Measuring names each positional voice.
    const measured=this.occlusion&&peer.game?this.occlusion.measure(peer.game,play.camera?.eye,batch,peer.tick):null
    this.mixer.state(peer.tick,play,batch,false,measured)
  }
  report(){
    return {...this.#call('report'),
      caption:this.text,audio:this.mixer.inspect(),
      occlusion:this.occlusion?{voices:this.occlusion.voices,error:this.occlusion.error??null}:null}
  }
  close(){
    this.closed=true
    this.#policy.free()
    this.occlusion?.free()
    this.mixer.stop()
    this.mixer.ctx?.close().catch(()=>{})
  }
}
