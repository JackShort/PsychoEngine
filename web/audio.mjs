// Local Web Audio graph. The simulation timestamps cues, the audio clock plays
// them, and seeking resets both. No device handle crosses the worker boundary.
const clamp=(v,min=0,max=1)=>Math.max(min,Math.min(max,Number(v)||0))
const vector=v=>Array.isArray(v)&&v.length===3&&v.every(Number.isFinite)
const options=v=>typeof v==='string'?{preset:v}:v||{}
const buses=['music','ambient','effects','dialogue','ui']
const toHz=n=>440*Math.pow(2,(n-69)/12)
const tone=(wave,hz,end,duration,gain,start=0,attack=.005,pan=0)=>({wave,hz,end,duration,gain,start,attack,pan})
const sine=(...args)=>tone('sine',...args)
const tri=(...args)=>tone('triangle',...args)
const air=(hz,end,duration,gain,start=0,q=.95,attack=.003)=>({...tone('noise',hz,end,duration,gain,start,attack),q})
const notes=(pitches,step=.095,power=.17)=>pitches.flatMap((n,i)=>{
  const f=toHz(n)
  return [sine(f,f*.998,1.25,power,i*step,.008,(i%3-1)*.21),sine(f*2.007,f*2,.49,power*.27,i*step,.013)]
})
const presets={
  zap:[tri(928,91,.24,.18),sine(2050,222,.153,.14),air(5200,440,.09,.24)],
  burst:[air(2900,220,.25,.5),sine(192,56,.27,.44),air(600,100,.4,.36,.03)],
  impact:[sine(198,42,.34,.4),air(374,183,.285,.54),air(3120,690,.081,.28)],
  boom:[air(980,129,1.52,.67),sine(104,27,1.15,.46),air(4260,230,.35,.42),air(346,110,1.43,.31,.186)],
  boost:[tri(64,132,.86,.17,0,.081),sine(123,246,.74,.12,0,.13),air(251,2330,1.12,.38,0,.72,.19)],
  charge:[tri(126,620,.91,.14,0,.45),sine(304,1230,.82,.1,0,.31),air(633,2360,.8,.18,0,2,.43)],
  shield:[sine(670,310,.44,.18),sine(1000,344,.59,.12),air(1600,318,.27,.2,0,4)],
  warning:[tri(675,617,.25,.14),tri(675,617,.25,.14,.24)],
  beep:[sine(748,785,.184,.16)],
  ping:[sine(1030,1030,.55,.15),sine(2055,2055,.2,.041)],
  pickup:notes([76,81],.07,.127),
  chime:notes([74,81,85]),
  bell:[sine(522,521,2.55,.18),sine(1048,1048,1.82,.1),sine(1422,1420,1.05,.056),sine(2210,2210,.7,.03)],
  score:notes([65,72,77,81],.086),
  win:notes([57,64,69,73,76],.145,.2),
  lose:notes([55,51,48],.23,.21),
  bounce:[sine(181,93,.24,.52,0,.002),sine(354,218,.155,.19),air(1885,380,.109,.39),air(340,260,.17,.45,.015,3.4)],
  swish:[air(4390,1630,.26,.34,0,.86,.029),air(5610,2206,.33,.28,.078),air(2240,990,.12,.2,.153)],
  rim:[sine(496,491,.26,.17),sine(812,807,.44,.1),sine(1553,1551,.32,.076),air(5200,2400,.082,.36)],
  squeak:[sine(1427,2321,.14,.108),sine(2192,1818,.126,.09,.071),air(3340,4620,.11,.14,0,3)],
  step:[sine(124,49,.13,.19),air(509,276,.152,.32),air(2188,993,.13,.13,.042)],
  breath:[air(544,2065,.89,.19,0,.79,.27),air(1184,410,1.14,.17,.62,.64,.18)],
  heartbeat:[sine(92,43,.274,.33),sine(78,39,.329,.32,.177),air(278,115,.135,.13)],
  creak:[tri(229,461,1.21,.095,0,.14),air(522,1403,.91,.16,0,7,.08),tri(580,193,.81,.08,.34,.048)],
  door:[air(353,100,.56,.34),sine(115,52,.467,.32),air(1992,836,.132,.26,.063)],
  knock:[sine(221,117,.22,.29),air(430,194,.164,.37),sine(887,616,.068,.065)],
  click:[air(3430,1532,.067,.168),sine(582,476,.091,.069)],
  rumble:[air(132,69,2.69,.51,0,1.2,.48),sine(55,32,2.54,.24,0,.28),air(264,109,2.29,.36,.37,.35)],
  whoosh:[air(1823,288,.43,.42,0,1.14,.11),air(530,191,.62,.32,.06,.56,.112)],
  rustle:[air(4310,2100,.29,.13),air(3290,1700,.22,.14,.099),air(3010,3890,.203,.11,.178)]
}
// Texture layers are [source, centre Hz, gain, pan, movement Hz, modulation depth].
const textures={
  wind:[['noise',215,.24,-.32,.091,.54],['noise',716,.112,.42,.136,.48],['noise',1335,.034,-.62,.28,.28]],
  rain:[['noise',260,.21,-.18,.045,.22],['noise',1765,.137,.38,.097,.22],['noise',5414,.081,-.57,.21,.15]],
  hum:[['sine',45,.093,-.18,.164,.012],['sine',90.22,.048,.21,.087,.009],['noise',284,.192,.04,.184,.38],['noise',947,.056,-.4,.23,.22]],
  crowd:[['noise',542,.32,-.48,.37,.14],['noise',784,.31,.42,.62,.16],['noise',1544,.129,-.16,1.26,.24],['noise',2676,.056,.63,1.75,.27]]
}
const scores={
  pulse:{bpm:111,roots:[38,34,41,36],motif:[12,null,19,24,null,19,26,null]},
  groove:{bpm:94,roots:[41,43,38,36],motif:[19,null,22,null,26,24,null,15]},
  cinematic:{bpm:76,roots:[38,34,41,36,38,41,43,36],motif:[12,null,19,null,26,null,24,19]},
  tension:{bpm:58,roots:[32,32,31,29,28,32,31,27],motif:[19,null,null,null,null,25,null,null]}
}
function scoreStep(style,beat,tension,transpose){
  const {roots,motif}=scores[style]
  const step=beat%8,bar=Math.floor(beat/8)
  const root=roots[bar%roots.length]+transpose
  const out=[]
  const soft=style==='cinematic'||style==='tension'
  const odd=style==='tension',shuffle=style==='groove'
  if(!step||(!soft&&step===4)){
    const intervals=odd?[0,7,12,13]:[0,7,12,bar%4===1?16:15]
    intervals.forEach((n,i)=>{
      const f=toHz(root+12+n)
      out.push(tri(f,f*(1+(i%2?1:-1)*.003),soft?5.6:1.93,.056-i*.009,i*.017,soft?1.1:.12,i*.34-.5))
    })
  }
  const p=motif[(step+(bar%2?4:0))%8]
  if(p!=null&&(!odd||bar%2===1||step===0)){
    const f=toHz(root+12+p)
    out.push(sine(f,f,soft?2.3:.84,odd?.035:.092,shuffle&&step%2?.033:0,.012,step*.079-.29))
    out.push(sine(f*2.003,f*2,soft?1.4:.64,.025,0,.005,-.32))
  }
  if(!soft){
    const kick=shuffle?[0,3,5]:[0,4]
    if(kick.includes(step)||step===7&&tension>.68)out.push(sine(152,42,.34,.32),air(460,194,.123,.27))
    if([2,6].includes(step))out.push(air(2446,941,.21,.21),sine(217,126,.172,.094))
    if(step%2||tension>.46)out.push(air(8252,5817,.115,.073+tension*.041,shuffle?.026:0))
    if([0,3,4,6].includes(step)){
      const f=toHz(root+(step===6?7:0))
      out.push(tri(f*1.01,f,.54,.113),sine(f,f,.42,.091))
    }
  }else if(tension>.21&&[0,4].includes(step)){
    out.push(sine(117,43,.49,.24*tension),air(276,92,.45,.25*tension))
  }
  return out
}

// Metres a sound may be away from where the level opened, as `world::audio::REACH`.
export const REACH=1e7
// Sound events count from where a streamed level opened, while its frame moves
// on. This is a camera of the current frame there. `carried` marks a cut that
// comes from such a move alone, which the listener doesn't notice. With `cut`
// the listener jumps in any case, as in the first tick.
export function heard(camera,frame){
  if(!frame||!vector(camera?.eye))return camera
  const at=p=>vector(p)?p.map((v,i)=>v+frame.offset[i]):p
  return {...camera,eye:at(camera.eye),target:at(camera.target),cut:!!(frame.cut||camera.cut&&!frame.carried)}
}
export function spatial(at,camera,range=20){
  if(!vector(at)||!vector(camera?.eye)||!vector(camera.target))return {pan:0,gain:1,hz:20000}
  const [x,y,z]=at.map((v,i)=>v-camera.eye[i])
  // Match the renderer's look basis, including vertical cameras and roll.
  const unit=v=>{const length=Math.hypot(...v)||1;return v.map(n=>n/length)}
  const cross=([a,b,c],[d,e,f])=>[b*f-c*e,c*d-a*f,a*e-b*d]
  const forward=unit(camera.target.map((v,i)=>v-camera.eye[i]))
  const pole=vector(camera.up)?camera.up:Math.abs(forward[1])>.99995?[0,0,-1]:[0,1,0]
  const right=unit(cross(forward,pole))
  const up=cross(right,forward)
  const distance=Math.hypot(x,y,z)
  const dot=v=>(x*v[0]+y*v[1]+z*v[2])/Math.max(.001,distance)
  const angle=camera.roll||0
  const pan=clamp(dot(right)*Math.cos(angle)+dot(up)*Math.sin(angle),-.97,.97)
  const behind=clamp(-dot(forward))
  const gain=1/(1+Math.pow(distance/Math.max(.1,range),2))
  return {pan,gain:gain*(1-.14*behind),hz:1300+17400*Math.sqrt(gain)*(1-.78*behind)}
}

const MAX_VOICES=4096
const UNLIMITED=Number.MAX_SAFE_INTEGER
const sourceId=id=>typeof id==='string'&&/^[A-Za-z0-9][\w.-]{0,95}$/.test(id)
const overBudget=reason=>Error(`Audio budget exceeded: ${reason} (raise the audio limits in game.budgets.assets)`)
export async function sealedSample(manifest,id,limit){
  if(!sourceId(id))throw Error('Invalid audio asset identity')
  const name='audio/'+id+'.wav'
  const entry=manifest.files?.[name]
  if(!(entry?.bytes>0))throw Error('Missing audio')
  if(entry.bytes>limit)throw overBudget(`${entry.bytes} bytes, limit ${limit}`)
  const res=await fetch(new URL(name,import.meta.url),{mode:'same-origin',redirect:'error'})
  if(!res.ok)throw Error('Audio unavailable')
  const bytes=await res.arrayBuffer()
  if(bytes.byteLength!==entry.bytes)throw Error('Audio length mismatch')
  const hash=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))
  if([...hash].map(n=>n.toString(16).padStart(2,'0')).join('')!==entry.sha256)throw Error('Audio digest mismatch')
  return bytes
}
// The cooker accepts little-endian PCM16 RIFF. Keep its original frame
// count and rate. decodeAudioData would resample to the context clock and
// can drop a frame on a loop boundary before playback even starts.
export function decodePcm(bytes,remaining=UNLIMITED,seconds=UNLIMITED){
  if(!Number.isSafeInteger(remaining)||bytes.byteLength<12)throw Error('Invalid PCM size or budget')
  const d=new DataView(bytes),u16=i=>d.getUint16(i,true),u32=i=>d.getUint32(i,true)
  const end=u32(4)+8
  if(d.getUint32(0)!==0x52494646||d.getUint32(8)!==0x57415645||end>d.byteLength)
    throw Error('Expected RIFF/WAVE')
  let channels,rate,start,size
  for(let p=12;p+8<=end;){
    const tag=d.getUint32(p),n=u32(p+4)
    p+=8
    if(n>end-p)throw Error('Truncated WAV chunk')
    if(tag===0x666d7420){
      if(channels!=null||n<16||u16(p)!==1||u16(p+14)!==16)throw Error('Expected a single PCM16 format')
      channels=u16(p+2)
      rate=u32(p+4)
      if(channels<1||channels>2||u16(p+12)!==2*channels||rate<8000||rate>96000)
        throw Error('Invalid PCM format')
    }else if(tag===0x64617461){
      if(start!=null)throw Error('Multiple PCM data chunks')
      start=p
      size=n
    }
    p+=n+(n&1)
  }
  const length=size/(2*channels)
  if(!Number.isInteger(length)||length<1)throw Error('Invalid PCM frame count')
  if(length>seconds*rate)throw overBudget(`${length/rate} seconds, limit ${seconds}`)
  if(size*2>remaining)throw overBudget(`${size*2} decoded bytes, ${remaining} left`)
  const data=new AudioBuffer({numberOfChannels:channels,length,sampleRate:rate})
  for(let ch=0;ch<channels;ch++){
    const out=data.getChannelData(ch)
    for(let i=0,j=start+2*ch;i<length;i++,j+=2*channels)out[i]=d.getInt16(j,true)/32768
  }
  return data
}

// A music-length recording is cooked as IMA ADPCM (2041-frame blocks) or
// lossless RFC 9639 FLAC with a SEEKTABLE (2048-frame blocks). Each block
// decodes alone, so the file stays encoded in memory and only the active
// window is decoded at the original sample rate.
const BLOCK=2041
const STEPS=[7,8,9,10,11,12,13,14,16,17,19,21,23,25,28,31,34,37,41,45,50,55,60,66,73,80,88,97,107,118,130,143,
  157,173,190,209,230,253,279,307,337,371,408,449,494,544,598,658,724,796,876,963,1060,1166,1282,1411,1552,1707,
  1878,2066,2272,2499,2749,3024,3327,3660,4026,4428,4871,5358,5894,6484,7132,7845,8630,9493,10442,11487,12635,
  13899,15289,16818,18500,20350,22385,24623,27086,29794,32767]
const MOVES=[-1,-1,-1,-1,2,4,6,8]
function flacCrc8(bytes,start,end){
  let crc=0
  for(let i=start;i<end;i++){
    crc^=bytes[i]
    for(let b=0;b<8;b++)crc=(crc&0x80)?((crc<<1)^0x07)&0xFF:(crc<<1)&0xFF
  }
  return crc
}
function flacCrc16(bytes,start,end){
  let crc=0
  for(let i=start;i<end;i++){
    crc^=bytes[i]<<8
    for(let b=0;b<8;b++)crc=(crc&0x8000)?((crc<<1)^0x8005)&0xFFFF:(crc<<1)&0xFFFF
  }
  return crc
}
function flacUtf8(bytes,state){
  if(state.pos>=state.end)throw Error('Truncated FLAC frame number')
  const first=bytes[state.pos++]
  if(first<0x80)return first
  let extra=0
  for(let mask=0x80;mask&&(first&mask);mask>>=1)extra++
  if(extra<2||extra>7)throw Error('Invalid FLAC UTF-8 frame number')
  let val=extra===7?0:(first&((1<<(7-extra))-1))
  for(let i=1;i<extra;i++){
    if(state.pos>=state.end)throw Error('Truncated FLAC frame number')
    const b=bytes[state.pos++]
    if((b&0xC0)!==0x80)throw Error('Invalid FLAC UTF-8 continuation')
    val=val*64+(b&0x3F)
  }
  return val
}
function flacInfo(bytes){
  const u8=new Uint8Array(bytes),d=new DataView(bytes)
  if(d.byteLength<42)throw Error('Truncated FLAC stream header')
  let pos=4,info=null,seekpoints=null,seen=0
  while(true){
    if(pos+4>d.byteLength||++seen>256)throw Error('Invalid FLAC metadata')
    const h=u8[pos],last=!!(h&0x80),kind=h&0x7F
    const len=(u8[pos+1]<<16)|(u8[pos+2]<<8)|u8[pos+3]
    pos+=4
    if(pos+len>d.byteLength)throw Error('Truncated FLAC metadata')
    if(kind===0){
      if(info||len!==34)throw Error('Invalid FLAC STREAMINFO')
      const minBs=d.getUint16(pos,false),maxBs=d.getUint16(pos+2,false)
      const hi=d.getUint32(pos+10,false),lo=d.getUint32(pos+14,false)
      const rate=(hi>>>12)&0xFFFFF
      const channels=((hi>>>9)&7)+1
      const bps=((hi>>>4)&31)+1
      const frames=(hi&0xF)*4294967296+lo
      if(minBs<16||minBs!==maxBs||maxBs>65535||rate<8000||rate>96000||channels<1||channels>2||bps!==16||frames<1)
        throw Error('Unsupported FLAC stream layout')
      info={channels,rate,frames,blockFrames:maxBs}
    }else if(kind===3){
      if(seekpoints||len%18!==0)throw Error('Invalid FLAC SEEKTABLE')
      const count=len/18
      seekpoints=[]
      for(let i=0,p=pos;i<count;i++,p+=18){
        const sample=d.getUint32(p,false)*4294967296+d.getUint32(p+4,false)
        const offset=d.getUint32(p+8,false)*4294967296+d.getUint32(p+12,false)
        const samples=d.getUint16(p+16,false)
        seekpoints.push([sample,offset,samples])
      }
    }else if(kind===127)throw Error('Invalid FLAC metadata')
    pos+=len
    if(last)break
  }
  if(!info||!seekpoints||pos>=d.byteLength)throw Error('Missing FLAC stream data')
  const blocks=Math.ceil(info.frames/info.blockFrames)
  if(seekpoints.length!==blocks)throw Error('FLAC seektable length mismatch')
  const offsets=new Uint32Array(blocks+1)
  let prevEnd=pos
  for(let i=0;i<blocks;i++){
    const [sample,rel,count]=seekpoints[i]
    const expSample=i*info.blockFrames
    const expCount=Math.min(info.blockFrames,info.frames-expSample)
    const abs=pos+rel
    if(sample!==expSample||count!==expCount||abs<prevEnd||abs>=d.byteLength||(i===0&&rel!==0))
      throw Error('Invalid FLAC seektable entry')
    offsets[i]=abs
    prevEnd=abs+1
  }
  offsets[blocks]=d.byteLength
  for(let i=0;i<blocks;i++){
    const a=offsets[i],b=offsets[i+1]
    if(b-a<8||u8[a]!==0xFF||u8[a+1]!==0xF8)throw Error('Invalid FLAC frame sync')
    const bsCode=u8[a+2]>>4,srCode=u8[a+2]&0xF,chAssign=u8[a+3]>>4,ssCode=(u8[a+3]>>1)&7
    if((u8[a+3]&1)!==0||ssCode!==4)throw Error('Unsupported FLAC frame format')
    if(info.channels===1?chAssign!==0:!(chAssign===1||chAssign===8||chAssign===9||chAssign===10))
      throw Error('Invalid FLAC channel assignment')
    const st={pos:a+4,end:b}
    if(flacUtf8(u8,st)!==i)throw Error('FLAC frame number mismatch')
    if(bsCode===6)st.pos+=1;else if(bsCode===7)st.pos+=2;else if(bsCode===0)throw Error('Invalid FLAC block size')
    if(srCode===12)st.pos+=1;else if(srCode===13||srCode===14)st.pos+=2;else if(srCode===15)throw Error('Invalid FLAC rate')
    if(st.pos+3>b||flacCrc8(u8,a,st.pos)!==u8[st.pos])throw Error('FLAC header CRC mismatch')
    if(flacCrc16(u8,a,b-2)!==((u8[b-2]<<8)|u8[b-1]))throw Error('FLAC frame CRC mismatch')
  }
  return {codec:'flac',data:u8,channels:info.channels,rate:info.rate,frames:info.frames,
    blockFrames:info.blockFrames,offsets,window:Math.min(info.frames,info.rate*3)*info.channels*4}
}
function decodeFlacBlock(s,index,out){
  const u8=s.data,a=s.offsets[index],b=s.offsets[index+1]
  const bsCode=u8[a+2]>>4,srCode=u8[a+2]&0xF,chAssign=u8[a+3]>>4
  const st={pos:a+4,end:b}
  flacUtf8(u8,st)
  let n
  if(bsCode===1)n=192
  else if(bsCode>=2&&bsCode<=5)n=576<<(bsCode-2)
  else if(bsCode===6)n=u8[st.pos++]+1
  else if(bsCode===7){n=((u8[st.pos]<<8)|u8[st.pos+1])+1;st.pos+=2}
  else n=256<<(bsCode-8)
  if(srCode===12)st.pos+=1;else if(srCode===13||srCode===14)st.pos+=2
  st.pos+=1 // CRC-8
  let byte=st.pos,bit=0
  const end=b-2
  const readBits=count=>{
    let val=0
    while(count>0){
      const avail=8-bit,take=count<avail?count:avail
      val=val*(1<<take)+((u8[byte]>>(avail-take))&((1<<take)-1))
      bit+=take
      if(bit===8){bit=0;byte++}
      count-=take
    }
    return val
  }
  const readSigned=count=>{
    if(!count)return 0
    const raw=readBits(count)
    const sign=1<<(count-1)
    return raw>=sign?raw-sign*2:raw
  }
  const readUnary=()=>{
    let zeros=0
    while(byte<end){
      const avail=8-bit,masked=u8[byte]&((1<<avail)-1)
      if(masked){
        let lead=0
        for(let m=1<<(avail-1);m&&!(masked&m);m>>=1)lead++
        zeros+=lead
        bit+=lead+1
        if(bit===8){bit=0;byte++}
        return zeros
      }
      zeros+=avail;bit=0;byte++
    }
    throw Error('Truncated FLAC unary code')
  }
  const decodeResidual=(dst,order)=>{
    const method=readBits(2),paramBits=method?5:4,escape=method?31:15
    const po=readBits(4),parts=1<<po,partLen=n>>po
    let cur=order
    for(let p=0;p<parts;p++){
      const count=p===0?partLen-order:partLen
      const param=readBits(paramBits)
      if(param===escape){
        const rawBits=readBits(5)
        for(let i=0;i<count;i++)dst[cur++]=readSigned(rawBits)
      }else{
        const mult=Math.pow(2,param)
        for(let i=0;i<count;i++){
          const q=readUnary(),rem=param?readBits(param):0
          const u=q*mult+rem
          dst[cur++]=(u&1)?-Math.floor(u/2)-1:Math.floor(u/2)
        }
      }
    }
  }
  const decodeSubframe=bps=>{
    const h=readBits(8),kind=(h>>1)&0x3F
    let wasted=0
    if(h&1){wasted=readUnary()+1;bps-=wasted}
    const dst=new Int32Array(n)
    if(kind===0){
      dst.fill(readSigned(bps))
    }else if(kind===1){
      for(let i=0;i<n;i++)dst[i]=readSigned(bps)
    }else if(kind>=8&&kind<=12){
      const order=kind-8
      for(let i=0;i<order;i++)dst[i]=readSigned(bps)
      decodeResidual(dst,order)
      for(let i=order;i<n;i++){
        let pred=0
        if(order===1)pred=dst[i-1]
        else if(order===2)pred=2*dst[i-1]-dst[i-2]
        else if(order===3)pred=3*dst[i-1]-3*dst[i-2]+dst[i-3]
        else if(order===4)pred=4*dst[i-1]-6*dst[i-2]+4*dst[i-3]-dst[i-4]
        dst[i]+=pred
      }
    }else if(kind>=32){
      const order=kind-31
      for(let i=0;i<order;i++)dst[i]=readSigned(bps)
      const prec=readBits(4)+1,shift=readSigned(5)
      const coeffs=new Int32Array(order)
      for(let j=0;j<order;j++)coeffs[j]=readSigned(prec)
      decodeResidual(dst,order)
      const div=Math.pow(2,shift)
      for(let i=order;i<n;i++){
        let sum=0
        for(let j=0;j<order;j++)sum+=coeffs[j]*dst[i-1-j]
        dst[i]+=Math.floor(sum/div)
      }
    }
    if(wasted)for(let i=0;i<n;i++)dst[i]<<=wasted
    return dst
  }
  const chCount=s.channels,chData=[]
  for(let c=0;c<chCount;c++){
    const side=(chAssign===8&&c===1)||(chAssign===9&&c===0)||(chAssign===10&&c===1)
    chData.push(decodeSubframe(side?17:16))
  }
  if(chCount===1){
    const o=out[0],src=chData[0]
    for(let i=0;i<n;i++)o[i]=Math.max(-32768,Math.min(32767,src[i]))/32768
  }else{
    const o0=out[0],o1=out[1],a0=chData[0],a1=chData[1]
    for(let i=0;i<n;i++){
      const x=a0[i],y=a1[i]
      let l,r
      if(chAssign===1){l=x;r=y}
      else if(chAssign===8){l=x;r=x-y}
      else if(chAssign===9){l=x+y;r=y}
      else{const mid=x*2+(y&1);l=Math.floor((mid+y)/2);r=Math.floor((mid-y)/2)}
      o0[i]=Math.max(-32768,Math.min(32767,l))/32768
      o1[i]=Math.max(-32768,Math.min(32767,r))/32768
    }
  }
  return n
}
// Null for PCM. Only the exact IMA-ADPCM or FLAC layout the cooker writes is a stream.
export function streamInfo(bytes){
  const d=new DataView(bytes),u16=i=>d.getUint16(i,true),u32=i=>d.getUint32(i,true)
  if(d.byteLength>=4&&d.getUint32(0)===0x664c6143)return flacInfo(bytes)
  if(d.byteLength<24||d.getUint32(0)!==0x52494646||d.getUint32(8)!==0x57415645||
     d.getUint32(12)!==0x666d7420||u16(20)!==0x11)return null
  if(d.byteLength<=60)throw Error('Invalid stream size')
  const channels=u16(22),rate=u32(24),frames=u32(48),size=u32(56)
  if(u32(16)!==20||channels<1||channels>2||rate<8000||rate>96000||u16(32)!==1024*channels||u16(34)!==4||
     u16(36)!==2||u16(38)!==BLOCK||d.getUint32(40)!==0x66616374||u32(44)!==4||d.getUint32(52)!==0x64617461)
    throw Error('Unsupported stream layout')
  if(frames<1||size!==Math.ceil(frames/BLOCK)*1024*channels||d.byteLength!==60+size||u32(4)+8!==d.byteLength)
    throw Error('Stream length mismatch')
  // Each independently seekable channel starts with a predictor, step
  // index and reserved byte. Check the entire recording before scheduling.
  for(let base=60;base<d.byteLength;base+=1024*channels){
    for(let c=0;c<channels;c++){
      const at=base+4*c
      if(d.getUint8(at+2)>88||d.getUint8(at+3)!==0)throw Error('Invalid ADPCM block header in stream')
    }
  }
  return {codec:'ima-adpcm',data:new Uint8Array(bytes),channels,rate,frames,blockFrames:BLOCK,
    window:Math.min(frames,rate*3)*channels*4}
}
// `count` frames from frame `start` as one Float32Array per channel. When
// `loop` is true (default), the position wraps across the loop seam.
export function streamFrames(s,start,count,loop=true){
  const n=s.channels,d=s.data,bf=s.blockFrames||BLOCK
  const out=Array.from({length:n},()=>new Float32Array(count))
  const block=Array.from({length:n},()=>new Float32Array(bf))
  let at=loop?((start%s.frames)+s.frames)%s.frames:start
  for(let done=0;done<count;){
    if(!loop&&at>=s.frames)break
    const index=Math.floor(at/bf)
    let blockLen
    if(s.codec==='flac'){
      blockLen=decodeFlacBlock(s,index,block)
    }else{
      const base=60+index*1024*n
      for(let c=0;c<n;c++){
        const o=block[c],head=base+4*c
        let p=(d[head]|d[head+1]<<8)<<16>>16,step=Math.min(88,d[head+2]),k=0
        o[k++]=p/32768
        for(let i=base+4*n+4*c;k<BLOCK;i+=4*n){
          for(let j=0;j<4;j++){
            for(let code=d[i+j],half=0;half<2;half++,code>>=4){
              const size=STEPS[step]
              let delta=size>>3
              if(code&4)delta+=size
              if(code&2)delta+=size>>1
              if(code&1)delta+=size>>2
              p=code&8?Math.max(-32768,p-delta):Math.min(32767,p+delta)
              step=Math.max(0,Math.min(88,step+MOVES[code&7]))
              o[k++]=p/32768
            }
          }
        }
      }
      blockLen=Math.min(BLOCK,s.frames-index*BLOCK)
    }
    const from=at-index*bf,take=Math.min(count-done,blockLen-from)
    for(let c=0;c<n;c++)out[c].set(block[c].subarray(from,from+take),done)
    done+=take
    at=loop?(at+take)%s.frames:at+take
  }
  return out
}

export function audioConfig(base,overlay){
  if(!overlay)return base
  if(!base?.soundEvents&&!base?.voiceLimits&&(!base?.graphs||!Object.keys(base.graphs).length)){
    const files=Object.entries(base?.cues||{}).filter(([,def])=>typeof def?.file==='string')
    return files.length?{...overlay,cues:{...Object.fromEntries(files),...overlay.cues}}:overlay
  }
  return {...base,...overlay,cues:{...base.cues,...overlay.cues},graphs:{...base.graphs,...overlay.graphs}}
}

// A caption is a text, or one for each language. The player's native half picks in the same order.
export const words=(caption,lang='')=>{
  if(!caption||typeof caption!=='object')return String(caption??'')
  return caption[lang]??caption[lang.split('-')[0]]??caption.en??Object.values(caption)[0]??''
}

export class Mixer {
  constructor(config,prefs,build,caption,module,budgets){
    this.budgets=budgets
    this.config=config||{}
    this.prefs=prefs
    this.build=build
    this.caption=caption
    this.files=new Map()
    this.streams=new Map()
    this.errors=[]
    this.active=new Set()
    this.instances=new Map()
    this.virtual=new Map()
    this.virtualizations=this.promotions=this.stolen=0
    this.budget={tracked:clamp(config?.voiceLimits?.tracked??32,1,MAX_VOICES),active:clamp(config?.voiceLimits?.active??44,1,MAX_VOICES)}
    this.realignments=0
    this.history=[]
    this.scheduled=this.dropped=this.eventsSeen=this.late=this.duplicates=0
    this.phase='menu';this.tick=0;this.tension=0
    this.seen=new Set()
    this.lastCue=new Map()
    this.ambient=(Array.isArray(this.config.ambient)?this.config.ambient:[this.config.ambient]).map(options)
    this.music=options(this.config.music)
    this.waiting=[]
    // The game starts a continuous sound once and expects it to last. Keep
    // those it has going, and its parameters, even while nothing is audible.
    // `lagging` says the stream has missed some of that.
    this.sustained=new Map()
    this.parameters=new Map()
    this.lagging=false
    if(this.config.graphs&&Object.keys(this.config.graphs).length){
      this.graphLoad=import('./audio-graphs.mjs').then(a=>a.prepare(this,module,spatial)).catch(e=>{
        this.graphFailure=String(e?.message||e)
        this.error(this.graphFailure)
        this.dropped+=this.waiting.length;this.waiting.length=0
      })
    }
  }
  preload(){
    // A player can activate sound while its menu is already preloading.
    // Decode once and keep asset memory independent of output device rate.
    if(!globalThis.AudioBuffer)return this.graphLoad||Promise.resolve()
    return this.pendingLoad??=this.graphLoad?Promise.all([this.loadFiles(),this.graphLoad]):this.loadFiles()
  }
  decodePcm(bytes,remaining,seconds){return decodePcm(bytes,remaining,seconds)}
  async loadFiles(){
    const refs=[this.music,...this.ambient,...Object.values(this.config.cues||{}).map(options)]
    const ids=[...new Set(refs.map(v=>v.file).filter(sourceId))]
    if(!ids.length)return
    const res=await fetch(new URL('manifest.json',import.meta.url),{mode:'same-origin',redirect:'error'})
    const manifest=await res.json()
    if(!res.ok||manifest.build!==this.build||manifest.schema!==1)throw Error('Audio manifest mismatch')
    // The export states the limits it checked these files against, resolved
    // from game.budgets.assets. A limit it does not state does not apply.
    const limit=key=>manifest.audioLimits?.[key]??UNLIMITED
    let remaining=limit('decodedBytes'),streamed=limit('streamBytes')
    const skipped=ids.splice(limit('files'))
    if(skipped.length)this.error(overBudget(`${skipped.length} files past the limit of ${limit('files')}`).message)
    for(const id of ids){
      try{
        const bed=this.music.file===id||this.ambient.some(a=>a.file===id)
        // Only the header tells a stream from PCM, so read within both allowances.
        const pcm=Math.min(remaining,limit('fileBytes')),encoded=Math.min(streamed,limit('streamFileBytes'))
        const bytes=await sealedSample(manifest,id,Math.max(pcm,encoded))
        const stream=streamInfo(bytes),allowed=stream?encoded:pcm
        if(bytes.byteLength>allowed)throw overBudget(`${bytes.byteLength} bytes, limit ${allowed}`)
        if(stream){
          if(stream.window>remaining)throw overBudget(`${stream.window} decoded bytes, ${remaining} left`)
          this.streams.set(id,stream)
          remaining-=stream.window
          streamed-=bytes.byteLength
        }else{
          const buffer=decodePcm(bytes,remaining,limit('seconds'))
          this.files.set(id,buffer)
          remaining-=buffer.length*buffer.numberOfChannels*4
        }
        if(this.running&&bed)this.startLoops()
      }catch(e){this.error(id+' · '+e.message)}
    }
  }
  error(message){if(this.errors.length<16)this.errors.push(String(message))}
  unlock(){
    if(!this.prefs.sound||document.hidden||this.unavailable)return
    try{
      if(!this.ctx){
        this.install(new AudioContext({latencyHint:'interactive'}))
        this.preload().catch(e=>this.error(e.message))
      }
      if(this.ctx.state!=='running')this.ctx.resume().catch(e=>this.error(e.message))
      if(!this.running&&this.playing)this.startLoops()
    }catch(e){
      this.error(e.message)
      this.ctx?.close?.().catch(()=>{})
      this.ctx=null;this.unavailable=true;this.running=false
    }
  }
  install(ctx){
    this.ctx=ctx
    this.master=ctx.createGain()
    this.master.gain.value=0
    this.limiter=ctx.createDynamicsCompressor()
    this.limiter.threshold.value=-12;this.limiter.knee.value=11;this.limiter.ratio.value=8
    this.limiter.attack.value=.004;this.limiter.release.value=.235
    this.analyser=ctx.createAnalyser();this.analyser.fftSize=1024
    this.master.connect(this.limiter).connect(this.analyser).connect(ctx.destination)
    const noise=ctx.createBuffer(1,Math.floor(3.77*ctx.sampleRate),ctx.sampleRate)
    const raw=noise.getChannelData(0)
    let seed=0x7ab7
    for(let i=0;i<raw.length;i++){
      seed=(Math.imul(1664525,seed)+1013904223)>>>0
      raw[i]=seed/2147483648-1
    }
    this.noise=noise
    const impulse=ctx.createBuffer(2,Math.floor(1.62*ctx.sampleRate),ctx.sampleRate)
    for(let i=0;i<2;i++){
      const channel=impulse.getChannelData(i)
      for(let j=Math.floor(.019*ctx.sampleRate);j<channel.length;j++){
        channel[j]=raw[j+i*channel.length]*Math.pow(1-j/channel.length,3.7)
      }
    }
    const room=ctx.createConvolver()
    room.buffer=impulse
    room.connect(this.master)
    this.bus={}
    // 3D voices from the Rust stream carry their own zone reverb. They take
    // each bus's level and skip both room sends.
    this.placed={}
    this.duck=ctx.createGain()
    this.duck.connect(this.master)
    for(const name of buses){
      const node=ctx.createGain()
      this.bus[name]=node
      node.connect(name==='music'?this.duck:this.master)
      this.placed[name]=ctx.createGain()
      this.placed[name].connect(name==='music'?this.duck:this.master)
      if(name==='effects'||name==='music'){
        const wet=ctx.createGain()
        wet.gain.value=clamp(this.config.reverb??.19)*(name==='music'?.7:1)
        node.connect(wet).connect(room)
      }
    }
    this.graphs?.bind(ctx)
    this.settings()
  }
  settings(){
    if(!this.ctx)return
    this.levels()
    if(!this.prefs.sound)this.stop(false,!!this.pausedFrom)
    else if(this.playing&&!this.running&&this.ctx.state==='running')this.startLoops()
  }
  // What the player has set, and on top of that what a cutscene does with the mix.
  levels(){
    const t=this.ctx.currentTime,gain=name=>clamp(this.gains?.[name]??1,0,4)
    this.master.gain.setTargetAtTime(this.prefs.sound?clamp(this.prefs.volume)*gain('master'):0,t,.022)
    for(const name of buses){
      const level=clamp(this.prefs[name]??1)*gain(name)
      this.bus[name].gain.setTargetAtTime(level,t,.04)
      this.placed[name].gain.setTargetAtTime(level,t,.04)
    }
  }
  mix(gains){
    if(!gains&&!this.gains||['master',...buses].every(k=>(gains?.[k]??1)===(this.gains?.[k]??1)))return
    this.gains=gains
    if(this.ctx)this.levels()
  }
  get playing(){return this.phase==='playing'||this.phase==='replay'}
  scene(phase,tick=0){
    // A simulation emits a continuous start only once. Hold the worklet for
    // a normal pause, but never carry its voices into a new game.
    const hold=phase==='paused'&&(this.playing||!!this.pausedFrom)
    const resume=tick>0&&phase===this.pausedFrom
    const from=this.pausedFrom||this.phase
    this.phase=phase;this.tick=tick
    if(phase==='menu'||tick===0){this.mix();this.seen.clear();this.lastCue.clear()}
    if(!hold&&(phase==='menu'||phase==='result'||tick===0)){this.sustained.clear();this.parameters.clear();this.lagging=false}
    this.stop(phase==='result',hold||resume)
    if(hold||resume){
      this.pausedFrom=hold?from:null
      this.graphs?.pause(hold)
    }
    if(this.playing&&this.ctx&&this.prefs.sound)this.startLoops()
  }
  suspend(){
    this.stop(false,!!this.pausedFrom)
    if(this.ctx?.state==='running')this.ctx.suspend().catch(e=>this.error(e.message))
  }
  stop(keepTail=false,keepTransport=false){
    this.running=false
    for(const v of this.instances.values())this.stopCursor(v)
    this.instances.clear()
    this.virtual.clear()
    this.audioEpoch=null
    if(!keepTransport){
      this.pausedFrom=null
      this.graphs?.reset()
      this.waiting.length=0
      this.lagging||=this.sustained.size+this.parameters.size>0
    }
    if(this.ctx&&!keepTail){
      const t=this.ctx.currentTime
      this.duck.gain.cancelScheduledValues(t)
      this.duck.gain.setTargetAtTime(1,t,.09)
    }
    for(const v of this.active)if((v.bus!=='ui'||v.graph)&&(!keepTail||v.loop||v.score))this.release(v)
  }
  release(v,at=0){
    if(v.ending)return
    v.ending=true
    if(v.timer){clearTimeout(v.timer);v.timer=null}
    const t=Math.max(this.ctx.currentTime,at)
    v.out.gain.cancelScheduledValues(t)
    v.out.gain.setTargetAtTime(0,t,.018)
    for(const node of v.sources)try{node.stop(t+.084)}catch{}
  }
  locate(v,smooth){
    const p=spatial(v.at,this.camera,v.range)
    const t=this.ctx.currentTime
    v.out.gain.setTargetAtTime(v.level*p.gain,t,smooth)
    if(v.pan){
      v.pan.pan.setTargetAtTime(p.pan,t,smooth)
      v.filter.frequency.setTargetAtTime(Math.min(p.hz,this.ctx.sampleRate*.48),t,smooth)
    }
  }
  voice(name,bus,level,params={}){
    const c=this.ctx
    if(this.active.size>=this.budget.active){
      const live=[...this.active].filter(v=>!v.ending)
      const overflow=this.budget.active+Math.max(8,Math.floor(this.budget.active/5))
      if(this.active.size>=overflow){this.dropped++;return null}
      if(live.length>=this.budget.active){
        const victim=live.filter(v=>v.priority<(params.priority||0)).sort((a,b)=>a.priority-b.priority)[0]
        if(!victim){this.dropped++;return null}
        this.release(victim)
        this.stolen++
      }
    }
    const out=c.createGain()
    out.gain.value=0
    const v={name,bus,out,level,priority:0,sources:new Set(),...params}
    if(vector(v.at)){
      v.filter=c.createBiquadFilter();v.filter.type='lowpass'
      v.pan=c.createStereoPanner()
      out.connect(v.filter).connect(v.pan).connect(this.bus[bus])
    }else out.connect(this.bus[bus])
    this.active.add(v)
    this.locate(v,v.loop?.19:.001)
    return v
  }
  source(v,node){
    v.sources.add(node)
    node.onended=()=>{
      node.disconnect();v.sources.delete(node)
      if(!v.sources.size){v.out.disconnect();v.pan?.disconnect();v.filter?.disconnect();this.active.delete(v)}
    }
  }
  layer(v,a,time,pitch=1){
    const c=this.ctx,t=time+clamp(a.start,0,5)
    const length=clamp(a.duration??.2,.018,300)
    const noise=a.wave==='noise'
    const node=noise?c.createBufferSource():c.createOscillator()
    const env=c.createGain()
    let freq
    if(noise){
      node.buffer=this.noise;node.loop=true
      const filter=c.createBiquadFilter();filter.type='bandpass';filter.Q.value=clamp(a.q??1,.12,12)
      freq=filter.frequency
      node.connect(filter).connect(env)
    }else{
      node.type=['sine','triangle','sawtooth','square'].includes(a.wave)?a.wave:'sine'
      freq=node.frequency;node.connect(env)
    }
    const limit=Math.min(c.sampleRate*.48,16400)
    const hz=clamp((a.hz??440)*pitch,19,limit)
    freq.setValueAtTime(hz,t)
    freq.exponentialRampToValueAtTime(clamp(a.end==null?hz:a.end*pitch,19,limit),t+length*.81)
    const attack=clamp(a.attack??.005,.001,length*.88)
    env.gain.setValueAtTime(0,t)
    env.gain.linearRampToValueAtTime(clamp(a.gain??.13),t+attack)
    env.gain.setTargetAtTime(0,t+attack,(length-attack)/5.7)
    if(a.pan){
      const pan=c.createStereoPanner();pan.pan.value=clamp(a.pan,-1,1)
      env.connect(pan).connect(v.out)
    }else env.connect(v.out)
    this.source(v,node)
    if(noise)node.start(t,(this.scheduled*.193+hz*.013)%this.noise.duration)
    else node.start(t)
    node.stop(t+length+.024)
  }
  file(v,buffer,time,pitch=1){
    const src=this.ctx.createBufferSource()
    src.buffer=buffer;src.loop=!!v.loop;src.playbackRate.value=pitch
    src.connect(v.out);this.source(v,src)
    src.start(time,v.loop?(this.tick/60*pitch)%buffer.duration:0)
  }
  // A streamed voice decodes about half a second at a time and keeps a short
  // lead scheduled. Neighbouring pieces share 64 frames under complementary
  // ramps, so a device that resamples hears no edge between them. Works for
  // looping beds, finite one-shot cues, and seeking sound cursors.
  stream(v,s,time,pitch=1,opts={}){
    const c=this.ctx,bf=s.blockFrames||BLOCK,size=Math.max(1,Math.round(s.rate/2/bf))*bf,lap=64
    const loop=opts.loop??true,until=opts.until??Infinity,curve=opts.curve||null
    // A silent holder keeps the voice alive when a stalled page lets every
    // scheduled piece finish. It ends with the voice or when a finite stream ends.
    const hold=c.createConstantSource()
    hold.offset.value=0
    hold.connect(v.out);this.source(v,hold)
    hold.start(time)
    const rawStart=opts.startFrame??(loop?(this.tick/60*pitch*s.rate)%s.frames:0)
    let frame=loop?((Math.floor(rawStart)%s.frames)+s.frames)%s.frames:Math.max(0,Math.floor(rawStart))
    let subStart=rawStart-Math.floor(rawStart)
    let next=time,firstChunk=true,finished=false
    // An offline render has no later moment to decode in, so it takes the
    // whole length it will render at once.
    const offline=typeof c.startRendering==='function',lead=offline?c.length/c.sampleRate:1.5
    v.pump=()=>{
      if(v.ending||finished||!this.active.has(v)||this.ctx!==c)return
      if(next<c.currentTime)next=c.currentTime+.02
      const horizon=Math.min(until,c.currentTime+lead)
      while(next<horizon&&!finished){
        let chunkLen,advance,fadeIn,fadeOut
        if(loop){
          chunkLen=size+lap;advance=size
          fadeIn=true;fadeOut=true
        }else{
          const remain=s.frames-frame
          if(remain<=0){finished=true;try{hold.stop(next)}catch{};break}
          if(remain<=size){
            chunkLen=remain;advance=remain
            fadeIn=!firstChunk;fadeOut=false;finished=true
          }else{
            chunkLen=Math.min(size+lap,remain);advance=size
            fadeIn=!firstChunk;fadeOut=chunkLen>size
          }
        }
        const data=streamFrames(s,frame,chunkLen,loop)
        const buffer=new AudioBuffer({numberOfChannels:s.channels,length:chunkLen,sampleRate:s.rate})
        const inLap=fadeIn?Math.min(lap,chunkLen):0
        const outLap=fadeOut?chunkLen-advance:0
        for(let ch=0;ch<s.channels;ch++){
          const out=data[ch]
          for(let i=0;i<inLap;i++)out[i]*=(i+.5)/inLap
          for(let i=0;i<outLap;i++)out[advance+i]*=1-(i+.5)/outLap
          buffer.getChannelData(ch).set(out)
        }
        const src=c.createBufferSource()
        src.buffer=buffer;src.playbackRate.value=pitch
        if(curve){
          const first=Math.floor(Math.round(time*48000)/128+1)*128
          const chunkEnd=next+chunkLen/s.rate/pitch
          for(let i=0;i<curve.length;i++){
            const at=(first+i*128)/48000
            if(at>=next&&at<=chunkEnd)src.playbackRate.setValueAtTime(curve[i],at)
          }
        }
        src.connect(v.out);this.source(v,src)
        const offsetSec=firstChunk&&subStart>0?subStart/s.rate:0
        src.start(next,offsetSec)
        const endAt=next+(chunkLen-subStart)/s.rate/pitch
        if(Number.isFinite(until)&&endAt>=until){
          try{src.stop(until)}catch{}
          try{hold.stop(until)}catch{}
          finished=true
        }else if(finished){
          try{hold.stop(endAt)}catch{}
        }
        next+=(advance-subStart)/s.rate/pitch
        subStart=0
        firstChunk=false
        frame=loop?(frame+advance)%s.frames:frame+advance
      }
      if(!offline&&!finished)v.timer=setTimeout(v.pump,250)
    }
    v.pump()
  }
  // A named voice follows the last authoritative game snapshot. Rewinding,
  // muting, changing devices and correction do not issue gameplay events.
  cursorVoice(row,t,until=Infinity,curve){
    if(!row.playing||!this.ctx||!this.prefs.sound)return
    const id=row.cue,def=this.graphs?.plan.bindings[id]||options(this.config.cues?.[id])
    const graph=def.graph, buffer=graph?this.graphs?.clips.get(graph)?.buffer:this.files.get(def.file)
    const stream=!graph&&!buffer?this.streams.get(def.file):null
    if(!buffer&&!stream)return // a late decode joins at the next published source frame
    const duration=buffer?buffer.duration:stream.frames/stream.rate
    const offset=(row.sourceSample+row.sourceFraction)/row.sourceRate
    if(!(offset>=0&&offset<duration&&row.rate>0&&t<until))return
    const bus=buses.includes(row.bus)?row.bus:buses.includes(def.bus)?def.bus:'effects'
    const priority=clamp(def.priority??(bus==='dialogue'?3:bus==='ui'?2:1),0,5)
    if(graph&&!this.graphs.reserve(priority,t,id))return
    const gain=clamp(row.gain*(def.gain??1),0,3)*(graph?this.graphs.busGain(bus):1)
    const end=row.loop||curve?until:Math.min(until,t+(duration-offset)/row.rate)
    const v=this.voice(id,bus,gain,{at:row.at,range:clamp(def.range??20,.1,1e6),priority,
      graph,until:end,cursor:row,start:t,offset,pitch:row.rate,order:this.scheduled,drift:0})
    if(!v)return
    if(!row.at){
      v.out.gain.cancelScheduledValues(0)
      v.out.gain.setValueAtTime(gain,t)
    }
    if(stream){
      this.stream(v,stream,t,row.rate,{loop:!!row.loop,startFrame:row.sourceSample+row.sourceFraction,until,curve})
    }else{
      const src=this.ctx.createBufferSource()
      src.buffer=buffer;src.loop=!!row.loop;src.playbackRate.value=row.rate
      if(curve){
        const first=Math.floor(Math.round(t*48000)/128+1)*128
        for(let i=0;i<curve.length;i++)src.playbackRate.setValueAtTime(curve[i],(first+i*128)/48000)
      }
      src.connect(v.out);this.source(v,src)
      src.start(t,offset)
      if(Number.isFinite(until))src.stop(until)
    }
    if(bus==='dialogue'||def.duck){
      v.duck=true
      const duck=this.duck.gain
      duck.cancelScheduledValues(t)
      duck.setTargetAtTime(graph?this.graphs.policy.duck:.34,t,.036)
      if(Number.isFinite(end))duck.setTargetAtTime(1,end,.285)
    }
    this.scheduled++
    if(this.history.length>=48)this.history.shift()
    this.history.push({cue:id,bus,time:t,tick:row.tick,gain,pitch:row.rate,file:def.file,graph,
      instance:row.instance,generation:row.generation,revision:row.revision,
      sourceSample:row.sourceSample,sourceFraction:row.sourceFraction,duration:end-t})
    return v
  }
  stopCursor(v){
    const now=this.ctx.currentTime
    v.ending=true
    if(v.timer){clearTimeout(v.timer);v.timer=null}
    if(v.duck){
      const duck=this.duck.gain
      duck.cancelScheduledValues(now)
      duck.setTargetAtTime(1,now,.09)
    }
    // A seek replaces the old voice with no overlap or one-shot tail.
    for(const node of v.sources)try{node.stop(now)}catch{}
    this.active.delete(v)
  }
  syncCursors(rows,now){
    // A virtual voice keeps advancing in the same source clock as an audible
    // voice. Re-enter the mix at that exact position when a slot opens up.
    const previous=this.virtual
    const pending=new Map()
    const rank=id=>{
      const r=rows[id],def=this.graphs?.plan.bindings[r.cue]||options(this.config.cues?.[r.cue])
      const bus=r.bus||def.bus
      return clamp(def.priority??(bus==='dialogue'?3:bus==='ui'?2:1),0,5)
    }
    const available=Object.keys(rows||{}).filter(id=>rows[id]?.playing&&rows[id].instance===id)
    const admitted=Math.min(this.budget.active,this.budget.tracked)
    const ordered=available.sort((a,b)=>rank(b)-rank(a)||(a<b?-1:a>b?1:0))
    for(const id of ordered.slice(admitted)){
      const r=rows[id]
      pending.set(id,{id,cue:r.cue,generation:r.generation,priority:rank(id),sourceSample:r.sourceSample,tick:r.tick})
      if(previous.get(id)?.generation!==r.generation)this.virtualizations++
    }
    this.virtual=pending
    for(const [id,v] of this.instances){
      const a=v.cursor,b=rows?.[id]
      if(!pending.has(id)&&b?.playing&&!v.ending&&v.sources.size&&a.generation===b.generation&&a.revision===b.revision&&
         a.cue===b.cue&&a.rate===b.rate&&a.loop===b.loop&&a.bus===b.bus&&a.gain===b.gain&&
         String(a.at)===String(b.at)&&a.tick<=b.tick){
        const duration=b.frames/b.sourceRate
        const target=(b.sourceSample+b.sourceFraction)/b.sourceRate
        const delta=v.offset+Math.max(0,now-v.start)*v.pitch-target
        const wrap=x=>b.loop?x-duration*Math.round(x/duration):x
        v.drift=wrap(delta)/v.pitch
        const moved=wrap(v.offset+(b.tick-a.tick)/60*v.pitch-target)
        if(Math.abs(moved)*b.sourceRate<.5&&Math.abs(v.drift)<1/30)continue
        this.realignments++
      }
      this.stopCursor(v);this.instances.delete(id)
    }
    if(!rows)return
    for(const id of ordered.slice(0,admitted)){
      const row=rows[id]
      if(!this.instances.has(id)&&row.instance===id&&row.playing){
        const v=this.cursorVoice(row,now)
        if(v){
          if(previous.get(id)?.generation===row.generation)this.promotions++
          this.instances.set(id,v)
        }
      }
    }
  }
  get silent(){return !this.ctx||!this.prefs.sound}
  get waitLimit(){return Math.max(32,this.budget.tracked,this.budget.active)}
  sustains(id){
    const graph=Object.hasOwn(this.config.cues||{},id)?options(this.config.cues[id]).graph:id
    return Object.hasOwn(this.config.graphs||{},graph)&&this.config.graphs[graph]?.continuous===true
  }
  // Where a tracked sound, last placed at tick `s.since`, has moved to.
  travel(s,tick){return s.at.map((x,i)=>clamp(x+(s.velocity?.[i]||0)*(tick-s.since)/60,-REACH,REACH))}
  // Follow one start, stop, move or parameter of the game's continuous sounds.
  track(cue,event){
    const tick=event.tick??this.tick
    if(cue!=null){
      const instance=event.instance??cue
      this.sustained.delete(instance)
      const sustainedLimit=Math.max(1024,this.budget.tracked,this.budget.active)
      if(this.sustained.size>=sustainedLimit)this.sustained.delete(this.sustained.keys().next().value)
      this.sustained.set(instance,{cue,event,tick,since:tick,at:vector(event.at)?event.at:null,velocity:event.velocity})
    }else if(event.stop)this.sustained.delete(event.stop)
    else if(event.parameter){
      if(Object.hasOwn(this.config.parameters||{},event.parameter))this.parameters.set(event.parameter,{value:event.value,tick})
    }else{
      const s=this.sustained.get(event.move)
      if(s?.at){
        s.at=vector(event.at)?event.at:this.travel(s,tick)
        s.velocity=event.velocity
        s.since=tick
      }
    }
    if(this.silent||!this.graphs&&this.waiting.length>=this.waitLimit)this.lagging=true
  }
  // Bring the stream up to date with what it missed. Each sound joins where
  // the game has it now. One-shot cues that were missed stay missed.
  rejoin(){
    if(!this.lagging||!this.graphs)return
    this.lagging=false
    this.graphs.rejoin(this.sustained,this.parameters,this.tick)
  }
  // Show the caption of a cue, as text or by language. `sound` is its name if it can be stopped.
  say(def,sound=null){
    if(!def?.caption)return
    this.captioned=sound
    this.caption?.(def.caption,def.captionMs)
  }
  play(id,event={},when=0){
    const def=options(Object.hasOwn(this.config.cues||{},id)?this.config.cues[id]:id)
    this.say(def)
    if(this.graphLoad&&this.sustains(id))this.track(id,event)
    if(this.silent)return
    if(this.graphLoad&&(def.graph||Object.hasOwn(this.config.graphs,id))){
      if(this.graphs)this.graphs.play(id,event,when)
      else if(this.graphFailure||this.waiting.length>=this.waitLimit)this.dropped++
      else this.waiting.push([id,event,when||this.ctx.currentTime])
      return
    }
    const preset=def.preset||id
    const layers=(Array.isArray(def.layers)?def.layers:Object.hasOwn(presets,preset)?presets[preset]:[]).filter(a=>a&&typeof a==='object').slice(0,64)
    const buffer=this.files.get(def.file)
    const stream=!buffer&&this.streams.get(def.file)
    if(!layers.length&&!buffer&&!stream){this.dropped++;return}
    const bus=buses.includes(event.bus)?event.bus:buses.includes(def.bus)?def.bus:'effects'
    const gain=clamp((event.gain??1)*(def.gain??1),0,3)
    const priority=clamp(event.priority??def.priority??(bus==='dialogue'?3:bus==='ui'?2:1),0,5)
    const offset=event.offsetSamples??0
    if(!Number.isInteger(offset)||offset<0||offset>=800){this.dropped++;return}
    // Graph and file layers share a simulation epoch. Film has already
    // mapped the event onto the output clock and supplies its absolute time.
    let t=Math.max(this.ctx.currentTime+.002,when+offset/48000)
    if(Number.isSafeInteger(event.clockTick)&&Number.isSafeInteger(event.tick)){
      if(this.graphs?.time)t=this.graphs.time(event,this.ctx.currentTime,when)
      else if(this.audioEpoch){
        const start=this.audioEpoch.time+(event.tick-this.audioEpoch.tick)/60
        t=Math.round(Math.max(this.ctx.currentTime+.002,start+offset/48000)*48000)/48000
      }
    }
    const v=this.voice(id,bus,gain,{at:event.at,range:clamp(event.range??def.range??20,.1,1e6),priority})
    if(!v)return
    const pitch=clamp((event.pitch??1)*(def.pitch??1),.22,4)
    if(buffer)this.file(v,buffer,t,pitch)
    else if(stream)this.stream(v,stream,t,pitch,{loop:false})
    else for(const a of layers)this.layer(v,a,t,pitch)
    if(bus==='dialogue'||def.duck){
      const duck=this.duck.gain
      duck.cancelScheduledValues(t)
      duck.setTargetAtTime(.34,t,.036)
      const dur=buffer?buffer.duration/pitch:stream?stream.frames/stream.rate/pitch:.69
      duck.setTargetAtTime(1,t+dur,.285)
    }
    this.scheduled++
    if(this.history.length>=48)this.history.shift()
    this.history.push({cue:id,bus,time:t,tick:event.tick??this.tick,gain,pitch,priority,
      offsetSamples:offset,clockSample:Math.round(t*48000),eventSample:(event.tick??this.tick)*800+offset,
      pan:spatial(v.at,this.camera,v.range).pan,file:(buffer||stream)?def.file:null})
  }
  // The game went to `tick` by a load, a seek or a new run, and `events` is
  // all that happened before. Nothing of it sounds again, and what the game
  // does from here is new, even where it has been before. Continuous sounds
  // join where the game now has them.
  jump(events,tick,acoustics){
    const tracked=this.sustained.size+this.parameters.size
    this.tick=tick
    this.seen.clear();this.lastCue.clear();this.graphs?.ids.clear()
    this.sustained.clear();this.parameters.clear()
    this.events(events,tick,acoustics,true)
    // A held stream still has the sounds of before the pause.
    this.lagging=!!this.pausedFrom||tracked+this.sustained.size+this.parameters.size>0
    if(this.running)this.rejoin()
  }
  // `acoustics` is what a SoundProbe beside the game measured with these
  // events. A sound that starts here takes its row along, so a wall muffles
  // it from its first sample. Events that are `past` only set what goes on.
  events(events,tick,acoustics,past=false){
    const now=this.ctx?.currentTime||0
    const measured=new Map(Array.isArray(acoustics)?acoustics.map(r=>[r.voice,r.obstruction]):[])
    if(!past)this.graphs?.batch(events,tick,now)
    this.graphs?.place(acoustics)
    if(!past&&!this.graphs&&events.length&&Number.isSafeInteger(tick)){
      let first=tick
      for(const e of events)if(e.tick>=tick-12&&e.tick<first)first=e.tick
      const span=(tick-first)/60
      const gap=this.audioEpoch&&this.audioEpoch.time+(tick-this.audioEpoch.tick)/60-now
      if(!this.audioEpoch||gap<span+.003||gap>Math.max(.128,span+.06)){
        this.audioEpoch={tick,time:now+Math.max(.042,span+.009)}
      }
    }
    for(const [i,e]of events.entries()){
      const mapping=Object.hasOwn(this.config.events||{},e.kind)?this.config.events[e.kind]:null
      if(e.kind!=='audio'&&!mapping)continue
      if(!past){
        this.eventsSeen++
        const id=e.id??e.tick+'/'+i+'/'+e.kind+'/'+e.detail
        if(this.seen.has(id)){this.duplicates++;continue}
        const seenLimit=Math.max(768,this.budget.active*16)
        if(this.seen.size>=seenLimit)this.seen.delete(this.seen.values().next().value)
        this.seen.add(id)
      }
      let data
      try{data=e.kind!=='audio'?mapping:typeof e.detail==='string'?JSON.parse(e.detail):e.detail}catch{this.dropped++;continue}
      if(mapping&&Number.isFinite(mapping.minTicks)){
        const last=this.lastCue.get(e.kind)
        if(e.tick>=last&&e.tick-last<mapping.minTicks)continue
        this.lastCue.set(e.kind,e.tick)
      }
      if(data?.parameter||data?.stop||data?.move){
        if(!this.graphLoad)continue
        const control={...data,tick:e.tick,clockTick:tick}
        this.track(null,control)
        if(past||this.silent)continue
        if(this.graphs)this.graphs.play(null,control,now)
        else if(this.graphFailure||this.waiting.length>=this.waitLimit)this.dropped++
        else this.waiting.push([null,control,now])
        continue
      }
      if(!sourceId(data?.cue)){this.dropped++;continue}
      if(past){
        if(this.graphLoad&&!data.cursor&&this.sustains(data.cue))this.track(data.cue,{...data,tick:e.tick,clockTick:tick,voice:e.voice})
        continue
      }
      if(data.cursor){
        const def=this.config.cues?.[data.cue]
        const sound=data.cursor.instance
        if(data.action==='play')this.say(def,sound)
        else if(data.action==='stop'&&sound&&sound===this.captioned){
          // Nobody says it any more.
          this.captioned=null
          this.caption?.('',0)
        }
        continue
      }
      const delta=(e.tick-tick)/60
      if(delta<-.2&&!(this.silent&&this.sustains(data.cue))){this.late++;this.graphs?.late(data.cue,e.tick);continue}
      const obstruction=measured.get(e.voice??data.instance??data.cue)
      this.play(data.cue,{...data,tick:e.tick,clockTick:tick,voice:e.voice,obstruction},now+clamp(.026+delta,.003,.26))
    }
    this.acoustics(acoustics)
  }
  // The sound config for a SoundProbe beside the game, once the
  // graphs are ready, when the bank places sounds in 3D or ties a zone to an entity.
  get occlusion(){
    const g=this.graphs
    return g&&(g.stream?.wide||g.policy.zones?.some(z=>z.entity))?g.config:null
  }
  // What that probe measured since the last update.
  acoustics(rows){
    if(Array.isArray(rows)&&rows.length){
      const measured=new Map(rows.map(r=>[r.voice,r.obstruction]))
      for(const [instance,s] of this.sustained)s.obstruction=measured.get(s.event.voice??instance)??s.obstruction
    }
    if(this.running&&this.prefs.sound)this.graphs?.obstruct(rows)
  }
  texture(v,parts,t){
    const c=this.ctx
    for(const [i,[type,hz,level,pan,rate,depth]] of parts.entries()){
      const noise=type==='noise'
      const node=noise?c.createBufferSource():c.createOscillator()
      const filter=noise?c.createBiquadFilter():node
      if(noise){
        node.buffer=this.noise;node.loop=true
        filter.type='bandpass';filter.Q.value=.841
        node.connect(filter)
      }else node.type=type
      filter.frequency.value=hz
      const lfo=c.createOscillator(),mod=c.createGain()
      mod.gain.value=hz*depth;lfo.frequency.value=rate
      lfo.connect(mod).connect(filter.frequency)
      const env=c.createGain(),lr=c.createStereoPanner()
      env.gain.value=level;lr.pan.value=pan
      filter.connect(env).connect(lr).connect(v.out)
      this.source(v,node);this.source(v,lfo)
      lfo.start(t)
      if(noise)node.start(t,(.53*i+this.tick/60)%this.noise.duration)
      else node.start(t)
    }
  }
  startLoops(t=this.ctx.currentTime+.009){
    for(const v of this.active)if((v.loop&&!v.cursor)||v.score)this.release(v)
    this.running=true
    this.beds=[]
    this.graphs?.startLoops(t)
    this.tension=-1
    for(const a of [...this.ambient,this.music]){
      const music=a===this.music
      const buffer=this.files.get(a.file),stream=this.streams.get(a.file)
      const texture=!music&&Object.hasOwn(textures,a.preset)&&textures[a.preset]
      if(!buffer&&!stream&&!texture)continue
      const level=clamp(a.gain??1,0,2)
      const v=this.voice(a.file||a.preset,music?'music':'ambient',level,{priority:5,loop:true})
      if(!v)continue
      if(buffer)this.file(v,buffer,t,clamp(a.pitch??1,.4,2))
      else if(stream)this.stream(v,stream,t,clamp(a.pitch??1,.4,2))
      else this.texture(v,texture,t)
      this.beds.push({v,level,rise:clamp(a.rise??(a.preset==='crowd'?1.6:.38),-1,3)})
    }
    const music=this.music
    this.score=!this.files.has(music.file)&&!this.streams.has(music.file)&&Object.hasOwn(scores,music.preset)?music.preset:null
    if(this.score){
      this.step=30/clamp(music.bpm??scores[this.score].bpm,10,600)
      const seconds=this.tick/60
      this.beat=Math.ceil(seconds/this.step)
      this.next=t+this.beat*this.step-seconds
    }
    this.rejoin()
  }
  update(tick,state){
    this.tick=tick
    const camera=heard(state?.camera,state?.soundFrame)
    this.camera=this.prefs.motion&&camera?.roll?{...camera,roll:0}:camera
    this.mix(camera?.gains)
    const tension=clamp(state?.tension)
    if(!this.running||this.ctx.state==='suspended')return
    const t=this.ctx.currentTime
    if(state?.soundCursors||this.instances.size||this.virtual.size)this.syncCursors(state?.soundCursors,t)
    if(this.tension!==tension){
      for(const {v,level,rise}of this.beds)v.out.gain.setTargetAtTime(level*(1+tension*rise),t,.31)
      this.tension=tension
    }
    this.graphs?.listener(this.camera,t)
    for(const v of this.active)if(v.pan&&!v.ending)this.locate(v,.038)
    if(!this.score)return
    if(this.next<t-.11){this.next=t+.011;this.late++}
    while(this.next<t+.16){
      const layers=scoreStep(this.score,this.beat,tension,clamp(this.music.transpose,-24,24))
      const v=layers.length&&this.voice(this.score,'music',clamp(this.music.gain??1,0,2),{score:true})
      if(v)for(const layer of layers)this.layer(v,layer,Math.max(t+.003,this.next))
      this.beat++;this.next+=this.step
    }
  }
  inspect(){
    let peak=null
    if(this.analyser){
      const data=new Float32Array(this.analyser.fftSize)
      this.analyser.getFloatTimeDomainData(data)
      peak=data.reduce((m,v)=>Math.max(m,Math.abs(v)),0)
    }
    const rates=[...new Set([...this.files.values()].map(b=>b.sampleRate))].sort((a,b)=>a-b)
    return {state:this.ctx?.state||(this.unavailable?'unavailable':'locked'),running:!!this.running,
      events:this.eventsSeen,scheduled:this.scheduled,dropped:this.dropped,duplicates:this.duplicates,late:this.late,
      time:this.ctx?.currentTime,beat:this.beat,score:this.score,peak,physicalOutput:'unmeasured',reduction:this.limiter?.reduction,
      buses:Object.fromEntries(buses.map(k=>[k,this.bus?.[k]?.gain.value])),
      active:[...this.active].map(v=>({name:v.name,bus:v.bus,gain:v.out.gain.value,pan:v.pan?.pan?.value,layers:v.sources.size})),
      files:[...this.files.keys()],decodedBytes:[...this.files.values()].reduce((n,a)=>n+a.numberOfChannels*a.length*4,0),
      sustained:[...this.sustained.keys()],
      voiceLimits:this.budget,virtual:[...this.virtual.values()],virtualizations:this.virtualizations,
      promotions:this.promotions,stolen:this.stolen,
      realignments:this.realignments,instances:[...this.instances].map(([id,v])=>({id,cue:v.name,
        generation:v.cursor.generation,revision:v.cursor.revision,startTick:v.cursor.tick,driftSeconds:v.drift})),
      graphs:this.graphs?.inspect()??(this.graphLoad?{ready:false,waiting:this.waiting.length,error:this.graphFailure}:undefined),
      decodePolicy:'source',decodedRates:rates,decodedRate:rates.length===1?rates[0]:null,
      outputRate:this.ctx?.sampleRate,history:this.history,errors:this.errors,
      decodedFiles:[...this.files].map(([id,b])=>({id,channels:b.numberOfChannels,
        frames:b.length,rate:b.sampleRate,bytes:b.numberOfChannels*b.length*4})),
      streams:[...this.streams].map(([id,s])=>({id,codec:s.codec,channels:s.channels,frames:s.frames,rate:s.rate,
        encodedBytes:s.data.length,windowBytes:s.window}))}
  }
}

// Offline film schedules this same score on a fixed PCM clock.
export {scoreStep,scores,textures}
