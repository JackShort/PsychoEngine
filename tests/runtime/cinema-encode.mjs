// Optional delivery adapter. Receives a verified PNG sequence and a PCM WAV.
// There is no access to the world, scripts, player, renderer or asset files.
import {openGPU} from './harness.mjs'
import http from 'node:http'
import fs from 'node:fs'
import path from 'node:path'
import {randomBytes} from 'node:crypto'

const [input,work]=process.argv.slice(2).map(x=>path.resolve(x))
const settings=JSON.parse(fs.readFileSync(0,'utf8'))
const key='/'+randomBytes(24).toString('hex')+'/'
const dest=path.join(work,'delivery.webm')
const file=fs.openSync(dest,'wx',0o600)
const decoded=settings.audio?fs.openSync(path.join(work,'decoded.raw'),'wx',0o600):null
const decodedLimit=4*(settings.samples+Math.ceil(48000*settings.fps[1]/settings.fps[0]))
const sourceFiles=new Set()
let origin,bytesWritten=0,decodedBytes=0,pngBytes=0,lastMedia='',failure=''
const server=http.createServer(async(req,res)=>{
  try{
    const fail=()=>{res.writeHead(404);res.end()}
    if(!req.url.startsWith(key))return fail()
    const name=req.url.slice(key.length)
    lastMedia=name
    res.setHeader('Cross-Origin-Resource-Policy','same-origin')
    res.setHeader('Cache-Control','no-store')
    if(req.method==='POST'&&name==='decoded'&&req.headers.origin===origin&&decoded!==null){
      for await(const data of req){
        decodedBytes+=data.length
        if(decodedBytes>decodedLimit)throw Error('decoded PCM exceeds the frame budget')
        let n=0
        while(n<data.length)n+=fs.writeSync(decoded,data,n,data.length-n)
      }
      res.writeHead(204);res.end();return
    }
    if(req.method==='POST'&&name==='append'&&req.headers.origin===origin){
      for await(const data of req){
        bytesWritten+=data.length
        if(bytesWritten>4*1024**3)throw Error('viewing copy exceeds delivery budget')
        let n=0
        while(n<data.length)n+=fs.writeSync(file,data,n,data.length-n)
      }
      res.writeHead(204);res.end();return
    }
    if(req.method!=='GET')return fail()
    if(!name){
      res.setHeader('Content-Type','text/html')
      res.end('<!doctype html><meta charset="UTF-8"><link rel="icon" href="data:,">')
      return
    }
    let src
    if(name==='mix.wav'&&settings.audio){src=path.join(input,name);res.setHeader('Content-Type','audio/wav')}
    else if(name==='view.webm'){src=dest;res.setHeader('Content-Type','video/webm')}
    else if(/^\d{6}\.png$/.test(name)){
      const i=Number(name.slice(0,6))
      if(i<settings.start||i>=settings.start+settings.frames)return fail()
      src=path.join(input,'png',name);res.setHeader('Content-Type','image/png')
    }else return fail()
    const size=fs.statSync(src).size
    if(name.endsWith('.png')&&!sourceFiles.has(name)){
      pngBytes+=size
      sourceFiles.add(name)
    }
    const range=req.headers.range?.match(/^bytes=(\d+)-(\d*)$/)
    const start=range?Number(range[1]):0
    const end=range?.[2]?Math.min(size-1,Number(range[2])):size-1
    if(start>=size||end<start){res.writeHead(416);res.end();return}
    res.setHeader('Accept-Ranges','bytes')
    res.setHeader('Content-Length',end-start+1)
    if(range){res.statusCode=206;res.setHeader('Content-Range','bytes '+start+'-'+end+'/'+size)}
    fs.createReadStream(src,{start,end}).pipe(res)
  }catch(err){res.writeHead(500);res.end(String(err.message))}
})

async function deliver({start,frames,width,height,sourceWidth=width,sourceHeight=height,fps:[p,q],audio,samples}){
  const append=async bytes=>{
    const response=await fetch('append',{method:'POST',body:bytes,mode:'same-origin'})
    if(!response.ok)throw Error('failed to write delivery bytes')
  }
  const load=async name=>{
    const res=await fetch(name,{mode:'same-origin'})
    if(!res.ok)throw Error('missing verified media: '+name)
    return res
  }
  // Small EBML writer for a single seekable WebM segment. Relative block
  // timestamps have 100 microsecond precision and reset every second.
  const b=(...v)=>new Uint8Array(v)
  const cat=(...arr)=>{
    const out=new Uint8Array(arr.reduce((n,x)=>n+x.byteLength,0))
    let at=0
    for(const u of arr){out.set(u,at);at+=u.byteLength}
    return out
  }
  const uint=(n,length=0)=>{
    const digits=[]
    do{digits.unshift(n%256);n=Math.floor(n/256)}while(n>0||digits.length<length)
    return new Uint8Array(digits)
  }
  const vint=value=>{
    let length=1
    while(value>=2**(7*length)-1)length++
    const out=uint(value,length)
    out[0]|=128>>(length-1)
    return out
  }
  const elm=(id,data)=>cat(uint(id),vint(data.length),data)
  const group=(id,...parts)=>elm(id,cat(...parts))
  const str=(id,v)=>elm(id,new TextEncoder().encode(v))
  const num=(id,v)=>elm(id,uint(v))
  const real=(id,v)=>{
    const out=new Uint8Array(8)
    new DataView(out.buffer).setFloat64(0,v,false)
    return elm(id,out)
  }
  const scale=100000,units=1e9/scale,duration=frames*q/p
  const us=i=>Math.round(i*1e6*q/p)
  const header=group(0x1a45dfa3,num(0x4286,1),num(0x42f7,1),num(0x42f2,4),
    num(0x42f3,8),str(0x4282,'webm'),num(0x4287,4),num(0x4285,2))
  const info=group(0x1549a966,num(0x2ad7b1,scale),str(0x4d80,'Engine'),str(0x5741,'Engine Film'),real(0x4489,duration*units))
  const extract=chunk=>{
    const data=new Uint8Array(chunk.byteLength)
    chunk.copyTo(data)
    return data
  }
  let error=null
  const onerror=e=>{error=e}
  const config={codec:'vp09.00.51.08',width,height,framerate:p/q,
    bitrate:Math.round(Math.min(64e6,Math.max(750000,width*height*p/q*.21))),latencyMode:'quality'}
  if(!(await VideoEncoder.isConfigSupported(config)).supported)throw Error('VP9 WebCodecs encoder unavailable')
  const sound=[]
  let description,delay=0,discard=0
  if(audio){
    const cfg={codec:'opus',sampleRate:48000,numberOfChannels:2,bitrate:160000}
    if(!(await AudioEncoder.isConfigSupported(cfg)).supported)throw Error('Opus WebCodecs encoder unavailable')
    const pcm=new Int16Array(await (await load('mix.wav')).arrayBuffer(),44)
    if(pcm.length!==samples*2)throw Error('bad PCM input')
    const encoder=new AudioEncoder({error:onerror,output:(chunk,meta)=>{
      if(meta?.decoderConfig?.description)description=new Uint8Array(meta.decoderConfig.description)
      const index=sound.length
      sound.push({track:2,time:index*200,key:true,data:extract(chunk)})
    }})
    encoder.configure(cfg)
    const block=960
    for(let i=0;i<samples;i+=block){
      const remaining=Math.min(block,samples-i)
      const data=new AudioData({format:'s16',sampleRate:48000,numberOfFrames:remaining,
        numberOfChannels:2,timestamp:Math.round(i*1e6/48000),data:pcm.subarray(2*i,2*(i+remaining))})
      encoder.encode(data);data.close()
      if(encoder.encodeQueueSize>500)await new Promise(resolve=>encoder.addEventListener('dequeue',resolve,{once:true}))
    }
    await encoder.flush();encoder.close()
    if(error)throw error
    if(!description||description.length<19||new TextDecoder().decode(description.subarray(0,8))!=='OpusHead')throw Error('missing Opus header')
    const pre=new DataView(description.buffer,description.byteOffset).getUint16(10,true)
    delay=Math.round(pre*1e9/48000)
    discard=Math.round((sound.length*block-pre-samples)*1e9/48000)
    if(discard<0||discard>40000000)throw Error('unexpected Opus packet duration: '+discard)
    sound.at(-1).discard=discard
  }
  const audioEntry=audio?group(0xae,num(0xd7,2),num(0x73c5,2),num(0x83,2),str(0x86,'A_OPUS'),
    elm(0x63a2,description),num(0x56aa,delay),num(0x56bb,80000000),group(0xe1,real(0xb5,48000),num(0x9f,2))):b()
  const block=(chunk,origin)=>{
    const rel=chunk.time-origin
    if(rel<0||rel>32767)throw Error('invalid cluster timestamp')
    const head=cat(vint(chunk.track),uint(rel,2),b(chunk.key?128:0))
    if(chunk.discard){
      const groupData=cat(vint(chunk.track),uint(rel,2),b(0),chunk.data)
      return group(0xa0,elm(0xa1,groupData),elm(0x75a2,uint(chunk.discard,8)))
    }
    return elm(0xa3,cat(head,chunk.data))
  }
  const queue=[]
  let colors=null,decoded=0,sent=0,encoded=0,audioIndex=0
  let maxFrameErrorSeconds=0
  const decoder=new VideoDecoder({error:onerror,output:frame=>{
    maxFrameErrorSeconds=Math.max(maxFrameErrorSeconds,Math.abs(frame.timestamp-us(decoded))/1e6)
    if(frame.displayWidth!==width||frame.displayHeight!==height||frame.timestamp!==us(decoded))
      onerror(Error('unexpected decoded frame at '+decoded))
    decoded++;frame.close()
  }})
  const encoder=new VideoEncoder({error:onerror,output:(chunk,meta)=>{
    if(meta?.decoderConfig){
      colors??=meta.decoderConfig.colorSpace
      if(decoder.state==='unconfigured')decoder.configure(meta.decoderConfig)
    }
    if(decoder.state==='unconfigured')decoder.configure({codec:config.codec,codedWidth:width,codedHeight:height})
    decoder.decode(chunk)
    if(chunk.timestamp!==us(encoded))onerror(Error('unexpected video timestamp at '+encoded))
    encoded++
    queue.push({track:1,time:Math.round(chunk.timestamp*units/1e6),key:chunk.type==='key',data:extract(chunk)})
  }})
  encoder.configure(config)
  let segmentStart=0
  const cues=[]
  async function cluster(through,final=false){
    if(error)throw error
    if(!sent){
      const transfer=colors?.transfer==='iec61966-2-1'?13:colors?.transfer==='bt709'?1:colors?.transfer==='smpte170m'?6:2
      const matrix=colors?.matrix==='bt709'?1:colors?.matrix==='smpte170m'?6:2
      const primaries=colors?.primaries==='bt709'?1:colors?.primaries==='smpte170m'?6:2
      const colour=group(0x55b0,num(0x55b1,matrix),num(0x55b9,colors?.fullRange?2:1),num(0x55ba,transfer),num(0x55bb,primaries))
      const video=group(0xae,num(0xd7,1),num(0x73c5,1),num(0x83,1),str(0x86,'V_VP9'),
        num(0x23e383,Math.round(q*1e9/p)),group(0xe0,num(0xb0,width),num(0xba,height),colour))
      const tracks=group(0x1654ae6b,video,audioEntry)
      await append(cat(header,uint(0x18538067),b(1,255,255,255,255,255,255,255),info,tracks))
      segmentStart=info.length+tracks.length
    }
    while(audioIndex<sound.length&&(final||sound[audioIndex].time<through))queue.push(sound[audioIndex++])
    queue.sort((a,b)=>a.time-b.time||a.track-b.track)
    if(!queue.length)return
    const time=queue[0].time
    const key=queue.find(v=>v.track===1&&v.key)
    if(key)cues.push(group(0xbb,num(0xb3,key.time),group(0xb7,num(0xf7,1),num(0xf1,segmentStart))))
    const cluster=group(0x1f43b675,num(0xe7,time),...queue.map(v=>block(v,time)))
    await append(cluster)
    segmentStart+=cluster.length;sent++;queue.length=0
  }
  // Independently seek the muxed video at several points, including both
  // ends. Validate 8×6 RGB tile means against the pre-encoding bitmaps.
  const probes=new Map()
  for(let i=0;i<12;i++)probes.set(Math.round(i*(frames-1)/11),null)
  const canvas=new OffscreenCanvas(128,96)
  const ctx=canvas.getContext('2d',{alpha:false,willReadFrequently:true})
  ctx.imageSmoothingQuality='high'
  const grid=image=>{
    ctx.drawImage(image,0,0,128,96)
    const values=ctx.getImageData(0,0,128,96).data
    const tiles=new Float64Array(8*6*3)
    for(let y=0;y<96;y++)for(let x=0;x<128;x++){
      const tile=((y>>4)*8+(x>>4))*3
      const pixel=(y*128+x)*4
      for(let k=0;k<3;k++)tiles[tile+k]+=values[pixel+k]/256
    }
    return tiles
  }
  const interval=Math.max(1,Math.round(p/q))
  for(let i=0;i<frames;i++){
    // Decoding fetched Blobs can hold every PNG against the browser's
    // Blob storage quota until a GC. A UHD take can cross 2 GiB early in
    // a shot. Decode one no-store image URL, then release it immediately.
    const name=String(i+start).padStart(6,'0')+'.png'
    const reference=new Image()
    reference.decoding='async'
    reference.src=name
    let bitmap
    try{
      await reference.decode()
      if(reference.naturalWidth!==sourceWidth||reference.naturalHeight!==sourceHeight)throw Error('PNG dimension mismatch')
      bitmap=sourceWidth===width&&sourceHeight===height?await createImageBitmap(reference):await createImageBitmap(reference,{
        resizeWidth:width,resizeHeight:height,resizeQuality:'high'
      })
    }catch(err){throw Error('PNG decode failed at '+name+' '+err.message)}
    finally{reference.removeAttribute('src')}
    if(bitmap.width!==width||bitmap.height!==height)throw Error('Unable to resample movie frame')
    if(probes.has(i))probes.set(i,grid(bitmap))
    const frame=new VideoFrame(bitmap,{timestamp:us(i),duration:us(i+1)-us(i)})
    bitmap.close()
    encoder.encode(frame,{keyFrame:i%interval===0});frame.close()
    if(encoder.encodeQueueSize>4)await new Promise(resolve=>encoder.addEventListener('dequeue',resolve,{once:true}))
    if((i+1)%interval===0||i===frames-1){
      await encoder.flush()
      await cluster(Math.round(us(i+1)*units/1e6),i===frames-1)
    }
  }
  await decoder.flush();decoder.close();encoder.close()
  if(error)throw error
  if(encoded!==frames||decoded!==frames)throw Error('missing decoded frames')
  await append(group(0x1c53bb6b,...cues))
  const video=document.createElement('video')
  video.muted=true
  video.preload='auto'
  // A busy machine can take long to open or seek the video, so only 5 minutes
  // in which it loads nothing more end the wait.
  const media=(event,work,begin)=>new Promise((resolve,reject)=>{
    const state=()=>{
      const n=video.buffered.length
      return 'ready state '+video.readyState+', '+(n?video.buffered.end(n-1):0).toFixed(2)+' s loaded'
    }
    let last=state(),quiet=0
    const timer=setInterval(()=>{
      const now=state()
      if(now!==last){last=now;quiet=0}
      else if(++quiet>=300)end(reject,Error('WebM '+work+' made no progress for 5 minutes ('+now+')'))
    },1000)
    const end=(settle,value)=>{clearInterval(timer);video[event]=video.onerror=null;settle(value)}
    video[event]=()=>end(resolve)
    video.onerror=()=>end(reject,Error('WebM '+work+' failed: '+video.error?.message))
    begin()
  })
  await media('onloadeddata','demux',()=>{video.src='view.webm'})
  const measured=video.duration
  if(!Number.isFinite(measured)||Math.abs(measured-duration)>q/p||video.videoWidth!==width||video.videoHeight!==height)
    throw Error('invalid muxed video dimensions or duration: '+measured)
  const gridChecks=[]
  for(const [index,reference] of probes){
    await media('onseeked','seek to frame '+(index+start),()=>{video.currentTime=(index+.5)*q/p})
    const actual=grid(video)
    const mean=actual.reduce((total,x,i)=>total+Math.abs(reference[i]-x),0)/actual.length
    if(!Number.isFinite(mean)||mean>=12)throw Error('WebM decoded color check failed at '+index+': '+mean)
    gridChecks.push({frame:index+start,meanAbsolute8:mean})
  }
  const maxGridError8=Math.max(...gridChecks.map(x=>x.meanAbsolute8))
  let decodedAudio=null,sampleRate=null,channels=null
  if(audio){
    const source=await (await load('view.webm')).arrayBuffer()
    const mix=await new OfflineAudioContext(2,1,48000).decodeAudioData(source)
    decodedAudio=mix.length;sampleRate=mix.sampleRate;channels=mix.numberOfChannels
    if(sampleRate!==48000||channels!==2||Math.abs(decodedAudio-samples)>Math.ceil(48000*q/p))
      throw Error('decoded audio drift exceeds one frame: '+decodedAudio+' vs '+samples)
    const left=mix.getChannelData(0),right=mix.getChannelData(1)
    const pcm=value=>Math.max(-32768,Math.min(32767,Math.round(value*32768)))
    for(let start=0;start<decodedAudio;start+=262144){
      const n=Math.min(decodedAudio-start,262144)
      const raw=new DataView(new ArrayBuffer(4*n))
      for(let j=0;j<n;j++){
        raw.setInt16(4*j,pcm(left[start+j]),true)
        raw.setInt16(4*j+2,pcm(right[start+j]),true)
      }
      const res=await fetch('decoded',{method:'POST',body:raw.buffer,mode:'same-origin'})
      if(!res.ok)throw Error('failed to submit PCM evidence')
    }
  }
  return {adapter:'webcodecs',format:'webm',video:'VP9',audio:audio?'Opus':null,colors,
    width:video.videoWidth,height:video.videoHeight,channels,sampleRate,maxFrameErrorSeconds,maxGridError8,gridChecks,
    delayCompensation:audio?'Opus CodecDelay and DiscardPadding in WebM':null,
    bitrate:config.bitrate,frames,decoded,seconds:measured,samples:decodedAudio,expectedSamples:samples,
    codecDelayNs:delay,discardPaddingNs:discard,clusters:sent,cues:cues.length}
}
let browser
try{
  await new Promise((resolve,reject)=>{server.once('error',reject);server.listen(0,'127.0.0.1',resolve)})
  origin='http://127.0.0.1:'+server.address().port
  browser=await openGPU()
  const page=await browser.newPage({serviceWorkers:'block'})
  page.on('requestfailed',req=>{
    const name=req.url().split('/').at(-1)
    failure=name+' '+req.failure()?.errorText
  })
  await page.route('**/*',route=>route.request().url().startsWith(origin+key)?route.continue():route.abort())
  await page.goto(origin+key)
  const report=await page.evaluate(deliver,settings)
  fs.fsyncSync(file)
  if(sourceFiles.size!==settings.frames)throw Error('missing frame reads before delivery')
  console.log(JSON.stringify({...report,ok:true,bytes:bytesWritten,browser:browser.version(),
    pngFrames:sourceFiles.size,pngBytes,imageSource:'no-store image URLs'}))
}catch(e){console.log(JSON.stringify({ok:false,error:('Media '+lastMedia+' after '+bytesWritten+' output bytes, '+failure+' '+String(e?.stack||e)).slice(0,3000)}));process.exitCode=1}
finally{
  if(browser)await browser.close()
  if(server.listening){server.closeAllConnections();server.close()}
  fs.closeSync(file)
  if(decoded!==null)fs.closeSync(decoded)
}
