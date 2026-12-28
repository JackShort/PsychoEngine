// AudioWorklet transport only. Every sample has already been mixed by the
// player. The device consumes interleaved packets in submission order and
// acknowledges an exact count, including partial and variable device quanta.
class OutputDevice extends AudioWorkletProcessor {
  constructor() {
    super()
    this.head=null
    this.tail=null
    this.offset=0
    this.started=false
    this.stopped=false
    this.port.onmessage=({data})=>{
      if(data.close){this.stopped=true;return}
      const line=this.line=data.line
      line.onmessage=({data})=>{
        if(data.hold!==undefined) {
          this.held=data.hold
        } else if(data.reset) {
          this.head=this.tail=null
          this.offset=0
          this.started=false
          this.generation=data.reset
        } else {
          if(this.tail)this.tail.next=data
          else this.head=data
          this.tail=data
          this.started=true
        }
      }
    }
  }
  process(_,outputs) {
    if(this.stopped)return false
    const [left,right]=outputs[0]
    if(!left||!right||!this.started||this.held)return true
    const stride=2*outputs.length
    let pos=0
    while(this.head&&pos<left.length) {
      const packet=this.head.pcm
      const end=Math.min(left.length,pos+(packet.length-this.offset)/stride)
      if(stride===2){
        while(pos<end) {
          left[pos]=packet[this.offset++]
          right[pos++]=packet[this.offset++]
        }
      } else {
        while(pos<end) {
          for(let i=0;i<outputs.length;i++) {
            outputs[i][0][pos]=packet[this.offset++]
            outputs[i][1][pos]=packet[this.offset++]
          }
          pos++
        }
      }
      if(this.offset===packet.length) {
        this.head=this.head.next
        if(!this.head)this.tail=null
        this.offset=0
        const ack={generation:this.generation,accepted:packet.length/stride}
        if(stride>2)ack.sample=currentFrame+pos
        this.line.postMessage(ack)
      }
    }
    // Unfilled Web Audio output frames are already silence.
    if(pos<left.length){
      const ack={generation:this.generation,missing:left.length-pos}
      if(stride>2)ack.sample=currentFrame+left.length
      this.line.postMessage(ack)
    }
    return true
  }
}
registerProcessor('pe-stereo-output',OutputDevice)
