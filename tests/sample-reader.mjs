// Share a single stereo source between an offline graph and an AudioWorklet.
import {serve,openGPU,observe} from './harness.mjs'
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const [base,ref]=process.argv.slice(2),args=JSON.parse(readFileSync(ref))
const host=await serve(base,{fixture:true})
let browser
try{
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage()
  const errors=observe(page)
  await page.route('**/mix.mjs',route=>route.fulfill({
    body:readFileSync(new URL('./cinema-mix.mjs',import.meta.url)),contentType:'text/javascript'}))
  await page.goto(host.url)
  const proof=await page.evaluate(async({library,config,build,samples,events})=>{
    const [player,{soundtrack},{Mixer}]=await Promise.all([import('./player.js'),import('./mix.mjs'),import('./audio.mjs')])
    const module=await WebAssembly.compileStreaming(fetch('./player_bg.wasm'))
    await player.default({module_or_path:module})
    const plugins={sourceLib:{manifest:{dsp:library},grants:['audio.dsp']}}
    const bank=new player.SoundBank(player.SoundBank.link(JSON.stringify(config),JSON.stringify({sourceLib:library})))
    const source=new Uint8Array(await (await fetch('./audio/reed.wav')).arrayBuffer())
    let denial
    try{bank.clip('once')}catch(e){denial=String(e)}
    bank.bindSample('reed',source)
    const clip=bank.clip('once')
    if(clip[0]!==12000/32768||clip[1]!==0||clip.slice(2*1920).some(Boolean))
      throw Error('cropped finite source mismatch')

    const pcm=bank.mix(JSON.stringify({samples,events}))
    let blockError=0
    for(let i=0;i<samples;i+=137){
      const packet=bank.stream(i?'':JSON.stringify(events),Math.min(137,samples-i))
      for(let j=0;j<packet.length;j++)blockError=Math.max(blockError,Math.abs(pcm[2*i+j]-packet[j]))
    }
    bank.free()
    const q=Int16Array.from(pcm,x=>Math.sign(x)*Math.round(Math.abs(x)*32768))
    const hash=await crypto.subtle.digest('SHA-256',q)
    const sha256=[...new Uint8Array(hash)].map(x=>x.toString(16).padStart(2,'0')).join('')
    let pos=0,filmError=0
    const listeners=[{sample:0,eye:[0,0,0],target:[0,0,-1],gains:{master:1}}]
    const mix=await soundtrack({samples,offset:0,events:events.map((e,i)=>({...e,id:'e'+i})),listeners},
      config,build,async chunk=>{
        for(const x of chunk)filmError=Math.max(filmError,Math.abs(x-pcm[pos++]))
      },plugins)
    if(pos!==samples*2)throw Error('short film')
    const prefs={sound:true,volume:1,effects:1,music:1,ambient:1,ui:1,dialogue:1}
    const m=new Mixer(config,prefs,build,undefined,module,plugins)
    const ctx=new AudioContext({sampleRate:44100})
    try{
      m.install(ctx)
      await ctx.resume()
      await m.preload()
      await m.graphs?.stream?.load
      if(m.errors.length)throw Error(m.errors.join(' '))
      const at=ctx.currentTime+.075
      m.play('pad',{instance:'leaf'},at)
      m.graphs.play(null,{parameter:'speed',value:2},at+.13)


      let live,peak=0
      for(let i=0;i<150;i++){
        await new Promise(r=>setTimeout(r,25))
        if(m.errors.length)throw Error(m.errors.join(' '))
        const state=m.graphs.inspect()
        live=state.continuous
        peak=Math.max(peak,state.meters.effects.peak)
        if(live.state?.edits===1 && peak>.01 && live.state.active[0]?.readers.clip.wraps>=4)break
      }
      m.graphs.play(null,{stop:'leaf'},ctx.currentTime+.045)
      return {live,peak,filmError,blockError,sha256,denial,
        film:{peak:mix.peak,frames:mix.samples,voices:mix.continuous.state.starts,edits:mix.continuous.state.edits}}
    }finally{await ctx.close()}
  },args)
  assert.deepEqual(errors,[])
  assert.equal(proof.sha256,args.expected)
  assert(proof.denial.includes('missing PCM'))
  assert.equal(proof.blockError,0)
  assert(proof.filmError<1e-5)
  assert.equal(proof.film.frames,args.samples)
  assert.equal(proof.film.voices,1)
  assert.equal(proof.film.edits,2)
  assert.equal(proof.live.deviceRate,44100)
  assert.equal(proof.live.state.edits,1)
  assert.equal(proof.live.state.starts,1)
  const reader=proof.live.state.active[0].readers.clip
  assert.equal(reader.file,'reed')
  assert.equal(reader.sourceRate,44100)
  assert(reader.wraps>=4&&reader.frame>=441&&reader.frame<2205)
  assert(proof.peak>.01&&proof.peak<.5)


  // The player verifies bytes before letting the graph see them.
  await page.route('**/audio/reed.wav',async route=>{
    const response=await route.fetch()
    const bytes=Buffer.from(await response.body())
    bytes[bytes.length-1]^=1
    await route.fulfill({response,body:bytes})
  })
  proof.changedFile=await page.evaluate(async({config,build})=>{
    const {Mixer}=await import('./audio.mjs')
    const module=await WebAssembly.compileStreaming(fetch('./player_bg.wasm'))
    const m=new Mixer({graphs:{once:config.graphs.once}},{sound:true},build,undefined,module)
    await m.preload()
    return m.errors
  },args)
  assert(proof.changedFile.some(e=>e.includes('digest mismatch')),JSON.stringify(proof.changedFile))
  console.log(JSON.stringify(proof))
}finally{
  await browser?.close()
  await host.close()
}
