// Browser proof for tests/audio.py. The physical output stays muted.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {serve,openGPU,delay} from './harness.mjs'

const [root,app,reference]=process.argv.slice(2)
const {clips,config}=JSON.parse(readFileSync(reference))
const host=await serve(root)
const files=await serve(app,{fixture:true})
const errors=[]
let browser
function observe(page){
  page.on('pageerror',e=>errors.push(e.message))
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
}
async function live(){
  const page=await browser.newPage({viewport:{width:800,height:540}})
  observe(page)
  const workers=[]
  page.on('worker',w=>workers.push(w.url()))
  await page.goto(host.url)
  await page.evaluate(async()=>{
    const main=document.querySelector('script[type=module]').src
    window.readGame=(await import(main)).inspect
  })
  const wait=async(check,label,ms=30000)=>{
    const stop=performance.now()+ms
    let state
    do{
      state=await page.evaluate(()=>window.readGame())
      const issue=state.failure||state.audio?.errors?.[0]||errors[0]
      if(issue)throw Error(issue)
      if(check(state))return state
      await delay(30)
    }while(performance.now()<stop)
    throw Error('Timeout '+label+' '+JSON.stringify([state.phase,state.tick,state.audio]))
  }
  const menu=await wait(s=>s.phase==='menu'&&s.ui.focus==='begin'&&s.audio?.graphs?.ready&&s.audio.files.length,'menu')
  assert(workers.some(url=>url.endsWith('/audio-graphs.mjs')),'expected off-main-thread source generation')
  assert.equal(menu.audio.decodedRate,16000)
  assert.equal(menu.audio.decodePolicy,'source')
  assert.deepEqual(menu.audio.decodedRates,[16000])
  assert.equal(menu.audio.decodedBytes,16000)
  for(const clip of menu.audio.graphs.clips){
    assert.equal(clip.digest,clips[clip.id].digest)
    assert.equal(clip.frames,clips[clip.id].frames)
  }
  await page.keyboard.press('Enter')
  const start=await wait(s=>s.phase==='playing'&&s.audio.graphs.scheduled>0,'bell')
  const first=start.audio.graphs.history.find(h=>h.cue==='bell')
  assert.equal(first.eventSample,2520)
  assert.equal(first.bus,'effects')
  assert.equal(first.sourceClipped,0)
  await page.keyboard.press('Space')
  const reply=await wait(s=>s.audio.graphs.history.some(h=>h.cue==='answer')&&
    s.audio.graphs.meters?.master?.peak>0.00001,'reply')
  const sound=reply.audio
  assert.equal(sound.state,'running')
  assert.equal(sound.physicalOutput,'unmeasured')
  assert.equal(sound.graphs.dropped,0)
  assert.equal(sound.graphs.reverb?.zone,'hall')
  assert(Math.abs(sound.graphs.reverb.target-.55)<.000001)
  assert.equal(sound.decodedFiles[0].bytes,16000)
  assert.equal(sound.decodedFiles[0].frames,4000)
  assert(sound.graphs.active.some(v=>v.looping&&v.graph==='air'))
  assert(sound.active.some(v=>v.name==='ambient-0'&&v.bus==='ambient'))
  const answer=sound.graphs.history.find(h=>h.cue==='answer')
  assert.equal(answer.graph,'bell')
  assert.equal(answer.bus,'ui')
  assert.equal(answer.pitch,1.25)
  assert(sound.graphs.meters.master.rms>0)
  assert.equal(sound.graphs.meters.master.clipped,0)
  const result={worker:true,clips:sound.graphs.clips.length,meter:sound.graphs.meters.master,
    decoded:sound.decodedBytes,scheduled:sound.graphs.scheduled,first:first.eventSample,
    physicalOutput:sound.physicalOutput}
  await page.close()
  return result
}

async function film(){
  const page=await browser.newPage()
  observe(page)
  await page.route('**/mix.mjs',async route=>route.fulfill({
    body:readFileSync(new URL('./cinema-mix.mjs',import.meta.url)),contentType:'text/javascript'}))
  await page.goto(files.url)
  const result=await page.evaluate(async config=>{
    const player=await import('./player.js')
    await player.default()
    const {soundtrack}=await import('./mix.mjs')
    const {build}=await (await fetch('./manifest.json')).json()
    const bank=new player.SoundBank(JSON.stringify(config))
    const clip=bank.clip('bell')
    const events=[{id:'start',cue:'bell',sample:1200,offsetSamples:120},
      {id:'reply',cue:'answer',sample:7000,at:[1,0,-2]},
      {id:'file',cue:'beep',sample:37000,bus:'dialogue'}]
    const listeners=[{sample:0,eye:[0,0,0],target:[0,0,-1],gains:{master:1}},
        {sample:10000,cut:true,eye:[2,0,0],target:[2,0,-1],gains:{master:1}}]
    const reference=bank.mix(JSON.stringify({samples:54000,loops:false,events:[events[0]],listeners}))
    bank.free()
    async function mix(stem,offset=0,samples=54000,base=config){
      const chunks=new Float32Array(samples*2)
      let count=0
      const report=await soundtrack({samples,offset,events,listeners,stem},base,build,
        async c=>{chunks.set(c,count);count+=c.length})
      if(count!==samples*2)throw Error('Short PCM render')
      return {report,chunks}
    }
    const dry=await mix('effects',0,54000,{...config,graphMix:{...config.graphMix,zones:[]}})
    const effects=await mix('effects')
    let err=0,roomError=0,tail=0
    for(let i=0;i<effects.chunks.length;i++){
      err=Math.max(err,Math.abs(dry.chunks[i]-(clip[i-2*1320]??0)))
      roomError=Math.max(roomError,Math.abs(effects.chunks[i]-reference[i]))
      if(i>=2*1320+clip.length)tail=Math.max(tail,Math.abs(effects.chunks[i]))
    }
    const full=await mix(null),crop=await mix(null,12233,29000)
    let seekError=0
    for(let i=0;i<crop.chunks.length;i++){
      seekError=Math.max(seekError,Math.abs(crop.chunks[i]-full.chunks[12233*2+i]))
    }
    const ui=await mix('ui')
    const energy=(a,b,c)=>{
      let sum=0
      for(let i=a;i<b;i++)sum+=ui.chunks[i*2+c]**2
      return Math.sqrt(sum/(b-a))
    }
    // Hold a separate live device clock still so catch-up scheduling,
    // oversubscription and diagnostics can be checked without timer races.
    const {Mixer,decodePcm}=await import('./audio.mjs')
    // Keep source length exact even for rates above and below both the
    // film clock and the device clock. Check stereo channels independently.
    const pcmClocks=[]
    for(const hz of [8000,16000,22050,44100,48000,96000]){
      const n=hz+(hz===48000?0:1)
      const raw=new ArrayBuffer(44+4*n),v=new DataView(raw)
      const word=(p,x)=>v.setUint16(p,x,true),size=(p,x)=>v.setUint32(p,x,true)
      v.setUint32(0,0x52494646)
      size(4,36+4*n)
      v.setUint32(8,0x57415645)
      v.setUint32(12,0x666d7420)
      size(16,16);word(20,1);word(22,2);size(24,hz);size(28,hz*4);word(32,4);word(34,16)
      v.setUint32(36,0x64617461)
      size(40,n*4)
      for(let i=0;i<n*2;i++)word(44+i*2,i*5741)
      const audio=decodePcm(raw)
      let max=0
      for(let ch=0;ch<2;ch++){
        const samples=audio.getChannelData(ch)
        for(let i=0;i<n;i++)
          max=Math.max(max,Math.abs(samples[i]-v.getInt16(44+4*i+ch*2,true)/32768))
      }
      pcmClocks.push([audio.sampleRate,audio.length,audio.numberOfChannels,max])
    }
    const ctx=new AudioContext({sampleRate:44100})
    await ctx.suspend()
    const m=new Mixer({...config,ambient:null,graphMix:{...config.graphMix,voices:2}},
        {sound:true,volume:1},build)
    m.install(ctx)
    await m.preload()
    m.scene('playing')
    const e=(tick,id,data={})=>({tick,kind:'audio',detail:{id,cue:'bell',...data}})
    m.events([e(2,'low',{offsetSamples:100}),e(10,'peer',{offsetSamples:600})],11)
    m.events([e(11,'low'),e(11,'invalid',{offsetSamples:999}),e(11,'extra'),
      e(11,'high',{priority:4})],11)
    m.events([e(1,'stale')],20)
    const graph=m.inspect().graphs
    const diagnostics={delta:graph.history[1].clockSample-graph.history[0].clockSample,
      reasons:graph.drops.map(d=>d.reason),active:graph.active.filter(v=>!v.ending).length}
    m.scene('menu',0,true)
    diagnostics.remaining=m.inspect().graphs.active.filter(v=>!v.ending).length
    await ctx.close()
    return {err,roomError,tail,seekError,diagnostics,pcmClocks,...full.report,before:[energy(7300,9700,0),energy(7300,9700,1)],
      after:[energy(10700,13100,0),energy(10700,13100,1)]}
  },config)
  assert.equal(result.voices,3)
  assert.deepEqual(result.pcmClocks,[8000,16000,22050,44100,48000,96000].map(hz=>[hz,hz+(hz===48000?0:1),2,0]))
  assert.equal(result.maxDriftSamples,0)
  assert.equal(result.clipped,0)
  assert(result.peak>.03&&result.peak<1)
  assert.deepEqual(result.files,['tone'])
  assert(result.err<1e-6,'source playback changed '+result.err)
  assert(result.seekError<1e-6,'pre-roll changed output '+result.seekError)
  assert(result.tail>0.000001,'missing room decay')
  assert(result.roomError<1e-5,'room response mismatch '+result.roomError)
  assert.deepEqual(result.diagnostics,{delta:6900,reasons:['duplicate','invalidEvent',
    'voiceLimit','stolen','late'],active:2,remaining:0})
  assert(result.before[1]>result.before[0]&&result.after[0]>result.after[1],
    'listener cut should reverse the apparent direction')
  await page.close()
  return result
}

try{
  browser=await openGPU({args:['--mute-audio']})
  const proof={live:await live(),film:await film()}
  assert.deepEqual(errors,[])
  console.log(JSON.stringify(proof))
}finally{
  await browser?.close()
  await Promise.all([host.close(),files.close()])
}
