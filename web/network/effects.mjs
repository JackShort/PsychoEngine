// One consumer for a peer's committed event cursor. Recovering a baseline,
// repainting the view and correcting a prediction cannot trigger a second
// presentation. Transient sounds that are too old follow the mixer's policy.
import {Mixer,audioConfig} from './audio.mjs'

const prefs=()=>({sound:true,volume:.76,ambient:.78,music:.55,effects:.94,ui:.7,dialogue:1,captions:true})

export function openAudio(){
  // Run inside the join gesture, before fetching the simulation or graphics.
  try{
    const context=new AudioContext({latencyHint:'interactive'})
    context.resume().catch(()=>{})
    return context
  }catch{return null}
}
export class NetworkEffects{
  #cursor=0
  #seen=new Set()
  #bindings
  #target
  #caption=''
  #until=0
  #last=[]
  #delivered=0
  #duplicates=0
  #labels=0
  #kinds=new Map()
  #dropped=0
  #late=0
  #recent=[]
  constructor(peer,manifest,description,context,target=document){
    this.#target=target
    this.#bindings=manifest.effects||{}
    this.settings=prefs()
    const cfg=audioConfig(description.audio,manifest.presentation?.audio)||{}
    const events={...cfg.events}
    for(const [name,result] of Object.entries(this.#bindings)){
      if(result.cue)events[name]={...events[name],cue:result.cue}
    }
    this.mixer=new Mixer({...cfg,events},this.settings,manifest.build,
      (text,ms)=>this.caption(text,ms),undefined,description.plugins)
    if(context)this.mixer.install(context)
    else this.settings.sound=false
    this.prepared=this.mixer.preload().catch(error=>this.mixer.error(error.message))
    this.mixer.scene('playing',peer.tick)
  }
  caption(text,ms=1800){
    this.#caption=String(text||'').slice(0,240)
    this.#until=performance.now()+ms
  }
  get text(){return performance.now()<this.#until?this.#caption:''}
  get recent(){return this.#recent}
  setSound(enable){
    this.settings.sound=!!enable
    this.mixer.settings()
    if(enable)this.mixer.unlock()
  }
  consume(peer){
    if(this.#cursor>peer.events.length)throw Error('The host replaced the committed event log.')
    this.mixer.update(peer.tick,peer.confirmedHUD?.play||{})
    const batch=[]
    this.#recent=[]
    while(this.#cursor<peer.events.length){
      const row=peer.events[this.#cursor++]
      if(this.#seen.has(row.id)){this.#duplicates++;continue}
      this.#seen.add(row.id)
      if(this.#seen.size>8192)this.#seen.delete(this.#seen.values().next().value)
      this.#delivered++
      const event={...row.event,id:row.id}
      const {kind,tick}=event
      this.#kinds.set(kind,(this.#kinds.get(kind)||0)+1)
      const summary={id:row.id,kind,tick,recovered:!!row.recovered}
      this.#last.push(summary)
      if(this.#last.length>96)this.#last.shift()
      if(this.#recent.length<32)this.#recent.push(summary)
      else this.#dropped++
      const binding=Object.hasOwn(this.#bindings,kind)?this.#bindings[kind]:null
      if(binding?.label){
        if(peer.tick-tick<=12){
          this.caption(binding.label,binding.durationMs)
          this.#labels++
        }else this.#late++
      }
      // Give local integrations a copy. Listeners cannot change game state
      // or the event the mixer subsequently receives.
      this.#target.dispatchEvent(new CustomEvent('network-event',{detail:structuredClone({...event,recovered:summary.recovered})}))
      batch.push(event)
    }
    if(batch.length)this.mixer.events(batch,peer.tick)
  }
  report(){
    return {cursor:this.#cursor,delivered:this.#delivered,duplicates:this.#duplicates,labels:this.#labels,
      lateLabels:this.#late,summaryOverflow:this.#dropped,byKind:Object.fromEntries(this.#kinds),recent:this.#last.slice(),
      caption:this.text,audio:this.mixer.inspect()}
  }
  close(){
    this.mixer.stop()
    this.mixer.ctx?.close().catch(()=>{})
  }
}
