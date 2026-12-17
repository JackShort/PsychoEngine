// Synthetic fixtures only. Use the packaged player, the engine film mixer
// and a muted, device-rate worklet. No external media or microphone.
import {pathToFileURL} from 'node:url'
import {resolve} from 'node:path'
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'

const [base,ref,home] = process.argv.slice(2)
const tools = home ? pathToFileURL(resolve(home,'tests')+'/') : new URL('../../../tests/',import.meta.url)
const {serve,openGPU,observe}=await import(new URL('harness.mjs',tools))
const input=JSON.parse(readFileSync(ref))
const server=await serve(base,{fixture:true})
let browser
try {
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage()
  const errors=observe(page)
  await page.route('**/film.mjs', route=>route.fulfill({
    body:readFileSync(new URL('cinema-mix.mjs',tools)),
    contentType:'text/javascript'}))
  await page.goto(server.url)
  const proof=await page.evaluate(async({config,plugin,files,samples,events,build,hold})=>{
    const [player,{soundtrack},{Mixer}]=await Promise.all([
      import('./player.js'),import('./film.mjs'),import('./audio.mjs')])
    const module=await WebAssembly.compileStreaming(fetch('./player_bg.wasm'))
    await player.default({module_or_path:module})
    const plugins={audio:{manifest:{dsp:plugin},grants:['audio.dsp']}}
    const bank=new player.SoundBank(player.SoundBank.link(
      JSON.stringify(config),JSON.stringify({audio:plugin})))
    for(const file of files){
      const res=await fetch('./audio/'+file+'.wav')
      if(!res.ok)throw Error('missing graph sample '+file)
      bank.bindSample(file,new Uint8Array(await res.arrayBuffer()))
    }
    const pcm=bank.mix(JSON.stringify({samples,events}))
    let blockError=0
    const timings=[]
    for(let i=0;i<samples;i+=137){
      const start=performance.now()
      const b=bank.stream(i?'':JSON.stringify(events),Math.min(137,samples-i))
      timings.push(performance.now()-start)
      for(let j=0;j<b.length;j++)blockError=Math.max(blockError,Math.abs(pcm[2*i+j]-b[j]))
    }
    bank.free()
    timings.sort((a,b)=>a-b)
    const timing={at:'SoundBank.stream, browser main thread',unit:'ms',framesPerBlock:137,
      blocks:timings.length,mean:timings.reduce((a,b)=>a+b,0)/timings.length,
      p95:timings[Math.floor(.95*timings.length)],peak:timings.at(-1)}
    const q=Int16Array.from(pcm,x=>Math.sign(x)*Math.round(Math.abs(x)*32768))
    const hash=await crypto.subtle.digest('SHA-256',q)
    const sha256=[...new Uint8Array(hash)].map(x=>x.toString(16).padStart(2,'0')).join('')

    const listeners=[{sample:0,eye:[0,0,0],target:[0,0,-1],gains:{master:1}}]
    let pos=0,filmError=0
    const film=await soundtrack({samples,offset:0,listeners,events:events.map((v,i)=>({...v,id:'row'+i}))},
        config,build,async part=>{
          for(const x of part)filmError=Math.max(filmError,Math.abs(x-pcm[pos++]))
        },plugins)
    if(pos!==samples*2)throw Error('incomplete film samples')
    if(hold)return {sha256,blockError,filmError,timing,film:{samples:film.samples,peak:film.peak,
      maxDriftSamples:film.maxDriftSamples,starts:film.continuous.state.starts,
      edits:film.continuous.state.edits,stops:film.continuous.state.stops,
      drops:film.continuous.state.dropped}}
    const settings={sound:true,volume:1,music:1,effects:1,dialogue:1,ambient:1,ui:1}
    const mixer=new Mixer(config,settings,build,undefined,module,plugins)
    const ctx=new AudioContext({sampleRate:44100})

    try {
      mixer.install(ctx)
      await ctx.resume()
      await mixer.preload()
      await mixer.graphs?.stream?.load
      if(mixer.errors.length)throw Error(mixer.errors.join(' '))
      const start=ctx.currentTime+0.25
      for(const event of events){
        const at=start+event.sample/48000
        if(event.parameter||event.stop)mixer.graphs.play(null,event,at)
        else mixer.play(event.cue,event,at)
      }
      let live,music=0,effects=0,peakVoices=0
      for(let i=0;i<200;i++){
        await new Promise(r=>setTimeout(r,25))
        if(mixer.errors.length)throw Error(mixer.errors.join(' '))
        const status=mixer.graphs.inspect()
        live=status.continuous
        peakVoices=Math.max(peakVoices,live.state?.active.length||0)
        music=Math.max(music,status.meters.music.peak)
        effects=Math.max(effects,status.meters.effects.peak)
        if(live.state?.stops===3&&!live.state.active.length)break
      }
      // Exercise the shipping clock mapper separately from device output.
      // An idle period forces a new epoch. A 12-tick catch-up batch
      // spans a full 200 ms, including a pair one sample apart.
      const clock=mixer.graphs
      const inspectBatch=(tick,now,rows)=>{
        clock.batch(rows,tick,now)
        return rows.map(e=>Math.round((clock.time({...e,clockTick:tick},now,now)-now)*48000))
      }
      const fresh=inspectBatch(42,100,[{tick:42}])
      const steady=inspectBatch(43,100+1/60,[{tick:43}])
      const burst=inspectBatch(60,101,[{tick:48},{tick:50,offsetSamples:799},{tick:51},{tick:60}])
      const lookahead={unit:'48 kHz frames',fresh,steady,burst}
      return {sha256,blockError,filmError,timing,lookahead,film:{samples:film.samples,peak:film.peak,
          maxDriftSamples:film.maxDriftSamples,starts:film.continuous.state.starts,
          edits:film.continuous.state.edits},worklet:{rate:live.deviceRate,peakVoices,
          music,effects,stats:live.state,late:live.late,underruns:live.underruns??null}}
    } finally {await ctx.close()}
  },input)
  assert.deepEqual(errors,[])
  assert.equal(proof.sha256,input.expected)
  assert.equal(proof.blockError,0)
  assert(proof.filmError<1e-5)
  assert.equal(proof.film.maxDriftSamples,0)
  if(input.hold) {
    assert.deepEqual([proof.film.starts,proof.film.edits,proof.film.stops,proof.film.drops],
      input.counts??[1,2,1,0])
  } else {
    assert.equal(proof.film.starts,3)
    assert.equal(proof.film.edits,17)
    assert.equal(proof.worklet.rate,44100)
    assert.equal(proof.worklet.late,0)
    const {fresh,steady,burst}=proof.lookahead
    assert.deepEqual(fresh,[2016])
    assert.deepEqual(steady,fresh)
    assert.deepEqual(burst,[432,2831,2832,10032])
    const live=proof.worklet.stats
    assert.deepEqual([live.starts,live.stops,live.edits,live.dropped,live.active.length],[3,3,17,0,0])
    assert(proof.worklet.music>0.01&&proof.worklet.effects>0.01)
    assert.equal(proof.worklet.peakVoices,3)
  }
  console.log(JSON.stringify(proof))
}finally{
  await browser?.close()
  await server.close()
}

