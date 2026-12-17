// Verify a recorded take in a compiled review. Local files only, no WebGPU.
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const [root,take]=process.argv.slice(2).map(v=>path.resolve(v))
const hash=v=>createHash('sha256').update(v).digest('hex')
const receipt=JSON.parse(fs.readFileSync(path.join(take,'receipt.json')))
const data=JSON.parse(fs.readFileSync(path.join(root,'review.json')))
const {game,build,profile,hashes}=receipt
assert.equal(data.human,'pending')
assert.equal(data.games[game].builds[build].manifest,receipt.manifestSha256)
const bytes={}
for(const [name,expected] of Object.entries({'take.webm':hashes.video,'mix.wav':hashes.audio,
  'timeline.json':hashes.timeline,'recipe.json':hashes.plan})){
  const buffer=fs.readFileSync(path.join(take,name))
  assert.equal(hash(buffer),expected)
  bytes[name]=buffer
}
const entry=process.env.PSYCHOENGINE_PLAYWRIGHT||
  (process.env.NODE_LIB&&path.join(process.env.NODE_LIB,'playwright','index.mjs'))
const {chromium}=await import(entry?pathToFileURL(entry).href:'playwright')
const browser=await chromium.launch({headless:true,executablePath:process.env.CHROMIUM||undefined,
  args:['--mute-audio','--disable-gpu','--disable-software-rasterizer','--disable-features=WebGPU,Vulkan','--disable-background-networking']})
try{
  const page=await browser.newPage({offline:true,serviceWorkers:'block',viewport:{width:1440,height:970}})
  const url=pathToFileURL(path.join(root,'index.html')).href
  const errors=[],reports={}
  page.on('request',r=>{if(!r.url().startsWith(pathToFileURL(root).href+'/'))errors.push('non-local request')})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text().slice(0,200))})
  page.setDefaultTimeout(8000)
  for(const source of ['video','audio']){
    const id=data.items.findIndex(i=>i.source===source&&i.game===game&&i.build===build&&
      i.profile===profile&&i.sha256===hashes[source])
    assert(id!==-1,'missing matching '+source)
    const file=path.resolve(root,data.items[id].file)
    assert(file.startsWith(root+path.sep))
    assert.equal(hash(fs.readFileSync(file)),hashes[source])
    await page.goto(url+'#frame/'+id)
    await page.waitForFunction(source=>document.querySelector('.frame '+source)?.readyState>=1,source)
    const report=await page.locator('.frame '+source).evaluate(async el=>{
      const {duration}=el
      if(!el.paused||!el.controls||!Number.isFinite(duration)||duration<=0)throw Error('Invalid offline player')
      // Keep native controls and mute only this test browser.
      const seek=position=>new Promise((resolve,reject)=>{
        const timer=setTimeout(()=>reject(Error('Seek timeout')),4000)
        el.onseeked=()=>{clearTimeout(timer);resolve()}
        el.currentTime=position
      })
      const video=el instanceof HTMLVideoElement
      if(!video)await seek(duration*.15)
      const start=el.currentTime
      let n=0,last=0,maxFrameMs=0
      if(video)el.requestVideoFrameCallback(function frame(_,metadata){
        n++
        maxFrameMs=Math.max(maxFrameMs,(metadata.mediaTime-last)*1000)
        last=metadata.mediaTime
        if(!el.ended)el.requestVideoFrameCallback(frame)
      })
      await el.play()
      if(video){
        await new Promise((resolve,reject)=>{
          const timer=setTimeout(()=>reject(Error('Interrupted video playback')),(duration+5)*1000)
          el.onended=()=>{clearTimeout(timer);resolve()}
        })
      }else await new Promise(res=>setTimeout(res,600))
      el.pause()
      const elapsed=el.currentTime-start
      const quality=el.getVideoPlaybackQuality?.()
      await seek(duration*.78)
      return {duration,elapsed,seek:el.currentTime,audioBytes:el.webkitAudioDecodedByteCount,
        ...(video?{frames:quality.totalVideoFrames,dropped:quality.droppedVideoFrames,
          dimensions:[el.videoWidth,el.videoHeight],frameCallbacks:n,maxFrameMs}: {})}
    })
    reports[source]={...report,id}
    const reference=source==='video'?receipt.playback.seconds:receipt.playback.audio.seconds
    assert(Math.abs(report.duration-reference)<.05&&report.elapsed>.25&&Math.abs(report.seek-report.duration*.78)<.1)
    if(source==='video'){
      assert.deepEqual(report.dimensions,receipt.playback.size)
      assert(report.frames>2&&report.frameCallbacks>2&&report.elapsed>report.duration-.1)
    }
  }
  // Redecode the exact reviewed Opus stream in a second, offline browser.
  // This PCM match is codec-build specific. A different decoder can round differently.
  const decoded=await page.evaluate(async base64=>{
    const sound=await new OfflineAudioContext(2,1,48000).decodeAudioData(Uint8Array.fromBase64(base64).buffer)
    const channels=Array.from({length:sound.numberOfChannels},(_,i)=>sound.getChannelData(i))
    const data=new DataView(new ArrayBuffer(sound.length*channels.length*2))
    let offset=0
    for(let i=0;i<sound.length;i++){
      for(const ch of channels){
        data.setInt16(offset,Math.max(-32768,Math.min(32767,Math.round(ch[i]*32768))),true)
        offset+=2
      }
    }
    return new Uint8Array(data.buffer).toBase64()
  },bytes['take.webm'].toString('base64'))
  const pcm=Buffer.from(decoded,'base64')
  assert(pcm.equals(bytes['mix.wav'].subarray(44))&&pcm.some(x=>x!==0))
  assert.deepEqual(errors,[])
  console.log(JSON.stringify({game,build,profile,hashes,reports,offline:true,decodedPcmSha256:hash(pcm),
    browser:browser.version(),human:'pending'}))
}finally{
  await browser.close()
}
