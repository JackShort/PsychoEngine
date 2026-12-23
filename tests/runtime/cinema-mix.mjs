// Same sound graph and local samples as play. The mixer schedules every voice
// before OfflineAudioContext starts, so instantaneous active-voice counts and
// compression look-ahead from the interactive graph would be inappropriate.
import {Mixer,scoreStep,scores,textures,spatial} from './audio.mjs'

const rate=48000
// Room to schedule ahead, trimmed from the output. As whole blocks of 256 samples it
// keeps voices that move on the steps they have in audio.render.
const guard=512
const when=sample=>(sample+guard)/rate
const clamp=(v,min,max)=>Math.min(max,Math.max(min,v))
const option=v=>typeof v==='string'?{preset:v}:v||{}
function find(keys,sample){
  let low=0,high=keys.length
  while(low<high){
    const i=(low+high)>>1
    if(keys[i].sample<=sample)low=i+1
    else high=i
  }
  return Math.max(0,low-1)
}

// `progress(done,total)` hears how far the render has got, twice a second.
export async function soundtrack({samples,offset,events,listeners,audio,stem,acoustics,rooms},base,build,send,plugins,progress){
  if(!Number.isSafeInteger(samples)||!Number.isSafeInteger(offset)||offset<0||samples<1||
     offset+samples>rate*600||!listeners?.length)throw Error('invalid PCM range or listener')
  const options={...base,...audio,cues:{...base?.cues,...audio?.cues}}
  if(base?.graphs||audio?.graphs)options.graphs={...base?.graphs,...audio?.graphs}
  const config={sound:true,volume:1,ambient:1,music:1,dialogue:1,effects:1,ui:1}
  const ctx=new OfflineAudioContext(2,guard+offset+samples,rate)
  const m=new Mixer(options,config,build,undefined,undefined,plugins)
  m.install(ctx)
  await m.preload()
  if(m.errors.length)throw Error('missing audio: '+m.errors.join(', '))
  const music=option(options.music)
  if(music.preset&&!music.file&&!Object.hasOwn(scores,music.preset))throw Error('unknown score '+music.preset)
  for(const bed of m.ambient)if(bed.preset&&!bed.file&&!Object.hasOwn(textures,bed.preset))throw Error('unknown ambient '+bed.preset)
  m.master.disconnect()
  m.master.connect(ctx.destination)
  m.master.gain.cancelScheduledValues(0)
  m.master.gain.setValueAtTime(1,0)
  for(const node of [...Object.values(m.bus),...Object.values(m.placed)])node.gain.cancelScheduledValues(0)
  m.startLoops(guard/rate)
  let tension=listeners[0].tension||0,swelling=false
  for(const key of listeners){
    const time=when(key.sample)
    m.graphs?.listener(key,time)
    const set=(node,gain)=>{
      if(key.cut||key.sample===0)node.gain.setValueAtTime(gain,time)
      else node.gain.linearRampToValueAtTime(gain,time)
    }
    set(m.master,key.gains?.master??.82)
    for(const [name,node] of Object.entries(m.bus)){
      const gain=stem&&stem!==name?0:key.gains?.[name]??1
      set(node,gain)
      // 3D voices from the stream take the same bus level.
      set(m.placed[name],gain)
    }
    // Beds follow the game as they do in play, also across a cut. The first
    // key has no past to swell from, so they start at its level.
    const next=key.tension||0
    for(const {v,level,rise} of m.beds){
      const to=level*(1+rise*next)
      if(next!==tension)v.out.gain.setTargetAtTime(to,time,.31)
      else if(!swelling)set(v.out,to)
    }
    swelling||=next!==tension
    tension=next
  }
  // Where the zones tied to an entity stand. The listener's own send into
  // them came with its keys.
  if(m.graphs?.stream?.wide)for(const row of rooms||[]){
    if(!Number.isSafeInteger(row.sample)||row.sample<0)throw Error('invalid rooms row')
    if(row.sample<offset+samples)m.graphs.stream.queue({sample:row.sample+guard,rooms:row.rooms})
  }
  let beats=0
  if(m.score){
    for(let beat=0;;beat++){
      const sample=Math.round(beat*m.step*rate)
      if(sample>=offset+samples)break
      const tension=listeners[find(listeners,sample)].tension||0
      const layers=scoreStep(m.score,beat,tension,clamp(music.transpose||0,-24,24))
      if(!layers.length)continue
      m.active.clear()
      const voice=m.voice(m.score,'music',clamp(music.gain??1,0,2),{score:true})
      for(const layer of layers)m.layer(voice,layer,when(sample))
      beats++
    }
  }
  const seen=new Set()
  let maxDrift=0
  for(const event of events){
    if(seen.has(event.id))throw Error('duplicate audio event '+event.id)
    seen.add(event.id)
    if(event.sample<0||event.sample>=offset+samples)throw Error('cue out of bounds '+event.id)
    const i=find(listeners,event.sample)
    m.camera=listeners[i]
    m.active.clear()
    const n=m.scheduled
    // Movement updates an existing stream voice, just like live playback.
    // It has no cue and must not count as a new scheduled voice.
    if(event.parameter!=null||event.stop!=null||event.move!=null){
      m.graphs?.play(null,event,when(event.sample),event.sourceElapsed)
      continue
    }
    if(event.cursor){
      if(!(event.untilSample>event.sample&&event.untilSample<=offset+samples))throw Error('invalid cursor interval '+event.id)
      m.cursorVoice(event.cursor,when(event.sample),when(event.untilSample),event.rates)
    }else if(event.sourceElapsed!=null){
      // Rejoin a live graph at the verified sample position across a cut.
      m.graphs.play(event.cue,event,when(event.sample),event.sourceElapsed)
    }else m.play(event.cue,event,when(event.sample))
    if(m.scheduled!==n+1)throw Error('unresolved cue '+event.cue+' at sample '+event.sample)
    const item=m.history.at(-1)
    const drift=Math.abs(Math.round(item.time*rate)-guard-event.sample-(item.offsetSamples||0))
    maxDrift=Math.max(maxDrift,drift)
    if(drift>1)throw Error('cue drift '+event.id)
    for(const voice of m.active){
      if(!voice.pan)continue
      // Keep a source fixed in world space while a tracking shot passes it.
      const duration=item.duration??(item.file?m.files.get(item.file).duration/item.pitch:3)
      const until=event.sample+duration*rate
      for(let j=i+1;j<listeners.length&&listeners[j].sample<until;j++){
        const key=listeners[j],t=when(key.sample)
        const p=spatial(voice.at,key,voice.range)
        const adjust=(param,value)=>key.cut?param.setValueAtTime(value,t):param.setTargetAtTime(value,t,.024)
        adjust(voice.out.gain,voice.level*p.gain)
        adjust(voice.pan.pan,p.pan)
        adjust(voice.filter.frequency,Math.min(p.hz,rate*.48))
      }
    }
  }
  // Occlusion the film clock measured from the take. Each event's `voice`
  // named its stream voice, and a row queued after the start it belongs to
  // reaches that voice even at the same sample.
  if(acoustics?.length){
    const stream=m.graphs?.stream
    if(!stream?.wide)throw Error('acoustics require a graphMix.spatial stream')
    for(const {voice,sample,obstruction} of acoustics){
      if(typeof voice!=='string'||!Number.isSafeInteger(sample)||sample<0||sample>=offset+samples||obstruction?.length!==4)
        throw Error('invalid acoustics row '+voice)
      stream.queue({sample:sample+guard,voice,obstruction})
    }
  }
  await m.graphs?.stream?.bake(ctx)
  if(m.errors.length)throw Error('stream mix: '+m.errors.join(', '))
  const watch=progress&&setInterval(()=>progress(Math.round(ctx.currentTime*rate),guard+offset+samples),500)
  const rendered=await ctx.startRendering().finally(()=>clearInterval(watch))
  const l=rendered.getChannelData(0),r=rendered.getChannelData(1)
  let peak=0,clipped=0,sumSquares=0
  for(let chunk=0;chunk<samples;chunk+=65536){
    const count=Math.min(65536,samples-chunk)
    const interleaved=new Float32Array(2*count)
    for(let i=0;i<count;i++){
      const j=guard+offset+chunk+i
      interleaved[i*2]=l[j];interleaved[i*2+1]=r[j]
      peak=Math.max(peak,Math.abs(l[j]),Math.abs(r[j]))
      clipped+=Number(Math.abs(l[j])>1)+Number(Math.abs(r[j])>1)
      sumSquares+=l[j]*l[j]+r[j]*r[j]
    }
    if(!Number.isFinite(peak))throw Error('nonfinite PCM output')
    await send(interleaved)
  }
  return {rate,samples,offset,channels:2,layout:'L R',bits:16,peak,clipped,rms:Math.sqrt(sumSquares/(samples*2)),
    beats,voices:m.scheduled,continuous:m.graphs?.stream?.status,maxDriftSamples:maxDrift,files:[...m.files.keys()],stem:stem||'mix',
    ...(acoustics&&{acoustics:acoustics.length})}
}
