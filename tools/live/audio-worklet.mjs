// Installed solely by the attached development player. A silent output keeps
// the tap in the pull graph. Captured signals only come from the game buses.
export function registerGameTap(){
  class GameTap extends AudioWorkletProcessor {
    constructor(options){
      super()
      const {start,stop,buses}=options.processorOptions
      this.a=start
      this.b=stop
      this.first=-1
      this.end=-1
      this.samples=new Float32Array(2*(stop-start))
      this.meters=buses.map(bus=>({bus,peak:0,sum:0,inactive:0}))
      this.blocks=0
      this.cost=0
      this.maximum=0
      this.overruns=0
      this.timed=typeof globalThis.performance?.now==='function'
      this.cancel=false
      this.port.onmessage=()=>{this.cancel=true}
    }
    process(inputs,outputs){
      if(this.cancel)return false
      const began=this.timed?performance.now():0
      // Web Audio already zeros all output channels for each render quantum.
      const size=outputs[0][0].length
      const left=Math.max(currentFrame,this.a)
      const right=Math.min(currentFrame+size,this.b)
      if(left>=right && currentFrame<this.b)return true
      const gap=this.end>=0&&left!==this.end
      if(left<right&&!gap){
        if(this.first<0)this.first=left
        let pos=2*(left-this.first)
        for(let f=left;f<right;f++){
          const k=f-currentFrame
          let l=0,r=0
          for(let b=0;b<inputs.length;b++){
            const m=this.meters[b],channels=inputs[b]
            if(!channels.length){m.inactive++;continue}
            const a=channels[0][k],z=channels.length>1?channels[1][k]:a
            l+=a;r+=z
            m.sum+=a*a+z*z
            m.peak=Math.max(m.peak,Math.abs(a),Math.abs(z))
          }
          this.samples[pos++]=l
          this.samples[pos++]=r
        }
        this.end=right
        this.blocks++
      }
      if(this.timed){
        const elapsed=performance.now()-began
        this.cost+=elapsed
        this.maximum=Math.max(this.maximum,elapsed)
        if(elapsed>size*1000/sampleRate)this.overruns++
      }
      if(!gap&&right<this.b)return true
      const n=Math.max(0,this.end-this.first)
      const discrepancy=gap?{expected:this.end,resumed:left}:null
      const packet={first:this.first,last:this.end,staging:this.samples.buffer,gap,discrepancy,
        meters:this.meters,blocks:this.blocks,quantum:size,frames:n,
        tapProcessing:this.timed?{milliseconds:this.cost,maxMs:this.maximum,overruns:this.overruns}:null}
      this.port.postMessage(packet,[this.samples.buffer])
      return false
    }
  }
  registerProcessor('development-game-tap-v1',GameTap)
}
