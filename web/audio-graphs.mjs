// Live playback compiles the graph bank once, off the UI and simulation
// threads. During offline film mixing the worker already owns the Wasm module.
// Each PCM source has the same samples, sample rate and digest in both modes.
// `reach` is `world::audio::REACH`.
const RATE=48000, perTick=800, reach=1e7, workerName='engine-procedural-audio'
const clamp=(v,lo,hi)=>Math.max(lo,Math.min(hi,v))
const errorText=e=>String(e?.message||e)
const has=(v,k)=>!!v&&Object.hasOwn(v,k)
const validEvent=v=>Number.isSafeInteger(v)&&v>=0
const inRange=(x,a,b)=>x==null||Number.isFinite(x)&&x>=a&&x<=b
function validTrigger(e,buses){
  return (e.offsetSamples==null||validEvent(e.offsetSamples)&&e.offsetSamples<perTick)&&
    (e.at==null||Array.isArray(e.at)&&e.at.length===3&&e.at.every(v=>Number.isFinite(v)&&Math.abs(v)<=reach))&&
    (e.bus==null||typeof e.bus==='string'&&has(buses,e.bus))&&
    (e.id==null||typeof e.id==='string'&&e.id.length>0&&new TextEncoder().encode(e.id).length<=128&&
       !/[\x00-\x1f\x7f-\x9f]/.test(e.id))&&
    (e.velocity==null||Array.isArray(e.velocity)&&e.velocity.length===3&&e.velocity.every(v=>Number.isFinite(v)&&Math.abs(v)<=1000))&&
    inRange(e.gain,0,3)&&inRange(e.pitch,.22,4)&&inRange(e.range,.1,10000)&&
    (e.priority==null||validEvent(e.priority)&&e.priority<=5)
}

// Resolve only identities requested by the validated Rust plans, including
// any expanded DSP nodes. The same PCM16 bytes feed both execution paths.
export const sampleLibraryVersion=1
async function bindFiles(bank,plan,build,linked,samples,progress){
  const files=[]
  if(samples!=null){
    if(!(samples instanceof Map))throw Error('Expected a sample map')
    for(const [id,bytes] of samples){
      if(!has(plan.samples?.files,id)||!(bytes instanceof Uint8Array)||!bytes.byteLength)
        throw Error('Invalid graph sample '+id)
    }
  }
  if(!plan.samples)return files
  const {sealedSample}=await import('./audio.mjs')
  const res=await fetch(new URL('manifest.json',import.meta.url),{mode:'same-origin',redirect:'error'})
  const manifest=await res.json()
  if(!res.ok||manifest.build!==build||manifest.schema!==1)throw Error('Graph sample manifest mismatch')
  // The codec is known only after the file is read. Bound I/O by the
  // project's combined allowances, then let the Wasm bank debit PCM and
  // streams independently as it validates each file (including IRs).
  const limits=plan.samples.limits
  let remaining=limits.bytes+limits.streamBytes
  const largest=Math.max(Math.min(limits.bytes,limits.fileBytes),Math.min(limits.streamBytes,limits.streamFileBytes))
  const graphs=Object.values(JSON.parse(linked).graphs)
  const streaming=new Set(graphs.filter(g=>g.continuous).flatMap(g=>
    g.nodes.filter(n=>n.type==='sample').map(n=>n.file)))
  for(const id of Object.keys(plan.samples.files)){
    const source=samples?.get(id)
    const limit=Math.min(remaining,largest)
    const size=source?.byteLength??manifest.files?.['audio/'+id+'.wav']?.bytes
    if(size>limit)throw Error(`Graph sample budget exceeded: ${id} is ${size} bytes, limit ${limit} (raise the audio limits in game.budgets.assets)`)
    // Keep one owned transferable buffer per stream, even for shared views.
    const bytes=source?new Uint8Array(source):new Uint8Array(await sealedSample(manifest,id,limit))
    remaining-=bytes.byteLength
    bank.bindSample(id,bytes)
    if(streaming.has(id))files.push({id,bytes})
    progress?.()
  }
  plan.samples=JSON.parse(bank.inspect()).samples
  return files
}

async function synthesize(config,module,libraries,build,samples,budgets,progress){
  const player=await import('./player.js')
  if(module)player.initSync({module})
  if(!player.SoundBank)throw Error('This player build does not include the sound graph runtime')
  const raw=JSON.stringify(config)
  const linked=libraries&&Object.keys(libraries).length?player.SoundBank.link(raw,JSON.stringify(libraries)):raw
  const bank=new player.SoundBank(linked)
  try{
    if(budgets)bank.limitSamples(JSON.stringify(budgets))
    const plan=JSON.parse(bank.inspect()),sources=[]
    if(plan.rate!==RATE||plan.samplesPerTick!==perTick)throw Error('Incompatible audio clock')
    const files=await bindFiles(bank,plan,build,linked,samples,progress)
    for(const graph of plan.graphs){
      if(graph.continuous)continue
      const pcm=bank.clip(graph.id)
      const clip=JSON.parse(bank.clipInfo(graph.id))
      if(pcm.length!==clip.frames*2||graph.frames!==clip.frames)throw Error('Incomplete graph '+graph.id)
      sources.push({id:graph.id,pcm,clip})
    }
    const impulse=plan.impulseBytes?bank.impulse():null
    if((impulse?.byteLength||0)!==(plan.impulseBytes||0))throw Error('Incomplete room response')
    return {plan,sources,impulse,linked,files}
  }finally{bank.free()}
}

if(typeof WorkerGlobalScope!=='undefined'&&self instanceof WorkerGlobalScope&&self.name===workerName){
  self.addEventListener('message',async event=>{
    const {module,config,libraries,build,samples,budgets}=event.data
    try{
      const result=await synthesize(config,module,libraries,build,samples,budgets,()=>self.postMessage({progress:true}))
      const buffers=result.sources.map(v=>v.pcm.buffer)
      for(const file of result.files)buffers.push(file.bytes.buffer)
      if(result.impulse)buffers.push(result.impulse.buffer)
      self.postMessage(result,buffers)
    }catch(e){self.postMessage({error:errorText(e)})}
  },{once:true})
}

function load(config,module,libraries,build,samples,budgets){
  if(!module||!globalThis.Worker)return synthesize(config,module,libraries,build,samples,budgets)
  return new Promise((resolve,reject)=>{
    const worker=new Worker(new URL('./audio-graphs.mjs',import.meta.url),{type:'module',name:workerName})
    // Bounds a stall, not the whole bank: each finished file restarts it.
    let timer
    const watch=()=>{clearTimeout(timer);timer=setTimeout(()=>finish(null,'sound graph worker timeout'),20000)}
    watch()
    function finish(data,error){
      clearTimeout(timer)
      worker.terminate()
      if(error)reject(Error(error))
      else resolve(data)
    }
    worker.onmessage=({data})=>data.progress?watch():finish(data,data.error)
    worker.onerror=e=>{e.preventDefault();finish(null,e.message||'sound graph worker failed')}
    worker.onmessageerror=()=>finish(null,'sound graph transfer failed')
    try{worker.postMessage({config,module,libraries,build,samples,budgets})}catch(e){finish(null,errorText(e))}
  })
}

// Live occlusion under graphMix.spatial. It runs beside the game, in the
// simulation worker: `SoundProbe` is the player export and `config` the
// linked sound config of the mixer (`Mixer.occlusion`). It reads the game's
// colliders and never changes the game, so replays and digests are unaffected.
// It also reports where the zones tied to an entity stand.
// A network peer runs it on the page against its predicted game.
export class Occlusion{
  constructor(SoundProbe,config){
    this.probe=SoundProbe?.open(config)??null
    this.voices=0
    // Game events that play.audio.events maps to a cue, spaced as the mixer
    // spaces them, so a mapping with `at` is measured too.
    try{this.mapped=JSON.parse(config).events||{}}catch{this.mapped={}}
    this.lastCue=new Map()
  }
  // Name each positional sound in this batch of game events (`event.voice`,
  // which the mixer passes on to the stream), so a sound that restarts is
  // told apart from its own release. Then measure the voices still playing from the listener's eye. `clock` is the tick the
  // events are timed by, the game's own tick when omitted. Returns the rows
  // for `Mixer.events`, or nothing when occlusion is off.
  measure(game,eye,events,clock){
    if(!this.probe||eye?.length!==3||!eye.every(Number.isFinite))return
    const sounds=[]
    for(const e of events){
      const mapping=e.kind!=='audio'&&Object.hasOwn(this.mapped,e.kind)?this.mapped[e.kind]:null
      if(e.kind!=='audio'&&!mapping)continue
      let packet
      if(mapping){
        if(typeof mapping!=='object')continue
        if(Number.isFinite(mapping.minTicks)){
          const last=this.lastCue.get(e.kind)
          if(e.tick>=last&&e.tick-last<mapping.minTicks)continue
          this.lastCue.set(e.kind,e.tick)
        }
        const {minTicks,...rest}=mapping
        packet=rest
      }else try{packet=typeof e.detail==='string'?JSON.parse(e.detail):e.detail}catch{continue}
      if(!packet||typeof packet!=='object'||packet.cursor)continue
      if(packet.cue&&packet.at)e.voice='v'+(this.voices++)
      sounds.push({tick:e.tick,voice:e.voice,packet})
    }
    try{return JSON.parse(this.probe.measure(game,eye[0],eye[1],eye[2],JSON.stringify(sounds),clock))}
    catch(e){
      // Sound goes on without occlusion.
      this.error=errorText(e)
      this.free()
    }
  }
  // The game went to another time, and the next batch holds every event of
  // this run so far. See `Mixer.jump`.
  jump(){
    this.lastCue.clear()
    this.probe?.jump()
  }
  free(){
    this.probe?.free()
    this.probe=null
  }
}

function readMeter(probe){
  const data=new Float32Array(probe.fftSize)
  probe.getFloatTimeDomainData(data)
  let peak=0,squares=0,clipped=0
  for(const x of data){
    peak=Math.max(peak,Math.abs(x))
    squares+=x*x
    if(Math.abs(x)>1)clipped++
  }
  return {peak,rms:Math.sqrt(squares/data.length),clipped,samples:data.length}
}

// True stereo convolution. Scale impulse time, preserving area, for devices
// that run at a different rate. A film's 48 kHz response copies sample for sample.
function roomSend(m,ctx,impulse){
  const scale=ctx.sampleRate/RATE
  const length=Math.ceil(impulse.length/4*scale)
  const ir=ctx.createBuffer(4,length,ctx.sampleRate)
  for(let c=0;c<4;c++){
    const dst=ir.getChannelData(c)
    for(let i=0;i<impulse.length/4;i++){
      const x=i*scale,k=Math.floor(x),u=x-k
      const value=impulse[4*i+c]
      dst[k]+=value*(1-u)
      if(k+1<length)dst[k+1]+=value*u
    }
  }
  const room=ctx.createConvolver()
  room.normalize=false
  room.buffer=ir
  const music=ctx.createGain(),send=ctx.createGain()
  music.gain.value=.7
  send.gain.value=0
  m.bus.effects.connect(send)
  m.duck.connect(music).connect(send)
  send.connect(room).connect(m.master)
  return send.gain
}

const lanes=['music','ambient','effects','dialogue','ui']
const valid=obstruction=>obstruction?.length===4
class Continuous{
  constructor(m,bank,module){
    this.m=m
    this.module=module
    this.config=bank.linked
    this.files=bank.files
    this.live=new Set(bank.plan.graphs.filter(v=>v.continuous).map(v=>v.id))
    // Under graphMix.spatial the stream also plays positional clips, and
    // returns its 3D voices and zone reverb on five more lanes that must
    // bypass the page's own room send. It reuses the clips baked here.
    this.wide=!!bank.plan.graphMix.spatial
    this.clips=this.wide?bank.sources.map(v=>({id:v.id,pcm:v.pcm.slice()})):[]
    this.pending=[]
    this.status={ready:false}
  }
  bind(ctx,offline){
    this.offline=offline
    // A live listener submitted at currentTime would reach the worklet
    // after that sample has often passed. Leave at least 12 ms or two
    // device quanta. Keep explicit future timestamps and film time exact.
    this.listenerLead=offline?0:Math.ceil(Math.max(.012,256/ctx.sampleRate)*RATE)
    if(offline)return
    this.load=(async()=>{
      if(!this.module||!ctx.audioWorklet)throw Error('Continuous sound requires the player module and AudioWorklet on a secure origin')
      await ctx.audioWorklet.addModule(new URL('./audio-worklet.mjs',import.meta.url))
      const count=this.wide?10:5
      const node=new AudioWorkletNode(ctx,'engine-sound-v1',{
        numberOfInputs:0,numberOfOutputs:count,outputChannelCount:Array(count).fill(2),
        processorOptions:{module:this.module,config:this.config,files:this.files,clips:this.clips}
      })
      node.onprocessorerror=()=>this.fail('Continuous sound processor error')
      node.port.onmessage=({data})=>{
        if(data.error)this.fail(data.error)
        else this.status={ready:true,...data,listenerLeadSamples:this.listenerLead}
      }
      lanes.forEach((name,i)=>{
        node.connect(this.m.bus[name],i)
        if(this.wide)node.connect(this.m.placed[name],i+5)
      })
      this.node=node
      if(this.paused)node.port.postMessage({paused:true})
      if(this.pending.length){
        // Keep event separation on first load, even after asynchronous
        // worklet startup. Never truncate a sustained start to a one-shot.
        const earliest=this.pending.reduce((t,e)=>Math.min(t,e.sample),Infinity)
        const shift=Math.max(0,Math.round((ctx.currentTime+.012)*RATE)-earliest)
        for(const item of this.pending)item.sample+=shift
        node.port.postMessage(this.pending)
        this.pending.length=0
      }
    })().catch(e=>this.fail(errorText(e)))
  }

  fail(error){this.status={ready:false,error};this.m.error(error)}
  pause(paused){
    this.paused=paused
    this.node?.port.postMessage({paused})
  }
  reset(){
    this.paused=false
    this.pending.length=0
    this.node?.port.postMessage({reset:true})
  }
  // Items queued together reach the worklet in one message, so it cannot
  // render between them.
  queue(...items){
    if(this.node)this.node.port.postMessage(items)
    else if(this.pending.length+items.length>(this.offline?65536:4096))this.fail('Stream queue overflow')
    else this.pending.push(...items)
  }
  listener(camera,time){
    if(!camera?.eye||!camera?.target)return
    const at=this.offline?0:Math.round(this.m.ctx.currentTime*RATE)+this.listenerLead
    const listener={eye:camera.eye,target:camera.target,roll:camera.roll??0,cut:!!camera.cut}
    if(camera.up)listener.up=camera.up
    this.heard=Math.max(at,Math.round(time*RATE))
    this.queue({sample:this.heard,listener})
  }
  submit(cue,e,time,elapsed){
    const {gain,pitch,priority,bus,at,range,instance,parameter,value,stop,velocity,spatial,move,voice}=e
    // velocity, spatial and move are read by the Rust stream under graphMix.spatial.
    const sample=Math.round(time*RATE)
    const start={sample,cue,instance,gain,pitch,priority,bus,at,range,parameter,value,stop,velocity,spatial,move,elapsed,voice}
    // What a probe measured before the start is heard from its first sample.
    if(cue!=null&&valid(e.obstruction))this.queue(start,{sample,...voice!=null?{voice}:{instance:instance??cue},obstruction:e.obstruction})
    else this.queue(start)
  }
  async bake(ctx){
    if(!this.offline||!this.pending.length)return
    if(ctx.sampleRate!==RATE)throw Error('Offline stream requires 48 kHz')
    const {SoundBank}=await import('./player.js')
    const bank=new SoundBank(this.config)
    try{
      for(const {id,bytes} of this.files)bank.bindSample(id,bytes)
      for(const {id,pcm} of this.clips)bank.bindClip(id,pcm)
      const count=this.wide?10:5,W=2*count
      // A stable sort keeps an obstruction after the start it belongs to.
      const rows=this.pending.sort((a,b)=>a.sample-b.sample)
      let j=0
      for(let start=0;start<ctx.length;start+=32768){
        const size=Math.min(ctx.length-start,32768)
        const buffers=[]
        for(let i=0;i<size;i+=4096){
          const n=Math.min(size-i,4096),first=j
          while(j<rows.length&&rows[j].sample<start+i+n)j++
          const pcm=bank.streamBuses(j===first?'':JSON.stringify(rows.slice(first,j)),n)
          if(pcm.length!==n*W)throw Error('Stream lanes do not match the sound bank')
          for(let b=0;b<count;b++){
            let buffer=buffers[b]
            if(!buffer){
              let k=2*b
              for(;k<pcm.length;k+=W)if(pcm[k]||pcm[k+1])break
              if(k>=pcm.length)continue
              buffer=buffers[b]=ctx.createBuffer(2,size,RATE)
            }
            const left=buffer.getChannelData(0),right=buffer.getChannelData(1)
            for(let f=0,k=2*b;f<n;f++,k+=W){left[i+f]=pcm[k];right[i+f]=pcm[k+1]}
          }
        }
        buffers.forEach((buffer,b)=>{
          const voice=ctx.createBufferSource()
          voice.buffer=buffer
          voice.connect(b<5?this.m.bus[lanes[b]]:this.m.placed[lanes[b-5]])
          voice.start(start/RATE)
        })
      }
      this.status={ready:true,state:JSON.parse(bank.streamInspect()),deviceRate:RATE,late:0,listenerLeadSamples:0}
    }finally{bank.free()}
  }
}

class Sources{
  constructor(mixer,bank,milliseconds,spatial,module){
    if(bank.plan.graphs.some(g=>g.continuous)||bank.plan.graphMix.spatial)this.stream=new Continuous(mixer,bank,module)
    // When each stream voice starts, to time the obstruction measured for it,
    // and whether it has a name of its own or goes by its instance.
    this.starts=new Map()
    this.m=mixer
    this.spatial=spatial
    this.plan=bank.plan
    this.policy=bank.plan.graphMix
    this.clips=new Map(bank.sources.map(v=>[v.id,v]))
    this.milliseconds=milliseconds
    this.impulse=bank.impulse
    this.linked=bank.linked
    this.scheduled=0
    this.dropped=0
    this.rebases=0
    this.drops=[]
    this.recent=[]
    this.reset()
  }
  bind(ctx){
    this.offline=typeof ctx.startRendering==='function'
    this.stream?.bind(ctx,this.offline)
    for(const v of this.clips.values()){
      if(v.buffer)continue
      const b=ctx.createBuffer(2,v.clip.frames,RATE)
      const left=b.getChannelData(0),right=b.getChannelData(1)
      for(let i=0;i<v.clip.frames;i++){left[i]=v.pcm[2*i];right[i]=v.pcm[2*i+1]}
      v.buffer=b
      v.pcm=null
    }
    if(this.impulse){
      this.roomSend=roomSend(this.m,ctx,this.impulse)
      this.impulse=null
    }
    if(!this.offline){
      this.meters=new Map()
      for(const [name,node]of Object.entries({...this.m.bus,master:this.m.master})){
        const meter=ctx.createAnalyser()
        meter.fftSize=1024
        node.connect(meter)
        this.m.placed[name]?.connect(meter)
        this.meters.set(name,meter)
      }
    }
  }
  listener(camera,time){
    this.stream?.listener(camera,time)
    if(!this.roomSend)return
    // Zones tied to an entity are measured beside the game, or by the film clock.
    const room=this.offline?camera?.room:this.room
    let send=room?.send??0,id=room?.zone??null
    if(camera?.eye?.length===3){
      for(const z of this.policy.zones){
        if(z.entity)continue
        const d=Math.hypot(...z.center.map((x,i)=>Math.max(0,Math.abs(x-camera.eye[i])-z.halfExtents[i])))
        const level=d===0?z.send:d>=z.fade?0:z.send*(1-d/z.fade)
        if(level>send){id=z.id;send=level}
      }
    }
    if(this.offline){
      if(camera.sample===0||camera.cut)this.roomSend.setValueAtTime(send,time)
      else this.roomSend.linearRampToValueAtTime(send,time)
    }else if(camera?.cut||this.lastSend!==send){
      if(camera?.cut)this.roomSend.setValueAtTime(send,time)
      else this.roomSend.setTargetAtTime(send,time,.035)
    }
    this.lastSend=send
    this.zone=id
  }
  pause(paused){
    this.stream?.pause(paused)
    this.anchor=null
    this.batchTick=null
  }
  reset(){
    this.stream?.reset()
    this.starts.clear()
    this.anchor=null
    this.batchTick=null
    this.ids=new Set()
  }
  late(cue,tick){
    if(has(this.plan.bindings,cue))this.drop(cue,'late',tick,false)
  }
  drop(cue,reason,tick,count=true,by){
    this.dropped++
    if(count)this.m.dropped++
    if(this.drops.length>=32)this.drops.shift()
    this.drops.push({cue,tick,reason,by})
  }
  // One epoch pins the simulation lattice to the device clock. Commands
  // from one simulation batch retain their original sub-frame separation.
  batch(events,tick,now){
    if(!this.m.ctx||this.offline||!validEvent(tick)||!events.length)return
    let oldest=tick
    for(const e of events)if(validEvent(e.tick)&&e.tick>=tick-12)oldest=Math.min(oldest,e.tick)
    const jitter=this.anchor?this.anchor.time+(tick-this.anchor.tick)/60-now:0
    const span=(tick-oldest)/60
    if(!this.anchor||jitter<span+.003||jitter>Math.max(.128,span+.06)){
      // Keep even a catch-up batch on one clock. Clamping each cue to
      // "now" separately would collapse the gaps between earlier ticks.
      this.anchor={tick,time:now+Math.max(.042,span+.009)}
      this.rebases++
    }
    this.batchTick=tick
  }
  time(event,now,when){
    let t=when
    if(!this.offline&&validEvent(event.clockTick)&&validEvent(event.tick)){
      if(this.batchTick!==event.clockTick)this.batch([event],event.clockTick,now)
      t=this.anchor.time+(event.tick-this.anchor.tick)/60
    }
    const shifted=t+(event.offsetSamples||0)/RATE
    return Math.round(Math.max(now+.002,shifted)*RATE)/RATE
  }
  busGain(bus){return this.policy.gains.master*this.policy.gains[bus]}
  reserve(priority,t,cue){
    if(this.offline)return true
    const active=[...this.m.active].filter(v=>v.graph&&!v.ending&&v.until>t)
    if(active.length<this.policy.voices)return true
    const victim=active.filter(v=>v.priority<priority).sort((a,b)=>a.priority-b.priority||a.order-b.order)[0]
    if(!victim)return false
    victim.until=t
    this.m.release(victim,t)
    this.drop(victim.name,'stolen',this.m.tick,true,cue)
    return true
  }

  // `elapsed` source samples of a continuous sound or parameter change have
  // already passed. Only `rejoin` starts one part way through.
  play(cue,event,when,elapsed){
    const m=this.m,bindings=this.plan.bindings
    const tick=event.tick??m.tick
    if(cue==null){
      if(this.stream)this.stream.submit(null,event,this.time(event,m.ctx.currentTime,when),elapsed)
      return
    }
    if(!has(bindings,cue))return this.drop(cue,'unknownGraph',tick)
    if(!validTrigger(event,m.bus))return this.drop(cue,'invalidEvent',tick)
    const key=event.id
    if(key!=null){
      if(this.ids.has(key))return this.drop(cue,'duplicate',tick)
      if(this.ids.size>=768)this.ids.delete(this.ids.values().next().value)
      this.ids.add(key)
    }
    const def=bindings[cue],source=this.clips.get(def.graph)
    // Under graphMix.spatial a clip with a position plays in the stream,
    // through the same 3D renderer as the offline mixer. Without a working
    // worklet it keeps the stereo panner below.
    const placed=!!(this.stream?.wide&&event.at&&source&&!this.stream.status.error)
    if(placed||this.stream?.live.has(def.graph)){
      const t=this.time(event,m.ctx.currentTime,when)
      const instance=placed?event.voice:event.instance??cue
      this.stream.submit(cue,placed?{...event,instance}:event,t,placed?undefined:elapsed)
      const voice=event.voice??instance
      if(voice!=null){
        if(this.starts.size>=512)this.starts.delete(this.starts.keys().next().value)
        this.starts.delete(voice)
        this.starts.set(voice,{time:t,named:event.voice!=null})
      }
      this.scheduled++
      m.scheduled++
      const bus=has(m.bus,event.bus)?event.bus:def.bus
      const row={cue,bus,instance:placed?instance:event.instance,time:t,tick,graph:def.graph,
        continuous:!placed,offsetSamples:event.offsetSamples||0,clockSample:Math.round(t*RATE)}
      if(placed){
        row.placed=true
        row.duration=source.clip.frames/RATE/clamp((event.pitch??1)*def.pitch,.22,4)
        if(bus==='dialogue'||def.duck){
          const duck=m.duck.gain
          duck.cancelScheduledValues(t)
          duck.setTargetAtTime(this.policy.duck,t,.036)
          duck.setTargetAtTime(1,t+row.duration,.285)
        }
      }
      if(m.history.length>=48)m.history.shift()
      m.history.push(row)
      return
    }
    if(!source?.buffer)return this.drop(cue,'unavailable',tick)
    const bus=has(m.bus,event.bus)?event.bus:def.bus
    const gain=clamp((event.gain??1)*def.gain,0,3)*this.busGain(bus)
    const pitch=clamp((event.pitch??1)*def.pitch,.22,4)
    const priority=clamp(event.priority??def.priority,0,5)
    const range=clamp(event.range??def.range,.1,10000)
    const t=this.time(event,m.ctx.currentTime,when)
    if(!this.reserve(priority,t,cue))return this.drop(cue,'voiceLimit',tick)
    const duration=source.buffer.duration/pitch
    const v=m.voice(cue,bus,gain,{at:event.at,range,priority,graph:def.graph,until:t+duration,
      id:key,start:t,pitch,order:this.scheduled})
    if(!v)return this.drop(cue,'mixerLimit',tick,false)
    if(!event.at){
      v.out.gain.cancelScheduledValues(0)
      v.out.gain.setValueAtTime(gain,t)
    }
    m.file(v,source.buffer,t,pitch)
    if(bus==='dialogue'||def.duck){
      const duck=m.duck.gain
      duck.cancelScheduledValues(t)
      duck.setTargetAtTime(this.policy.duck,t,.036)
      duck.setTargetAtTime(1,t+duration,.285)
    }
    this.scheduled++
    m.scheduled++
    const raw=source.clip.levels
    const location=this.spatial(event.at,m.camera,range)
    const row={cue,bus,time:t,tick,gain,pitch,pan:location.pan,file:null,graph:def.graph,
      id:key,priority,range,attenuation:location.gain,cutoff:location.hz,
      duration,offsetSamples:event.offsetSamples||0,clockSample:Math.round(t*RATE),
      eventSample:tick*perTick+(event.offsetSamples||0),sourcePeak:raw.peak,sourceClipped:raw.clipped}
    if(m.history.length>=48)m.history.shift()
    m.history.push(row)
    if(this.recent.length>=32)this.recent.shift()
    this.recent.push(row)
  }
  // Where a SoundProbe found the zones tied to an entity, `{rooms, room}`.
  // The stream hears it with the listener of the same tick, so another level
  // moves both at once. The page's own send follows with the next listener.
  place(rows){
    const row=Array.isArray(rows)?rows.find(r=>r.rooms):null
    if(!row||this.offline)return
    this.room=row.room
    this.rooms=row.rooms
    if(this.m.ctx&&this.m.running&&this.stream?.wide)this.stream.queue({sample:this.stream.heard??0,rooms:row.rooms,cut:row.cut})
  }
  // Rows a SoundProbe measured beside the game: {voice, obstruction}. A
  // voice that has not started yet takes them as it starts. The first row
  // comes with the start itself, as `event.obstruction` in `play`, so a
  // voice never opens clear and then closes.
  obstruct(rows){
    if(!this.stream||!this.m.ctx||this.offline||!Array.isArray(rows))return
    const now=this.m.ctx.currentTime+.012
    for(const {voice,obstruction} of rows){
      if(typeof voice!=='string'||!valid(obstruction))continue
      const {time,named}=this.starts.get(voice)??{time:0,named:true}
      this.stream.queue({sample:Math.round(Math.max(now,time)*RATE),[named?'voice':'instance']:voice,obstruction})
    }
  }
  // Start the stream again from what the game has going: `parameters` as
  // {value,tick}, then `sounds` by instance, each as far in as it has reached
  // at `tick`. One from a later tick belongs to a timeline the game has left.
  rejoin(sounds,parameters,tick){
    if(!this.stream||this.offline)return
    const now=this.m.ctx.currentTime,clock={tick,clockTick:tick}
    const since=(from,offset=0)=>Math.max(0,(tick-from)*perTick-offset)
    this.stream.reset()
    this.starts.clear()
    if(this.stream.wide&&this.rooms)this.stream.queue({sample:Math.round(now*RATE)+this.stream.listenerLead,rooms:this.rooms})
    for(const [parameter,p] of parameters)if(p.tick<=tick)this.play(null,{parameter,value:p.value,...clock},now,since(p.tick))
    for(const [instance,s] of sounds){
      if(s.tick>tick)continue
      const {id,offsetSamples,...event}=s.event
      if(this.stream.wide&&s.at)event.at=this.m.travel(s,tick),event.velocity=s.velocity
      this.play(s.cue,{...event,instance,obstruction:s.obstruction,...clock},now,since(s.tick,offsetSamples))
    }
  }
  startLoops(t){
    const m=this.m
    for(const {name,binding:b,rise} of this.plan.loops){
      const source=this.clips.get(b.graph)
      const level=Math.min(2,b.gain)*this.busGain(b.bus)
      const v=m.voice(name,b.bus,level,{priority:5,loop:true,graph:b.graph,start:t,
        until:Infinity,pitch:clamp(b.pitch,.4,2),order:-1})
      if(!v){this.drop(name,'mixerLimit',m.tick,false);continue}
      m.file(v,source.buffer,t,v.pitch)
      m.beds.push({v,level,rise})
    }
  }
  inspect(){
    const meters=this.meters?Object.fromEntries([...this.meters].map(([name,node])=>[name,readMeter(node)])):null
    return {ready:true,rate:RATE,channels:2,bytes:this.plan.bytes,renderMs:this.milliseconds,
      scheduled:this.scheduled,dropped:this.dropped,rebases:this.rebases,anchor:this.anchor,
      limits:this.plan.limits,routing:this.policy,history:this.recent,drops:this.drops,
      continuous:this.stream?.status,samples:this.plan.samples,
      clips:[...this.clips.values()].map(s=>({id:s.id,...s.clip})),
      reverb:this.roomSend?{zone:this.zone,send:this.roomSend.value,target:this.lastSend,
        impulseBytes:this.plan.impulseBytes}:undefined,
      active:[...this.m.active].filter(v=>v.graph).map(v=>({id:v.id,cue:v.name,graph:v.graph,bus:v.bus,
        priority:v.priority,start:v.start,end:v.loop?null:v.until,looping:!!v.loop,pitch:v.pitch,
        gain:v.out.gain.value,pan:v.pan?.pan.value??0,at:v.at,ending:!!v.ending})),
      meters,scope:'1024-sample mono analyser windows before device limiting',physicalOutput:'unmeasured'}
  }
}

export async function prepare(mixer,module,spatial,samples=null){
  const start=performance.now()
  const libraries=Object.fromEntries(Object.entries(mixer.plugins||{}).flatMap(([id,p])=>{
    if(!p.manifest?.dsp)return []
    if(!p.grants?.includes('audio.dsp'))throw Error('Missing audio.dsp grant for '+id)
    return [[id,p.manifest.dsp]]
  }))
  const bank=await load(mixer.config,module,libraries,mixer.build,samples,mixer.budgets)
  const result=new Sources(mixer,bank,performance.now()-start,spatial,module)
  if(mixer.ctx)result.bind(mixer.ctx)
  if(mixer.pausedFrom)result.pause(true)
  mixer.graphs=result
  if(mixer.running){
    result.startLoops(mixer.ctx.currentTime+.009)
    mixer.tension=-1
  }
  const waiting=mixer.waiting.splice(0)
  // Sounds missed while nothing was audible join with those that waited.
  const joins=mixer.running&&mixer.lagging
  if(joins)mixer.rejoin()
  for(const [id,event,t] of waiting){
    if(joins&&(id==null||mixer.sustains(id)))continue
    if(id!=null&&!result.stream?.live.has(bank.plan.bindings[id]?.graph)&&mixer.ctx.currentTime>t+.2)result.drop(id,'startupLate',event.tick??mixer.tick)
    else result.play(id,event,t)
  }
}
