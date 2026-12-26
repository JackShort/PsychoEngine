// One persistent Venom sound bank for all five stereo buses. The rendering
// thread uses the precompiled release module and never loads a guest binary.
// Under graphMix.spatial there are ten outputs: the five buses, then five of
// 3D voices and zone returns that the page keeps out of its own room send.
import './audio-utf8.mjs'
import {initSync,SoundBank} from './player.js'

const counter=()=>({received:0,late:0,lastLeadSamples:null,minLeadSamples:null,maxLateSamples:0})

class StreamPlayer extends AudioWorkletProcessor {
  constructor(options){
    super()
    const {module,config,files=[],clips=[]}=options.processorOptions
    initSync({module})
    this.bank=new SoundBank(config)
    for(const {id,bytes} of files)this.bank.bindSample(id,bytes)
    // Clips the page already baked. This thread must never bake one.
    for(const {id,pcm} of clips)this.bank.bindClip(id,pcm)
    this.lanes=options.numberOfOutputs||5
    this.width=2*this.lanes
    this.ratio=48000/sampleRate
    this.late=0
    this.timing={rate:48000,epoch:0,
      listener:{...counter(),cuts:0,backward:0,maxIntervalSamples:0},
      transport:counter(),
      device:{quanta:0,discontinuities:0,missingFrames:0,repeatedFrames:0,
        catchUpSamples:0,reanchors:0,lastAnchorShiftSamples:0}}
    this.pending=[]
    this.reset()
    this.port.onmessage=({data})=>{
      if(data.reset){this.reset();return}
      if(data.dispose){this.done=true;this.bank.free();return}
      if(typeof data.paused==='boolean'){this.pause(data.paused);return}
      if(this.pending.length+data.length>65536){this.port.postMessage({error:'Stream queue overflow'});return}
      this.pending.push(...data)
    }
  }
  reset(){
    this.bank.resetStream()
    this.pausedAt=null
    this.origin=null
    this.timing.epoch++
    this.nextFrame=null
    this.previousListener=null
    this.cursor=0
    this.phase=0
    this.carry=null
    this.pending.length=0
    this.nextReport=0
  }
  pause(paused){
    if(paused===(this.pausedAt!==null))return
    if(paused){this.pausedAt=currentFrame;return}
    // Advance only the device origin. Preserve the source cursor, resampler
    // phase and queued starts, including any not yet submitted to the bank.
    const shift=Math.round(currentFrame*this.ratio)-Math.round(this.pausedAt*this.ratio)
    if(this.origin!==null)this.origin+=shift
    if(this.nextFrame!==null)this.nextFrame+=currentFrame-this.pausedAt
    if(this.previousListener!==null)this.previousListener+=shift
    for(const item of this.pending)item.sample+=shift
    this.pausedAt=null
    this.nextReport=0
  }
  anchor(device){
    // The first connected quantum can be much later than construction.
    // Relative source time starts at its first actual output frame.
    if(this.nextFrame===null){
      this.origin=Math.round(currentFrame*this.ratio)
      return
    }
    const jump=currentFrame-this.nextFrame
    if(!jump)return
    device.discontinuities++
    device.missingFrames+=Math.max(0,jump)
    device.repeatedFrames+=Math.max(0,-jump)
    const W=this.width
    const prior=this.carry?.length/W||0
    const advance=this.phase+jump*this.ratio
    const whole=Math.floor(advance),missing=Math.max(0,whole-prior)
    if(jump>0&&missing<=1024){
      // Advance queued events and filters through one short dropout.
      // A carried frame is already charged to the bank's source cursor.
      if(missing){
        this.bank.streamBuses('',missing)
        this.cursor+=missing
        device.catchUpSamples+=missing
      }
      this.phase=advance-whole
      this.carry=whole<prior?this.carry.slice(whole*W):null
    }else{
      // A suspension or clock reversal cannot be replayed unboundedly on
      // the rendering thread. Preserve voices and their relative queue.
      // Rebase subsequent commands against this quantum's device clock.
      const origin=Math.round(currentFrame*this.ratio-(this.cursor-prior+this.phase))
      device.reanchors++
      device.lastAnchorShiftSamples=origin-this.origin
      this.origin=origin
    }
    this.nextReport=0
  }
  process(inputs,outputs){
    if(this.done)return false
    if(this.pausedAt!==null)return true
    try{
      const count=outputs[0][0].length,W=this.width
      const device=this.timing.device
      this.anchor(device)
      this.nextFrame=currentFrame+count
      device.quanta++
      // Retain one or two neighboring source frames across device quanta.
      const next=this.phase+count*this.ratio
      const consumed=Math.floor(next)
      const need=this.ratio===1?count:Math.max(consumed,Math.floor(next-this.ratio)+2)
      const prior=this.carry?.length/W||0
      const n=need-prior
      let events=''
      if(this.pending.length){
        for(const item of this.pending){
          const requested=item.sample
          item.sample-=this.origin
          const bucket=item.listener?this.timing.listener:this.timing.transport
          const lead=item.sample-this.cursor
          bucket.received++
          bucket.lastLeadSamples=lead
          if(bucket.minLeadSamples===null||lead<bucket.minLeadSamples)bucket.minLeadSamples=lead
          if(item.listener){
            if(item.listener.cut)bucket.cuts++
            if(this.previousListener!==null){
              const delta=requested-this.previousListener
              if(delta<0)bucket.backward++
              bucket.maxIntervalSamples=Math.max(bucket.maxIntervalSamples,delta)
            }
            this.previousListener=requested
          }
          if(lead<0){
            item.sample=this.cursor
            this.late++
            bucket.late++
            bucket.maxLateSamples=Math.max(bucket.maxLateSamples,-lead)
          }
        }
        events=JSON.stringify(this.pending)
        this.pending.length=0
      }
      const pcm=this.bank.streamBuses(events,n)
      if(pcm.length!==n*W)throw Error('Stream lanes do not match the sound bank')
      this.cursor+=n
      if(this.ratio===1){
        for(let b=0;b<this.lanes;b++){
          const [l,r]=outputs[b]
          for(let i=0,k=2*b;i<count;i++,k+=W){l[i]=pcm[k];r[i]=pcm[k+1]}
        }
      }else{
        const buf=new Float32Array(need*W)
        if(prior)buf.set(this.carry)
        buf.set(pcm,prior*W)
        for(let i=0;i<count;i++){
          const x=this.phase+i*this.ratio,j=Math.floor(x),t=x-j
          for(let k=0;k<W;k++){
            const a=j*W+k
            outputs[k>>1][k&1][i]=buf[a]+t*(buf[a+W]-buf[a])
          }
        }
        this.carry=buf.slice(consumed*W)
        this.phase=next-consumed
      }
      if(currentFrame>=this.nextReport){
        this.nextReport=currentFrame+sampleRate/10
        this.port.postMessage({state:JSON.parse(this.bank.streamInspect()),late:this.late,deviceRate:sampleRate,timing:this.timing})
      }
      return true
    }catch(e){
      this.port.postMessage({error:String(e?.message||e)})
      this.bank.free()
      return false
    }
  }
}
registerProcessor('engine-sound-v1',StreamPlayer)
