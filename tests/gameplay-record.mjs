// Record the exported player at normal speed with its own live mixer.
// node tests/gameplay-record.mjs EXPORT PLAN.json EMPTY_OUTPUT_PATH
import {serve,openGPU,observe} from './harness.mjs'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {gunzipSync,brotliDecompressSync} from 'node:zlib'
import {spawnSync} from 'node:child_process'
import assert from 'node:assert/strict'

const [root,planFile,out]=process.argv.slice(2).map(v=>path.resolve(v))
const hash=bytes=>createHash('sha256').update(bytes).digest('hex')
const input=fs.readFileSync(planFile)
const {game,build,manifestSha256,profile,width,height,setup,play=[],seconds,scale,cadence}=JSON.parse(input)
const expected=fs.readFileSync(path.join(root,'manifest.json'))
assert.equal(hash(expected),manifestSha256,'manifest differs from the pinned export')
const listing=JSON.parse(expected)
assert.equal(listing.project,game)
assert.equal(listing.build,build)
assert(/^[a-f0-9]{20}$/.test(build))
assert(['compact','standard'].includes(profile))
assert(Number.isFinite(seconds)&&seconds>=2&&seconds<=20)
for(const v of [width,height])assert(Number.isInteger(v)&&v>=240&&v<=2048&&v%2===0)
assert(width*height<=2073600)
assert(!out.startsWith(root+path.sep),'keep output separate from export')
fs.mkdirSync(out)
const file=name=>path.join(out,name)
const save=(name,bytes)=>fs.writeFileSync(file(name),bytes,{flag:'wx'})
const saveReport=(name,data)=>save(name,JSON.stringify(data,null,2)+'\n')
const resources=new Set()
function verify(record){
  const f=path.resolve(root,record.path)
  assert(f.startsWith(root+path.sep)&&fs.realpathSync(f).startsWith(fs.realpathSync(root)+path.sep))
  const raw=fs.readFileSync(f)
  assert.equal(hash(raw),record.sha256,record.path)
  if(fs.existsSync(f+'.gz')){
    const gz=fs.readFileSync(f+'.gz')
    if(record.gzipSha256)assert.equal(hash(gz),record.gzipSha256)
    assert.equal(hash(gunzipSync(gz)),record.sha256)
  }
  if(fs.existsSync(f+'.br')){
    const br=fs.readFileSync(f+'.br')
    if(record.brotli)assert.equal(hash(br),record.brotli.sha256)
    assert.equal(hash(brotliDecompressSync(br)),record.sha256)
  }
  resources.add('/'+record.path)
}
for(const record of [listing.entry,...Object.values(listing.files)])verify(record)
for(const name of ['manifest.json','app-'+build+'/manifest.json'])verify({path:name,sha256:manifestSha256})
console.log('Pinned export',game,build,resources.size)
save('recipe.json',input)
const server=await serve(root)
const browser=await openGPU({args:['--mute-audio','--disable-background-networking']})
const watchdog=setTimeout(()=>{void browser.close()},1000*(seconds+40))
try{
  const page=await browser.newPage({viewport:{width,height},deviceScaleFactor:1,serviceWorkers:'block'})
  const errors=observe(page),actions=[],requests=new Set()
  page.setDefaultTimeout(12000)
  await page.route('**/*',route=>{
    const url=new URL(route.request().url())
    const target=url.pathname==='/'?'/index.html':decodeURIComponent(url.pathname)
    if(!url.href.startsWith(server.url)||!resources.has(target)){
      errors.push('unexpected request '+target)
      return route.abort()
    }
    requests.add(target)
    return route.continue()
  })
  page.on('response',r=>{if(!r.ok()&&r.status()!==304)errors.push(String(r.status()))})
  await page.addInitScript(({profile,scale,cadence})=>{
    localStorage.setItem('game.renderer.profile',profile)
    if(scale!=null)localStorage.setItem('game.renderer.resolution',String(scale))
    if(cadence!=null)localStorage.setItem('game.renderer.cadence',String(cadence))
    // Observe the existing post-limiter analyser's connection once. Restore
    // connect immediately, then tee its output to our own stream at record time.
    const connect=AudioNode.prototype.connect
    AudioNode.prototype.connect=function(...args){
      const result=Reflect.apply(connect,this,args)
      if(this instanceof AnalyserNode&&args[0]===this.context.destination){
        window.__captureBus=this
        AudioNode.prototype.connect=connect
      }
      return result
    }
  },{profile,scale,cadence})
  await page.goto(server.url)
  await page.waitForFunction(()=>['failure','playing','menu'].includes(document.body.dataset.phase),null,{timeout:30000})
  async function inspect(){
    const s=await page.evaluate(async()=> (await import(document.querySelector('script[type=module]').src)).inspect())
    assert.equal(s.game,game)
    assert.equal(s.build,build)
    assert(!s.failure&&!s.errors.length&&!s.audio?.errors.length,JSON.stringify([s.failure,s.errors,s.audio?.errors]))
    assert.deepEqual(errors,[])
    return s
  }
  async function drive(steps){
    for(const [op,arg,extra] of steps){
      const start=Date.now()
      for(;;){
        const s=await inspect()
        const node=s.ui?.semantics.find(n=>n.id===arg&&n.interactive&&!n.disabled)
        if(op==='click'&&node){
          const {x,y,width,height}=node.bounds
          assert(width>0&&height>0)
          await page.mouse.click(x+width/2,y+height/2)
        }else if(op==='point')await page.mouse.click(arg,extra)
        else if(['press','down','up'].includes(op))await page.keyboard[op](arg)
        else if(op==='wait')await page.waitForTimeout(arg)
        else if(op==='phase'&&s.phase===arg||op==='tick'&&s.tick>=arg){/* reached */}
        else{
          assert(['click','phase','tick'].includes(op)&&Date.now()-start<12000,'unmet input '+op+' '+arg)
          await page.waitForTimeout(25)
          continue
        }
        actions.push({op,arg,extra,tick:s.tick,frame:s.metrics.presented?.frame,phase:s.phase})
        break
      }
    }
  }
  await drive(setup)
  const before=await inspect()
  assert.equal(before.phase,'playing')
  assert.equal(before.metrics.graphics.profile,profile)
  assert(before.audio?.running,'the game has no running audio mixer')
  console.log('Recording',profile,before.tick,before.camera?.eye)
  await page.evaluate(async seconds=>{
    const bus=window.__captureBus
    if(!bus||bus.context.state!=='running')throw Error('A live post-limiter analyser was not observed')
    const inspect=(await import(document.querySelector('script[type=module]').src)).inspect
    const surface=document.querySelector('#world')
    const stream=surface.captureStream(30)
    const destination=bus.context.createMediaStreamDestination()
    bus.connect(destination)
    stream.addTrack(destination.stream.getAudioTracks()[0])
    const mimeType='video/webm;codecs=vp8,opus'
    const recorder=new MediaRecorder(stream,{mimeType,videoBitsPerSecond:14000000,audioBitsPerSecond:192000})
    const chunks=[],samples=[]
    const start=performance.now()
    const sample=()=>{
      const {build,phase,tick,audio,camera,metrics,errors,failure}=inspect()
      samples.push({ms:performance.now()-start,build,phase,tick,eye:camera?.eye,focus:camera?.target,
        presented:metrics.presented,profile:metrics.graphics.profile,internal:metrics.graphics.internal,
        audio:{running:audio?.running,time:audio?.time,peak:audio?.peak,scheduled:audio?.scheduled,
          dropped:audio?.dropped,active:audio?.active.map(a=>a.name)},fault:!!(failure||errors.length||audio?.errors.length)})
    }
    const result=new Promise((resolve,reject)=>{
      recorder.onerror=event=>reject(event.error)
      recorder.ondataavailable=event=>chunks.push(event.data)
      recorder.onstop=async()=>{
        try{
          const bytes=new Uint8Array(await new Blob(chunks).arrayBuffer())
          resolve({media:bytes.toBase64(),samples,mimeType:recorder.mimeType,
            size:[surface.width,surface.height],audioHz:bus.context.sampleRate})
        }catch(e){reject(e)}
      }
    })
    recorder.start()
    sample()
    const monitor=setInterval(sample,250)
    setTimeout(()=>{
      clearInterval(monitor)
      sample()
      recorder.stop()
      bus.disconnect(destination)
      for(const track of stream.getTracks())track.stop()
    },seconds*1000)
    window.__reviewCapture=result
  },seconds)
  await drive(play)
  const {media,...capture}=await page.evaluate(()=>window.__reviewCapture)
  const after=await inspect()
  const raw=Buffer.from(media,'base64')
  save('raw.webm',raw)
  saveReport('timeline.json',capture)
  await page.close()
  assert.deepEqual(errors,[])
  const {samples}=capture
  const ticks=[samples[0].tick,samples.at(-1).tick]
  const wallMs=samples.at(-1).ms-samples[0].ms
  assert(ticks[1]>ticks[0]&&Math.abs(wallMs-seconds*1000)<500,'short or interrupted recording')
  assert(samples.length>=seconds*3&&samples.every((s,i)=>s.profile===profile&&s.build===build&&s.phase==='playing'&&
    !s.fault&&s.audio.running&&(!i||s.tick>=samples[i-1].tick)),'invalid game state during capture')
  assert.deepEqual(capture.size,[width,height])
  console.log('Captured',raw.length,'bytes',ticks,'wall',wallMs)
  // Supply finite duration and a seek index. Do not resample, re-encode or mix.
  const processResult=spawnSync(process.env.FFMPEG||'ffmpeg',[
    '-hide_banner','-nostdin','-n','-i',file('raw.webm'),'-map','0:v:0','-map','0:a:0',
    '-c','copy',file('take.webm')],{timeout:12000,encoding:'utf8'})
  if(processResult.error)throw processResult.error
  assert.equal(processResult.status,0,processResult.stderr)
  const video=fs.readFileSync(file('take.webm'))
  const screen=await browser.newPage({offline:true})
  const {pcm,...playback}=await screen.evaluate(async input=>{
    const clip=Uint8Array.fromBase64(input)
    const context=new OfflineAudioContext(2,1,48000)
    const decoded=await context.decodeAudioData(clip.slice().buffer)
    const channels=Array.from({length:decoded.numberOfChannels},(_,i)=>decoded.getChannelData(i))
    const frameCount=decoded.length
    const pcm=new Uint8Array(frameCount*channels.length*2)
    const data=new DataView(pcm.buffer)
    let power=0,peak=0,clipped=0,offset=0
    const windows=[]
    for(let i=0;i<frameCount;i++){
      const second=Math.floor(i/decoded.sampleRate)
      const window=windows[second]??={power:0,count:0}
      for(const ch of channels){
        const x=ch[i]
        peak=Math.max(peak,Math.abs(x))
        if(Math.abs(x)>=1)clipped++
        power+=x*x
        window.power+=x*x
        window.count++
        data.setInt16(offset,Math.max(-32768,Math.min(32767,Math.round(x*32768))),true)
        offset+=2
      }
    }
    const audio={sampleRate:decoded.sampleRate,channels:channels.length,frameCount,seconds:decoded.duration,
      rms:Math.sqrt(power/(frameCount*channels.length)),peak,clipped,perSecond:windows.map(w=>Math.sqrt(w.power/w.count))}
    const el=document.createElement('video')
    el.muted=true
    el.src=URL.createObjectURL(new Blob([clip],{type:'video/webm'}))
    document.body.append(el)
    await new Promise((res,rej)=>{el.onloadeddata=res;el.onerror=()=>rej(Error('Cannot decode video'))})
    const view=document.createElement('canvas')
    view.width=96
    view.height=54
    const ctx=view.getContext('2d',{willReadFrequently:true})
    let previous
    const checks=[]
    for(const share of [.02,.22,.42,.62,.82,.96]){
      await new Promise(res=>{el.onseeked=res;el.currentTime=el.duration*share})
      ctx.drawImage(el,0,0,view.width,view.height)
      const frame=ctx.getImageData(0,0,view.width,view.height).data
      let energy=0,delta=0
      for(let i=0;i<frame.length;i++){
        if((i&3)===3)continue
        energy+=frame[i]
        if(previous)delta+=Math.abs(frame[i]-previous[i])
      }
      const count=frame.length*.75
      checks.push({at:el.currentTime,mean:energy/count,difference:delta/count})
      previous=frame
    }
    URL.revokeObjectURL(el.src)
    return {pcm:pcm.toBase64(),audio,seconds:el.duration,size:[el.videoWidth,el.videoHeight],checks}
  },video.toString('base64'))
  console.log('Playback',JSON.stringify(playback))
  const {audio,checks}=playback
  assert(audio.sampleRate===48000&&audio.channels===2)
  assert(audio.peak>.001&&audio.rms>.0001&&Number.isFinite(audio.rms),'silent or invalid audio')
  assert(Math.abs(playback.seconds-seconds)<.5&&Math.abs(audio.seconds-playback.seconds)<.3)
  assert.deepEqual(playback.size,[width,height])
  assert(checks.every(c=>c.mean>1)&&checks.slice(1).some(c=>c.difference>.5),'blank or static recording')
  const data=Buffer.from(pcm,'base64')
  assert.equal(data.length,audio.frameCount*4)
  const header=Buffer.alloc(44)
  header.write('RIFF')
  header.writeUInt32LE(data.length+36,4)
  header.write('WAVEfmt ',8)
  header.writeUInt32LE(16,16)
  header.writeUInt16LE(1,20)
  header.writeUInt16LE(audio.channels,22)
  header.writeUInt32LE(audio.sampleRate,24)
  header.writeUInt32LE(audio.sampleRate*4,28)
  header.writeUInt16LE(4,32)
  header.writeUInt16LE(16,34)
  header.write('data',36)
  header.writeUInt32LE(data.length,40)
  const wav=Buffer.concat([header,data])
  save('mix.wav',wav)
  const hashes={video:hash(video),audio:hash(wav),raw:hash(raw),plan:hash(input),
    timeline:hash(fs.readFileSync(file('timeline.json')))}
  const receipt={schema:1,game,build,manifestSha256,profile,ticks,wallMs,actions,hashes,playback,
    resources:[...requests].sort(),browser:browser.version(),codec:capture.mimeType,
    sound:{source:'Web Audio post-limiter analyser → Opus in take.webm → decoded stereo PCM16',
      physicalOutput:'unmeasured',before:before.audio.scheduled,after:after.audio.scheduled},
    human:'pending'}
  saveReport('receipt.json',receipt)
  console.log('Saved capture and receipt',hashes.video,hashes.audio)
}finally{
  clearTimeout(watchdog)
  await browser.close()
  await server.close()
}
