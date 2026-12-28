// A streamed bed must reproduce the cooked recording sample for sample while
// decoding only a short window. Runs offline with a scripted device clock.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {Mixer,streamInfo,streamFrames,decodePcm,words} from '../../web/audio.mjs'

const STEPS=[7,8,9,10,11,12,13,14,16,17,19,21,23,25,28,31,34,37,41,45,50,55,60,66,73,80,88,97,107,118,130,143,
  157,173,190,209,230,253,279,307,337,371,408,449,494,544,598,658,724,796,876,963,1060,1166,1282,1411,1552,1707,
  1878,2066,2272,2499,2749,3024,3327,3660,4026,4428,4871,5358,5894,6484,7132,7845,8630,9493,10442,11487,12635,
  13899,15289,16818,18500,20350,22385,24623,27086,29794,32767]
const MOVES=[-1,-1,-1,-1,2,4,6,8]
// The cooker's layout and arithmetic, written out again as the reference.
// `pcm` is one Int16Array per channel. Returns the file and what it decodes to.
function cook(rate,pcm){
  const n=pcm.length,frames=pcm[0].length,blocks=Math.ceil(frames/2041)
  const file=Buffer.alloc(60+blocks*1024*n)
  file.write('RIFF');file.writeUInt32LE(file.length-8,4);file.write('WAVEfmt ',8)
  file.writeUInt32LE(20,16);file.writeUInt16LE(0x11,20);file.writeUInt16LE(n,22);file.writeUInt32LE(rate,24)
  file.writeUInt32LE(Math.floor(rate*1024*n/2041),28);file.writeUInt16LE(1024*n,32);file.writeUInt16LE(4,34)
  file.writeUInt16LE(2,36);file.writeUInt16LE(2041,38);file.write('fact',40);file.writeUInt32LE(4,44)
  file.writeUInt32LE(frames,48);file.write('data',52);file.writeUInt32LE(blocks*1024*n,56)
  const decoded=pcm.map(()=>new Float32Array(frames))
  const index=pcm.map(()=>0)
  for(let b=0;b<blocks;b++){
    for(let c=0;c<n;c++){
      const at=i=>pcm[c][Math.min(frames-1,b*2041+i)]
      const keep=(i,v)=>{if(b*2041+i<frames)decoded[c][b*2041+i]=v/32768}
      const base=60+b*1024*n
      let p=at(0)
      file.writeInt16LE(p,base+4*c);file[base+4*c+2]=index[c]
      keep(0,p)
      for(let i=1;i<2041;i++){
        const step=STEPS[index[c]],diff=at(i)-p
        let rest=Math.abs(diff),code=diff<0?8:0,delta=step>>3
        for(const [bit,size] of [[4,step],[2,step>>1],[1,step>>2]])if(rest>=size){code|=bit;rest-=size;delta+=size}
        p=code&8?Math.max(-32768,p-delta):Math.min(32767,p+delta)
        index[c]=Math.max(0,Math.min(88,index[c]+MOVES[code&7]))
        keep(i,p)
        const group=(i-1)>>3,half=(i-1)&7
        file[base+4*n+(group*n+c)*4+(half>>1)]|=code<<(half&1?4:0)
      }
    }
  }
  return {bytes:file.buffer.slice(file.byteOffset,file.byteOffset+file.length),decoded}
}
const song=(rate,frames,channels)=>Array.from({length:channels},(_,c)=>Int16Array.from({length:frames},(_,i)=>
  Math.round(9000*Math.sin(i/rate*220*(1+c/2)*2*Math.PI)+4000*Math.sin(i/rate*3.1*(c+1))+((i*7919+c*131)%257-128))))

// The same eight codes the engine's own test steps through.
{
  const file=Buffer.from(cook(8000,[new Int16Array(2041)]).bytes)
  file.writeInt16LE(-3,60);file[62]=5
  file.set([7|15<<4,0|8<<4,4|3<<4,12|1<<4],64)
  const out=streamFrames(streamInfo(file.buffer),0,9)[0]
  assert.deepEqual(Array.from(out,v=>v*32768),[-3,19,-27,-21,-27,23,69,13,35])
}

for(const [rate,channels,frames] of [[48000,2,150000],[44100,1,2041],[22050,2,4083],[8000,1,1],[96000,2,70]]){
  const {bytes,decoded}=cook(rate,song(rate,frames,channels))
  const info=streamInfo(bytes)
  assert.deepEqual([info.channels,info.rate,info.frames],[channels,rate,frames])
  assert.equal(info.window,Math.min(frames,rate*3)*channels*4)
  assert.deepEqual(streamFrames(info,0,frames),decoded)
  // Any window, including one that runs over the end several times.
  for(const [start,count] of [[0,1],[2040,3],[frames-1,2],[frames+5,7],[Math.floor(frames/3),frames*2+9]]){
    const out=streamFrames(info,start,count)
    for(let c=0;c<channels;c++)for(let i=0;i<count;i++)assert.equal(out[c][i],decoded[c][(start+i)%frames])
  }
  assert.throws(()=>decodePcm(bytes),/PCM16/)
}

// A PCM file is not a stream, and a damaged stream is refused before use.
{
  const {bytes}=cook(16000,song(16000,5000,2))
  const pcm=Buffer.alloc(48);pcm.write('RIFF');pcm.writeUInt32LE(40,4);pcm.write('WAVEfmt ',8);pcm.writeUInt16LE(1,20)
  assert.equal(streamInfo(pcm.buffer.slice(pcm.byteOffset,pcm.byteOffset+48)),null)
  assert.equal(streamInfo(new ArrayBuffer(12)),null)
  const edit=(at,value)=>{const copy=new Uint8Array(bytes.slice(0));copy[at]=value;return copy.buffer}
  for(const bad of [bytes.slice(0,60),bytes.slice(0,-1),edit(22,3),edit(25,0),edit(32,1),edit(34,8),edit(38,0),
    edit(40,0),edit(44,8),edit(50,1),edit(52,0),edit(57,0),edit(4,0)])
    assert.throws(()=>streamInfo(bad),/stream|Stream/)
  // Three stereo blocks, including the partially filled last block.
  const heads=[60,64,2108,2112,4156,4160]
  assert.equal(bytes.byteLength,60+3*2048)
  for(const at of heads){
    assert.equal(streamInfo(edit(at+2,88)).frames,5000)
    for(const bad of [edit(at+2,89),edit(at+2,255),edit(at+3,1)])
      assert.throws(()=>streamInfo(bad),/ADPCM block header/)
  }
  // Keep all 300 seeds and draws. Only invalid block headers are rejected.
  let refused=0
  let seed=0x2545f491
  const next=()=>(seed=(Math.imul(seed,1664525)+1013904223)>>>0)
  for(let round=0;round<300;round++){
    const copy=new Uint8Array(bytes.slice(0))
    for(let i=0;i<8;i++)copy[60+next()%(copy.length-60)]=next()&255
    const start=next()%5000
    if(heads.some(at=>copy[at+2]>88||copy[at+3]!==0)){
      assert.throws(()=>streamInfo(copy.buffer),/ADPCM block header/)
      refused++
      continue
    }
    const out=streamFrames(streamInfo(copy.buffer),start,6000)
    for(const channel of out)for(const v of channel)assert.ok(v>=-1&&v<1)
  }
  assert.ok(refused>0&&refused<300)
}

// The mixer: fetch the sealed file once, keep it encoded and schedule pieces.
globalThis.AudioBuffer=class {
  constructor(config){
    Object.assign(this,config)
    this.channels=Array.from({length:this.numberOfChannels},()=>new Float32Array(this.length))
    this.duration=this.length/this.sampleRate
  }
  getChannelData(c){return this.channels[c]}
}
const param=()=>({value:0,setValueAtTime(){},setTargetAtTime(){},cancelScheduledValues(){},
  linearRampToValueAtTime(){},exponentialRampToValueAtTime(){}})
function device(sampleRate,seconds){
  const started=[]
  const node=kind=>new Proxy({kind,connect(to){return to},disconnect(){},getFloatTimeDomainData(){},
    start(time,offset){this.time=time;this.offset=offset;started.push(this)},
    stop(time){this.stopped=time}},{
    get(target,key){
      if(!(key in target)&&typeof key==='string'&&key!=='then'&&key!=='onended'&&key!=='buffer')target[key]=param()
      return target[key]
    }})
  const ctx=new Proxy({currentTime:0,sampleRate,destination:{},state:'running',
    ...(seconds?{length:seconds*sampleRate,startRendering(){}}:{}),
    createBuffer:(numberOfChannels,length,rate)=>new AudioBuffer({numberOfChannels,length,sampleRate:rate})},{
    get(target,key){
      if(key in target)return target[key]
      return typeof key==='string'&&key.startsWith('create')?()=>node(key.slice(6)):undefined
    }})
  return {ctx,started}
}
async function play({rate,channels,frames,tick=0,pitch,ambient=false,output=rate,offline}){
  const {bytes,decoded}=cook(rate,song(rate,frames,channels))
  const sha256=createHash('sha256').update(Buffer.from(bytes)).digest('hex')
  const manifest={build:'test',schema:1,files:{'audio/theme.wav':{bytes:bytes.byteLength,sha256}}}
  let fetched=0
  globalThis.fetch=async url=>{
    const name=String(url).split('/').pop()
    if(name==='manifest.json')return {ok:true,json:async()=>manifest}
    fetched++
    return {ok:name==='theme.wav',arrayBuffer:async()=>bytes.slice(0)}
  }
  const bed={file:'theme',gain:1,...(pitch?{pitch}:{})}
  const mixer=new Mixer(ambient?{ambient:[bed]}:{music:bed},{volume:1,sound:true},'test')
  await mixer.preload()
  assert.deepEqual(mixer.errors,[])
  assert.equal(fetched,1)
  const {ctx,started}=device(output,offline)
  mixer.install(ctx)
  mixer.scene('playing',tick)
  return {mixer,ctx,started,decoded,bytes}
}
const pieces=started=>started.filter(n=>n.kind==='BufferSource'&&n.buffer instanceof AudioBuffer&&n.loop!==true)

{
  // Twelve seconds of device time over a five second stereo loop.
  const rate=48000,frames=5*rate+777
  const {mixer,ctx,started,decoded,bytes}=await play({rate,channels:2,frames})
  const report=mixer.inspect()
  assert.deepEqual(report.files,[])
  assert.equal(report.decodedBytes,0)
  assert.deepEqual(report.streams,[{id:'theme',codec:'ima-adpcm',channels:2,frames,rate,encodedBytes:bytes.byteLength,windowBytes:rate*3*2*4}])
  const voice=[...mixer.active].find(v=>v.pump)
  assert.ok(voice&&voice.bus==='music')
  clearTimeout(voice.timer)
  const lead=()=>Math.max(...pieces(started).map(n=>n.time+n.buffer.duration))
  // Only a short lead is decoded, however long the recording is.
  assert.ok(lead()-ctx.currentTime>=1.5&&lead()-ctx.currentTime<2.2)
  const held=()=>pieces(started).filter(n=>n.time+n.buffer.duration>ctx.currentTime).reduce((s,n)=>s+n.buffer.length*2*4,0)
  for(let t=0;t<12;t+=.4){
    ctx.currentTime=t
    voice.pump();clearTimeout(voice.timer)
    assert.ok(lead()-t>=1.5&&lead()-t<2.2,'lead '+(lead()-t))
    assert.ok(held()<=rate*3*2*4,'window '+held())
  }
  // Sum every scheduled piece on the device timeline: the overlaps restore
  // the recording exactly, across the loop point too.
  const first=pieces(started)[0].time,total=Math.floor(11*rate)
  const sum=[new Float64Array(total),new Float64Array(total)]
  for(const n of pieces(started)){
    assert.equal(n.buffer.sampleRate,rate)
    assert.equal(n.playbackRate.value,1)
    const at=Math.round((n.time-first)*rate)
    assert.ok(Math.abs((n.time-first)*rate-at)<1e-3)
    for(let c=0;c<2;c++){
      const data=n.buffer.getChannelData(c)
      for(let i=0;i<data.length&&at+i<total;i++)sum[c][at+i]+=data[i]
    }
  }
  for(let c=0;c<2;c++)for(let i=64;i<total;i++)
    assert.ok(Math.abs(sum[c][i]-decoded[c][i%frames])<1e-6,`channel ${c} frame ${i}`)
  // Stopping ends every scheduled piece and the pump schedules no more.
  const count=started.length
  mixer.stop()
  for(const n of pieces(started).filter(n=>n.time+n.buffer.duration>ctx.currentTime))assert.ok(n.stopped>=ctx.currentTime)
  voice.pump()
  assert.equal(started.length,count)
}
{
  // A late join starts at the game clock, at the bed's pitch, as a whole file would.
  const rate=22050,frames=rate*9,tick=600,pitch=1.5
  const {mixer,started,decoded,ctx}=await play({rate,channels:1,frames,tick,pitch,ambient:true,output:48000})
  const voice=[...mixer.active].find(v=>v.pump)
  assert.equal(voice.bus,'ambient')
  clearTimeout(voice.timer)
  const [a,b]=pieces(started)
  const begin=Math.floor(tick/60*pitch*rate)%frames
  assert.equal(a.playbackRate.value,pitch)
  assert.equal(a.buffer.sampleRate,rate)
  assert.equal(a.buffer.getChannelData(0)[100],decoded[0][(begin+100)%frames])
  assert.ok(Math.abs(b.time-a.time-(a.buffer.length-64)/rate/pitch)<1e-9)
  // A stalled page: the next piece is scheduled ahead of the device clock again.
  ctx.currentTime=40
  voice.pump();clearTimeout(voice.timer)
  assert.ok(pieces(started).at(-1).time>40)
  mixer.stop()
}
{
  // A film mix renders offline, so the whole length is scheduled before it starts.
  const rate=44100,frames=rate*4
  const {mixer,started}=await play({rate,channels:2,frames,offline:20,output:48000})
  const voice=[...mixer.active].find(v=>v.pump)
  assert.equal(voice.timer,undefined)
  const all=pieces(started)
  assert.ok(all.at(-1).time+all.at(-1).buffer.duration>=20&&all.at(-1).time<20)
  for(let i=1;i<all.length;i++)assert.ok(Math.abs(all[i].time-all[i-1].time-(all[i].buffer.length-64)/rate)<1e-9)
  mixer.stop()
}
// Reference RFC 9639 FLAC encoder (2048-frame blocks + SEEKTABLE) to verify
// lossless FLAC streaming, random seeking, cues, and cursors in web/audio.mjs.
function crc8(bytes,start,end){
  let c=0
  for(let i=start;i<end;i++){c^=bytes[i];for(let b=0;b<8;b++)c=(c&0x80)?((c<<1)^7)&0xff:(c<<1)&0xff}
  return c
}
function crc16(bytes,start,end){
  let c=0
  for(let i=start;i<end;i++){c^=bytes[i]<<8;for(let b=0;b<8;b++)c=(c&0x8000)?((c<<1)^0x8005)&0xffff:(c<<1)&0xffff}
  return c
}
function pushUtf8(out,v){
  if(v<0x80){out.push(v);return}
  let n=2;while(v>=Math.pow(2,1+5*n+6-n))n++
  const lead=(0xff<<(8-n))&0xff
  out.push(lead|Math.floor(v/Math.pow(2,6*(n-1))))
  for(let i=n-2;i>=0;i--)out.push(0x80|(Math.floor(v/Math.pow(2,6*i))&0x3f))
}
function cookFlac(rate,pcm){
  const n=pcm.length,frames=pcm[0].length,bf=2048,blocks=Math.ceil(frames/bf)
  const decoded=pcm.map(ch=>Float32Array.from(ch,v=>v/32768))
  const encodedBlocks=[],seekpoints=[]
  let relOffset=0
  for(let b=0;b<blocks;b++){
    const start=b*bf,count=Math.min(bf,frames-start)
    seekpoints.push([start,relOffset,count])
    const bytes=[]
    let acc=0,bits=0
    const writeBits=(val,width)=>{
      for(let k=width-1;k>=0;k--){
        acc=(acc<<1)|((Math.floor(val/Math.pow(2,k)))&1)
        if(++bits===8){bytes.push(acc);acc=0;bits=0}
      }
    }
    const writeSigned=(val,width)=>{
      const u=val<0?val+Math.pow(2,width):val
      writeBits(u,width)
    }
    const writeUnary=q=>{for(let i=0;i<q;i++)writeBits(0,1);writeBits(1,1)}
    // Frame header: sync 0xFFF8 (fixed blocksize), bsCode, srCode, chAssign, ssCode=4 (16-bit).
    const bsCode=count===2048?11:(count<=256?6:7)
    const srCode=rate===8000?4:rate===22050?6:rate===24000?7:rate===44100?9:rate===48000?10:rate===96000?11:13
    const chAssign=n===1?0:(b%3===0?10:b%3===1?8:1) // exercise mid-side, left-side, and independent stereo
    bytes.push(0xff,0xf8,(bsCode<<4)|srCode,(chAssign<<4)|(4<<1))
    pushUtf8(bytes,b)
    if(bsCode===6)bytes.push(count-1)
    else if(bsCode===7){bytes.push((count-1)>>8,(count-1)&0xff)}
    if(srCode===13){bytes.push((rate>>8)&0xff,rate&0xff)}
    bytes.push(crc8(bytes,0,bytes.length))
    const subframes=[]
    if(n===1){
      subframes.push({bps:16,data:Int32Array.from({length:count},(_,i)=>pcm[0][start+i])})
    }else if(chAssign===1){
      subframes.push({bps:16,data:Int32Array.from({length:count},(_,i)=>pcm[0][start+i])})
      subframes.push({bps:16,data:Int32Array.from({length:count},(_,i)=>pcm[1][start+i])})
    }else if(chAssign===8){
      subframes.push({bps:16,data:Int32Array.from({length:count},(_,i)=>pcm[0][start+i])})
      subframes.push({bps:17,data:Int32Array.from({length:count},(_,i)=>pcm[0][start+i]-pcm[1][start+i])})
    }else{
      subframes.push({bps:16,data:Int32Array.from({length:count},(_,i)=>(pcm[0][start+i]+pcm[1][start+i])>>1)})
      subframes.push({bps:17,data:Int32Array.from({length:count},(_,i)=>pcm[0][start+i]-pcm[1][start+i])})
    }
    for(const sf of subframes){
      const allSame=sf.data.every(v=>v===sf.data[0])
      if(allSame){
        writeBits(0,8);writeSigned(sf.data[0],sf.bps)
      }else if(count>=4){
        // FIXED order 1 with Rice2 partition order 0.
        writeBits((9<<1),8)
        writeSigned(sf.data[0],sf.bps)
        writeBits(1,2) // RICE2
        writeBits(0,4) // partition order 0
        const res=Array.from({length:count-1},(_,i)=>sf.data[i+1]-sf.data[i])
        const avg=res.reduce((s,v)=>s+Math.abs(v),0)/Math.max(1,res.length)
        const k=Math.max(0,Math.min(18,Math.ceil(Math.log2(avg+1))))
        writeBits(k,5)
        const mult=Math.pow(2,k)
        for(const r of res){
          const u=r>=0?r*2:(-r)*2-1
          writeUnary(Math.floor(u/mult))
          if(k)writeBits(u%mult,k)
        }
      }else{
        writeBits(1<<1,8) // VERBATIM
        for(const v of sf.data)writeSigned(v,sf.bps)
      }
    }
    if(bits){bytes.push(acc<<(8-bits));acc=0;bits=0}
    const c16=crc16(bytes,0,bytes.length)
    bytes.push((c16>>8)&0xff,c16&0xff)
    const u8=Uint8Array.from(bytes)
    encodedBlocks.push(u8)
    relOffset+=u8.length
  }
  // Build container: fLaC + STREAMINFO + SEEKTABLE + frames.
  const out=[0x66,0x4c,0x61,0x43, 0x00,0,0,34]
  const si=Buffer.alloc(34)
  si.writeUInt16BE(bf,0);si.writeUInt16BE(bf,2)
  const packed=BigInt(rate)<<44n|BigInt(n-1)<<41n|BigInt(15)<<36n|BigInt(frames)
  si.writeBigUInt64BE(packed,10)
  out.push(...si)
  const stLen=seekpoints.length*18
  out.push(0x83,(stLen>>16)&0xff,(stLen>>8)&0xff,stLen&0xff)
  const st=Buffer.alloc(stLen)
  seekpoints.forEach(([s,o,c],i)=>{
    st.writeBigUInt64BE(BigInt(s),i*18)
    st.writeBigUInt64BE(BigInt(o),i*18+8)
    st.writeUInt16BE(c,i*18+16)
  })
  out.push(...st)
  for(const blk of encodedBlocks)out.push(...blk)
  const buf=Uint8Array.from(out)
  return {bytes:buf.buffer,decoded}
}

// FLAC stream decoding: lossless across rates, mono/stereo, mid-side/left-side, wrapping & finite windows.
for(const [rate,channels,frames] of [[48000,2,6500],[44100,1,2048],[22050,2,2049],[8000,1,1]]){
  const {bytes,decoded}=cookFlac(rate,song(rate,frames,channels))
  const info=streamInfo(bytes)
  assert.equal(info.codec,'flac')
  assert.deepEqual([info.channels,info.rate,info.frames,info.blockFrames],[channels,rate,frames,2048])
  assert.deepEqual(streamFrames(info,0,frames),decoded)
  for(const [start,count] of [[0,1],[2047,5],[frames-1,4],[Math.floor(frames/2),frames+11]]){
    const out=streamFrames(info,start,count,true)
    for(let c=0;c<channels;c++)for(let i=0;i<count;i++)assert.equal(out[c][i],decoded[c][(start+i)%frames])
  }
  // Finite (non-looping) read stops cleanly with zeros past EOF.
  const fin=streamFrames(info,Math.max(0,frames-3),10,false)
  for(let c=0;c<channels;c++){
    const base=Math.max(0,frames-3)
    for(let i=0;i<10;i++)assert.equal(fin[c][i],base+i<frames?decoded[c][base+i]:0)
  }
  // Corrupted FLAC CRC is rejected.
  const bad=new Uint8Array(bytes.slice(0));bad[bad.length-1]^=0xff
  assert.throws(()=>streamInfo(bad.buffer),/FLAC|CRC/)
}

{
  // Streamed one-shot cue (FLAC) plays via windowed chunks, reconstructs losslessly, and ends cleanly.
  const rate=48000,frames=Math.floor(rate*1.35)
  const {bytes,decoded}=cookFlac(rate,song(rate,frames,2))
  const sha256=createHash('sha256').update(Buffer.from(bytes)).digest('hex')
  globalThis.fetch=async url=>String(url).endsWith('manifest.json')
    ?{ok:true,json:async()=>({build:'test',schema:1,files:{'audio/sting.wav':{bytes:bytes.byteLength,sha256}}})}
    :{ok:true,arrayBuffer:async()=>bytes.slice(0)}
  const mixer=new Mixer({cues:{sting:{file:'sting',gain:1}}},{volume:1,sound:true},'test')
  await mixer.preload()
  assert.deepEqual(mixer.errors,[])
  assert.equal(mixer.streams.size,1)
  assert.equal(mixer.inspect().streams[0].codec,'flac')
  const {ctx,started}=device(rate)
  mixer.install(ctx)
  mixer.scene('playing',0)
  mixer.play('sting',{},0.1)
  const voice=[...mixer.active].find(v=>v.pump)
  assert.ok(voice&&voice.bus==='effects')
  clearTimeout(voice.timer)
  for(let t=0;t<2;t+=.3){ctx.currentTime=t;voice.pump();clearTimeout(voice.timer)}
  const all=pieces(started)
  assert.ok(all.length>=2,'one-shot cue should decode in multiple chunks')
  const first=all[0].time
  const sum=[new Float64Array(frames),new Float64Array(frames)]
  for(const n of all){
    const at=Math.round((n.time-first)*rate)
    for(let c=0;c<2;c++){
      const data=n.buffer.getChannelData(c)
      for(let i=0;i<data.length;i++){
        assert.ok(at+i<frames,'finite cue must not wrap past EOF')
        sum[c][at+i]+=data[i]
      }
    }
  }
  for(let c=0;c<2;c++)for(let i=0;i<frames;i++)
    assert.ok(Math.abs(sum[c][i]-decoded[c][i])<1e-6,`one-shot channel ${c} frame ${i}`)
  mixer.stop()
}

{
  // Streamed sound cursor seeks into a FLAC stream and respects rate & finite end.
  const rate=48000,frames=rate*4
  const {bytes,decoded}=cookFlac(rate,song(rate,frames,1))
  const sha256=createHash('sha256').update(Buffer.from(bytes)).digest('hex')
  globalThis.fetch=async url=>String(url).endsWith('manifest.json')
    ?{ok:true,json:async()=>({build:'test',schema:1,files:{'audio/narration.wav':{bytes:bytes.byteLength,sha256}}})}
    :{ok:true,arrayBuffer:async()=>bytes.slice(0)}
  const mixer=new Mixer({cues:{line:{file:'narration',bus:'dialogue'}}},{volume:1,sound:true},'test')
  await mixer.preload()
  assert.deepEqual(mixer.errors,[])
  const {ctx,started}=device(rate)
  mixer.install(ctx)
  mixer.scene('playing',0)
  const startSample=25000
  const row={instance:'narr1',cue:'line',playing:true,generation:1,revision:1,tick:0,
    sourceSample:startSample,sourceFraction:0,sourceRate:rate,frames,rate:1,loop:false,bus:'dialogue',gain:1}
  mixer.syncCursors({narr1:row},0)
  const v=mixer.instances.get('narr1')
  assert.ok(v&&v.pump)
  clearTimeout(v.timer)
  const first=pieces(started)[0]
  assert.equal(first.buffer.getChannelData(0)[10],decoded[0][startSample+10])
  // Seeking to a new revision stops the old streamed voice cleanly and starts at the new frame.
  const before=pieces(started).length
  const nextRow={...row,revision:2,sourceSample:90000}
  mixer.syncCursors({narr1:nextRow},0.2)
  assert.ok(v.ending)
  const v2=mixer.instances.get('narr1')
  assert.ok(v2&&v2!==v)
  clearTimeout(v2.timer)
  const seeked=pieces(started)[before]
  assert.equal(seeked.buffer.getChannelData(0)[0],decoded[0][90000])
  mixer.stop()
}
console.log('Streamed beds, cues, cursors, IMA-ADPCM and FLAC decode in windows and match the cooked recording')

// Lifted FLAC duration (>3600s / 1 hour) and block size (up to 65535), plus >4 ambient beds and relaxed synth caps.
{
  const rate=8000,bf=65535,frames=rate*3700 // 3700 s (> 1 hour)
  const blocks=Math.ceil(frames/bf)
  const encodedBlocks=[],seekpoints=[]
  let relOffset=0
  const blockVal=b=>((b*37)%1000)-500
  for(let b=0;b<blocks;b++){
    const start=b*bf,count=Math.min(bf,frames-start)
    seekpoints.push([start,relOffset,count])
    const bytes=[0xff,0xf8,(7<<4)|4,(0<<4)|(4<<1)]
    pushUtf8(bytes,b)
    bytes.push((count-1)>>8,(count-1)&0xff)
    bytes.push(crc8(bytes,0,bytes.length))
    // CONSTANT subframe (kind=0) with 16-bit signed sample.
    const val=blockVal(b)
    const u=val<0?val+65536:val
    bytes.push(0x00,(u>>8)&0xff,u&0xff)
    const c16=crc16(bytes,0,bytes.length)
    bytes.push((c16>>8)&0xff,c16&0xff)
    const u8=Uint8Array.from(bytes)
    encodedBlocks.push(u8)
    relOffset+=u8.length
  }
  const out=[0x66,0x4c,0x61,0x43, 0x00,0,0,34]
  const si=Buffer.alloc(34)
  si.writeUInt16BE(bf,0);si.writeUInt16BE(bf,2)
  const packed=(BigInt(rate)<<44n)|(0n<<41n)|(15n<<36n)|BigInt(frames)
  si.writeBigUInt64BE(packed,10)
  out.push(...si)
  const stLen=seekpoints.length*18
  out.push(0x83,(stLen>>16)&0xff,(stLen>>8)&0xff,stLen&0xff)
  const st=Buffer.alloc(stLen)
  seekpoints.forEach(([s,o,c],i)=>{
    st.writeBigUInt64BE(BigInt(s),i*18)
    st.writeBigUInt64BE(BigInt(o),i*18+8)
    st.writeUInt16BE(c,i*18+16)
  })
  out.push(...st)
  for(const blk of encodedBlocks)out.push(...blk)
  const longFlac=Uint8Array.from(out).buffer
  const info=streamInfo(longFlac)
  assert.equal(info.codec,'flac')
  assert.equal(info.frames,frames)
  assert.equal(info.blockFrames,65535)
  const sampleAt=rate*3650 // past 1 hour
  const decoded=streamFrames(info,sampleAt,8,false)[0]
  const expected=blockVal(Math.floor(sampleAt/bf))/32768
  for(let i=0;i<8;i++)assert.equal(decoded[i],expected)
}

{
  // >4 ambient beds are preserved (no .slice(0, 4) cap), BPM 10..600, >12 synth layers, >12s duration, >10000 range.
  const beds=Array.from({length:8},()=>({preset:'wind',gain:0.2}))
  const longLayers=Array.from({length:24},(_,i)=>({wave:'sine',hz:220+i*10,duration:120,gain:0.05}))
  const mixer=new Mixer({
    ambient:beds,
    music:{preset:'pulse',bpm:400},
    cues:{epic:{layers:longLayers,range:500000}}
  },{volume:1,sound:true},'test')
  assert.equal(mixer.ambient.length,8)
  const {ctx,started}=device(48000)
  mixer.install(ctx)
  mixer.scene('playing',0)
  assert.equal(mixer.beds.length,8)
  assert.ok(Math.abs(mixer.step-30/400)<1e-9,'BPM 400 accepted')
  const beforeCount=started.length
  mixer.play('epic',{at:[0,0,-50000]},0.1)
  const played=started.slice(beforeCount).filter(n=>n.kind==='Oscillator')
  assert.equal(played.length,24,'24 synth layers played without 12-layer cap')
  assert.ok(played[0].stopped>=120,'120s synth duration preserved without 12s cap')
  const epicVoice=[...mixer.active].find(v=>v.name==='epic')
  assert.equal(epicVoice.range,500000,'audible range >10000 preserved')
  mixer.stop()
}

{
  // Verify web/audio-graphs.mjs & web/audio-worklet.mjs lifted Doppler velocity (10000),
  // range (1e6), stream queue cap (65536), and starts eviction cap (4096).
  const fs=await import('node:fs')
  const vm=await import('node:vm')
  const graphsSrc=fs.readFileSync(new URL('../../web/audio-graphs.mjs',import.meta.url),'utf8')
  const vtStart=graphsSrc.indexOf('const RATE=')
  const vtEnd=graphsSrc.indexOf('export const sampleLibraryVersion=',vtStart)
  const validTrigger=vm.runInNewContext(graphsSrc.slice(vtStart,vtEnd)+';validTrigger',{TextEncoder})
  const buses={effects:true}
  assert.equal(validTrigger({velocity:[5000,0,-8000],range:500000,bus:'effects'},buses),true)
  assert.equal(validTrigger({velocity:[10001,0,0],bus:'effects'},buses),false)
  assert.equal(validTrigger({range:1e6+1,bus:'effects'},buses),false)
  assert.ok(graphsSrc.includes('this.pending.length+items.length>65536'))
  assert.ok(graphsSrc.includes('this.starts.size>=4096'))

  const workletSrc=fs.readFileSync(new URL('../../web/audio-worklet.mjs',import.meta.url),'utf8')
  assert.ok(workletSrc.includes('this.pending.length+data.length>65536'))
}
{
  // The caption of a voice that is stopped goes with it, and one in several languages stays whole.
  const said=[]
  const line={en:'Yes',de:'Ja'}
  const mixer=new Mixer({cues:{line:{file:'narration',caption:line,captionMs:5000},bell:{preset:'bell',caption:'A bell'}}},
    {volume:1,sound:true},'test',(text,ms)=>said.push([text,ms]))
  const send=(tick,action,cue,instance)=>mixer.events([{kind:'audio',tick,detail:JSON.stringify({action,cue,cursor:{instance}})}],tick)
  send(1,'play','line','sequence.0')
  send(2,'stop','bell','other')
  assert.deepEqual(said,[[line,5000]])
  send(3,'stop','line','sequence.0')
  assert.deepEqual(said.at(-1),['',0])
  // Another caption came in between, so the voice takes nothing away.
  send(4,'play','line','sequence.0')
  mixer.play('bell')
  send(5,'stop','line','sequence.0')
  assert.deepEqual(said.at(-1),['A bell',undefined])
  assert.deepEqual(['de-AT','de','en-GB','fr',''].map(lang=>words(line,lang)),['Ja','Ja','Yes','Yes','Yes'])
  assert.deepEqual([words('A bell','de'),words({fr:'Oui'},'de'),words(undefined)],['A bell','Oui',''])
}
{
  // A cutscene multiplies what the player has set, and leaves nothing behind.
  const mixer=new Mixer({},{volume:.5,music:.8,sound:true},'test',()=>{})
  const names=['music','ambient','effects','dialogue','ui'],set={},calls=[]
  const knob=name=>({gain:{setTargetAtTime:v=>{set[name]=v;calls.push(name)}}})
  mixer.ctx={currentTime:0};mixer.master=knob('master')
  mixer.bus=Object.fromEntries(names.map(n=>[n,knob(n)]));mixer.placed=Object.fromEntries(names.map(n=>[n,knob('placed.'+n)]))
  mixer.mix()
  assert.equal(calls.length,0)
  mixer.mix({music:.25,effects:2,master:.5})
  assert.deepEqual([set.master,set.music,set['placed.music'],set.effects,set.ui],[.25,.2,.2,2,1])
  const before=calls.length
  mixer.mix({music:.25,effects:2,master:.5})
  assert.equal(calls.length,before)
  mixer.prefs.sound=false;mixer.levels()
  assert.equal(set.master,0)
  mixer.prefs.sound=true;mixer.mix()
  assert.deepEqual([set.master,set.music,set.effects],[.5,.8,1])
}

console.log('PASS >3600s FLAC with 65535 block size, >4 ambient beds, and relaxed audio limits')
