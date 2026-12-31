// Compare the actual compiled playback against the independent cooked samples.
// The PCM reference takes different callback sizes and the same mix path.
import assert from 'node:assert/strict'
import {capture, power, send, play} from '../runtime/sound-player.mjs'
import {SoundPlayer, device, recording, inspect, media} from '../runtime/sound-recording.mjs'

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
// Reference RFC 9639 FLAC encoder (2048-frame blocks + SEEKTABLE) to verify
// lossless FLAC streaming, random seeking, cues, and cursors in the native player and its Wasm export.
const CRC8_TABLE=Uint8Array.from({length:256},(_,i)=>{
  let c=i;for(let b=0;b<8;b++)c=(c&0x80)?((c<<1)^7)&0xff:(c<<1)&0xff;return c
})
const CRC16_TABLE=Uint16Array.from({length:256},(_,i)=>{
  let c=i<<8;for(let b=0;b<8;b++)c=(c&0x8000)?((c<<1)^0x8005)&0xffff:(c<<1)&0xffff;return c
})
function crc8(bytes,start,end){
  let c=0
  for(let i=start;i<end;i++)c=CRC8_TABLE[c^bytes[i]]
  return c
}
function crc16(bytes,start,end){
  let c=0
  for(let i=start;i<end;i++)c=((c<<8)^CRC16_TABLE[((c>>8)^bytes[i])&0xff])&0xffff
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
      acc=(acc<<width)|(val&((1<<width)-1))
      bits+=width
      while(bits>=8){bits-=8;bytes.push((acc>>>bits)&0xff)}
      acc&=(1<<bits)-1
    }
    const writeSigned=(val,width)=>{
      const mask=(1<<width)-1
      writeBits(val&mask,width)
    }
    const writeUnary=q=>{
      let rem=q
      while(rem>=8){writeBits(0,8);rem-=8}
      writeBits(1,rem+1)
    }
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
      const data=sf.data,first=data[0]
      let allSame=true
      for(let i=1;i<count;i++)if(data[i]!==first){allSame=false;break}
      if(allSame){
        writeBits(0,8);writeSigned(first,sf.bps)
      }else if(count>=4){
        // FIXED order 1 with Rice2 partition order 0.
        writeBits((9<<1),8)
        writeSigned(first,sf.bps)
        writeBits(1,2) // RICE2
        writeBits(0,4) // partition order 0
        const res=new Int32Array(count-1)
        let sumAbs=0
        for(let i=0;i<count-1;i++){const r=data[i+1]-data[i];res[i]=r;sumAbs+=r<0?-r:r}
        const avg=sumAbs/Math.max(1,count-1)
        const k=Math.max(0,Math.min(18,Math.ceil(Math.log2(avg+1))))
        writeBits(k,5)
        const mask=(1<<k)-1
        for(let i=0;i<count-1;i++){
          const r=res[i]
          const u=r>=0?(r<<1):((-r)<<1)-1
          writeUnary(u>>>k)
          if(k)writeBits(u&mask,k)
        }
      }else{
        writeBits(1<<1,8) // VERBATIM
        for(let i=0;i<count;i++)writeSigned(data[i],sf.bps)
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

function compare(label,pcm,ref) {
  assert.equal(pcm.length,ref.length,label)
  for(let i=0;i<pcm.length;i++) {
    if(Math.abs(pcm[i]-ref[i])>1e-6) assert.fail(`${label} at ${i} got ${pcm[i]}, expected ${ref[i]}`)
  }
}

function pair(rate,bytes,decoded,options,exercise) {
  const length=decoded[0].length
  const ref=media(rate,decoded.length,length,{samples:decoded})
  const stream=recording(bytes,{},options)
  try {
    const source=recording(ref,{},options)
    try {
      const report=inspect(stream)
      assert.equal(report.streams.length,1)
      const [info]=report.streams
      assert.deepEqual([info.rate,info.channels,info.frames],[rate,decoded.length,length])
      assert.equal(report.streamBytes,bytes.byteLength)
      assert.ok(report.windowBytes<=Math.min(rate*3,length)*decoded.length*4)
      const both=command=>{for (const d of [stream,source])send(d,command)}
      const read=(title,count,live=true)=>{
        const pcm=capture(stream,count,509)
        const control=capture(source,count,1024)
        compare(title,pcm,control)
        if(live)assert.ok(power(pcm,0)>0,title+' was silent')
        return pcm
      }
      exercise(both,read)
    } finally {source.free()}
  } finally {stream.free()}
}

const playCue={op:'play',cue:'line'}
function refuse(bytes) {
  assert.throws(()=>{const d=recording(bytes);d.free()})
}

// The same eight codes the engine's own test steps through.
{
  const file=Buffer.from(cook(8000,[new Int16Array(2041)]).bytes)
  file.writeInt16LE(-3,60);file[62]=5
  file.set([7|15<<4,0|8<<4,4|3<<4,12|1<<4],64)
  const expected=Float32Array.from([-3,19,-27,-21,-27,23,69,13,35],x=>x/32768)
  const first=recording(file)
  const control=recording(media(8000,1,2041,{samples:[Float32Array.from({length:2041},(_,i)=>expected[i]??0)]}))
  try {
    for(const d of [first,control])send(d,playCue)
    const actual=capture(first,4096), ref=capture(control,4096)
    const onset=actual.findIndex(x=>x!==0)
    assert.ok(onset>=0)
    compare('eight codes',actual.subarray(0,onset+84),ref.subarray(0,onset+84))
  } finally {control.free();first.free()}
}

for (const [cookFile, matrix] of [
  [cook,[[48000,2,150000],[44100,1,2041],[22050,2,4083],[8000,1,1],[96000,2,70]]],
  [cookFlac,[[48000,2,6500],[44100,1,2048],[22050,2,2049],[8000,1,1],[48000,2,150000]]],
]) {
  for(const [rate,channels,frames] of matrix) {
    const {bytes,decoded}=cookFile(rate,song(rate,frames,channels))
    const name=[cookFile.name,rate,channels,frames].join('/')
    const count=Math.ceil(48000*frames/rate)
    pair(rate,bytes,decoded,{},(both,read)=>{
      both(playCue)
      const pcm=read(name+' finite',count+8192,frames>1)
      assert.ok(pcm.subarray(-512).every(x=>Math.abs(x)<1e-5),name+' did not end')
    })
    pair(rate,bytes,decoded,{base:{music:{file:'one',gain:0.72}},tick:0},(_both,read)=>{
      read(name+' loop',Math.max(8192,count*2+401),frames>1)
    })
    if(cookFile===cookFlac){
      const bad=new Uint8Array(bytes.slice(0))
      bad[bad.length-1]^=0xff
      refuse(bad)
    }
  }
}

// Truncation, invalid format fields, and random body damage.
{
  const {bytes}=cook(16000,song(16000,5000,2))
  const pcm=Buffer.alloc(48);pcm.write('RIFF');pcm.writeUInt32LE(40,4);pcm.write('WAVEfmt ',8);pcm.writeUInt16LE(1,20)
  refuse(pcm)
  refuse(new ArrayBuffer(12))
  const edit=(at,value)=>{const copy=new Uint8Array(bytes.slice(0));copy[at]=value;return copy.buffer}
  for(const bad of [bytes.slice(0,60),bytes.slice(0,-1),edit(22,3),edit(25,0),edit(32,1),edit(34,8),edit(38,0),
    edit(40,0),edit(44,8),edit(50,1),edit(52,0),edit(57,0),edit(4,0)])
    refuse(bad)
  // Check every independently seekable channel, including the partial tail.
  const heads = [60,64,2108,2112,4156,4160]
  assert.equal(bytes.byteLength,60+3*2048)
  for(const at of heads){
    const valid = recording(edit(at+2,88))
    valid.free()
    for(const bad of [edit(at+2,89),edit(at+2,255),edit(at+3,1)])refuse(bad)
  }
  let declined=0
  let seed=0x2545f491
  const next=()=>(seed=(Math.imul(seed,1664525)+1013904223)>>>0)
  const rounds=64
  for(let round=0;round<rounds;round++){
    const copy=new Uint8Array(bytes.slice(0))
    for(let i=0;i<8;i++)copy[60+next()%(copy.length-60)]=next()&255
    const start=next()%5000
    if(heads.some(at=>copy[at+2]>88 || copy[at+3]!==0)) {
      refuse(copy)
      declined++
    }
    else {
      const d=recording(copy)
      try {
        send(d,playCue)
        // 16 kHz source at the 48 kHz device rate.
        capture(d,start*3)
        for(const v of capture(d,6000))assert.ok(Math.abs(v)<=1)
      } finally {d.free()}
    }
  }
  assert.ok(declined>0&&declined<rounds)
}

for(const encode of [cook,cookFlac]){
  const rate=48000,frames=rate*4
  const {bytes,decoded}=encode(rate,song(rate,frames,1))
  pair(rate,bytes,decoded,{base:{music:{file:'one',pitch:1.25}},tick:129},(both,read)=>{
    read('late join and pitched loop',rate*6)
    both({op:'scene',phase:'menu',tick:129})
    const stopped=read('stop',rate,false)
    assert.ok(stopped.subarray(-512).every(x=>Math.abs(x)<1e-5))
  })
  pair(rate,bytes,decoded,{},(both,read)=>{
    const cursor=(revision,sourceSample,rateScale,tick)=>{
      const row={instance:'narr1',cue:'line',playing:true,generation:1,revision,tick,
        sourceSample,sourceFraction:0,sourceRate:rate,frames,rate:rateScale,loop:false,bus:'dialogue',gain:1}
      both({op:'state',tick,state:{soundCursors:{narr1:row}},events:[]})
    }
    cursor(1,25000,1,0)
    read('first cursor',9600)
    cursor(2,90000,1.25,12)
    read('revised cursor',rate*2)
  })
}

// Long FLAC with maximum blocks, seek into a variable, known constant block.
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
  const sampleAt=rate*3650
  const expected=blockVal(Math.floor(sampleAt/bf))/32768
  const base={music:{file:'one'}}
  const d=recording(longFlac,{}, {base,tick:3650*60})
  const ref=recording(media(rate,1,rate,{samples:[new Float32Array(rate).fill(expected)]}),{},{base})
  try {
    assert.equal(inspect(d).streams[0].frames,frames)
    const pcm=capture(d,4096)
    assert.ok(power(pcm,0)>0)
    compare('one-hour seek',pcm,capture(ref,4096))
  } finally {ref.free();d.free()}
}

console.log('Compiled playback passed ADPCM and FLAC stream, loop, seek, corruption and timing checks')
