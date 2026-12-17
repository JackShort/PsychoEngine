// One persistent Rust sound bank for all five stereo buses. The rendering
// thread uses the precompiled release module and never loads a guest binary.
import './audio-utf8.mjs'
import {initSync,SoundBank} from './player.js'

const counter=()=>({received:0,late:0,lastLeadSamples:null,minLeadSamples:null,maxLateSamples:0})

class StreamPlayer extends AudioWorkletProcessor {
  constructor(options){
    super()
    const {module,config,files=[]}=options.processorOptions
    initSync({module})
    this.bank=new SoundBank(config)
    for(const {id,bytes} of files)this.bank.bindSample(id,bytes)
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
      if(this.pending.length+data.length>4096){this.port.postMessage({error:'Stream queue overflow'});return}
      this.pending.push(...data)
    }
  }
  reset(){
    this.bank.resetStream()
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
    const prior=this.carry?.length/10||0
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
      this.carry=whole<prior?this.carry.slice(whole*10):null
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
    try{
      const count=outputs[0][0].length
      const device=this.timing.device
      this.anchor(device)
      this.nextFrame=currentFrame+count
      device.quanta++
      // Retain one or two neighboring source frames across device quanta.
      const next=this.phase+count*this.ratio
      const consumed=Math.floor(next)
      const need=this.ratio===1?count:Math.max(consumed,Math.floor(next-this.ratio)+2)
      const prior=this.carry?.length/10||0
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
      this.cursor+=n
      if(this.ratio===1){
        for(let b=0;b<5;b++){
          const [l,r]=outputs[b]
          for(let i=0,k=2*b;i<count;i++,k+=10){l[i]=pcm[k];r[i]=pcm[k+1]}
        }
      }else{
        const buf=new Float32Array(need*10)
        if(prior)buf.set(this.carry)
        buf.set(pcm,prior*10)
        for(let i=0;i<count;i++){
          const x=this.phase+i*this.ratio,j=Math.floor(x),t=x-j
          for(let k=0;k<10;k++){
            const a=j*10+k
            outputs[k>>1][k&1][i]=buf[a]+t*(buf[a+10]-buf[a])
          }
        }
        this.carry=buf.slice(consumed*10)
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
