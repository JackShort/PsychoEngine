// Exercise the exported player, its actual worklet, and film mix in a muted browser.
import {serve,openGPU,observe} from './harness.mjs'
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const [base,ref]=process.argv.slice(2)
const args=JSON.parse(readFileSync(ref))
const host=await serve(base,{fixture:true})
let browser
try{
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage()
  const errors=observe(page)
  await page.route('**/mix.mjs',route=>route.fulfill({
    body:readFileSync(new URL('./cinema-mix.mjs',import.meta.url)),contentType:'text/javascript'}))
  await page.goto(host.url)
  const proof=await page.evaluate(async({library,config,build,samples})=>{
    const [player,{soundtrack},{Mixer}]=await Promise.all([import('./player.js'),import('./mix.mjs'),import('./audio.mjs')])
    const module=await WebAssembly.compileStreaming(fetch('./player_bg.wasm'))
    await player.default({module_or_path:module})
    const plugins={trimLib:{manifest:{dsp:library},grants:['audio.dsp']}}
    const events=[{sample:831,cue:'engine',instance:'voice'},{sample:2417,parameter:'rpm',value:1},
      {sample:3434,parameter:'rpm',value:.45},{sample:41642,stop:'voice'}]
    const bank=new player.SoundBank(player.SoundBank.link(JSON.stringify(config),JSON.stringify({trimLib:library})))
    const pcm=bank.mix(JSON.stringify({samples,events}))
    let blockError=0
    for(let i=0;i<samples;i+=127){
      const packet=bank.stream(i?'':JSON.stringify(events),Math.min(127,samples-i))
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
      m.play('engine',{instance:'voice'},at)
      m.graphs.play(null,{parameter:'rpm',value:1},at+.1)
      let status,peak=0
      for(let i=0;i<200;i++){
        await new Promise(r=>setTimeout(r,25))
        if(m.errors.length)throw Error(m.errors.join(' '))
        const state=m.graphs.inspect()
        status=state.continuous
        peak=Math.max(peak,state.meters.effects.peak)
        if(status?.state?.edits===1&&peak>.01)break
      }
      m.graphs.play(null,{stop:'voice'},ctx.currentTime+.1)
      for(let i=0;i<120;i++){
        await new Promise(r=>setTimeout(r,25))
        status=m.graphs.inspect().continuous
        if(status?.state?.stops===1&&!status.state.active.length)break
      }
      // Exercise the real stream clock after the musical proof. Two stale
      // commands are intentional. Neither may contaminate the other count.
      const stream=m.graphs.stream
      const waitFor=async(predicate)=>{
        for(let i=0;i<120;i++){
          if(m.errors.length)throw Error(m.errors.join(' '))
          const s=stream.status
          if(predicate(s))return s
          await new Promise(r=>setTimeout(r,25))
        }
        throw Error('No timing response: '+JSON.stringify(stream.status))
      }
      const listener={eye:[1,0,0],target:[1,0,-1],roll:0,cut:false}
      m.graphs.listener(listener,ctx.currentTime)
      const prompt=await waitFor(s=>s.timing?.listener.received===1)
      stream.queue({sample:0,listener:{...listener,cut:true}})
      const pose=await waitFor(s=>s.timing?.listener.received===2)
      stream.queue({sample:0,parameter:'rpm',value:.33})
      const edit=await waitFor(s=>s.timing?.transport.received===pose.timing.transport.received+1)
      stream.reset()
      const reset=await waitFor(s=>s.timing?.epoch===edit.timing.epoch+1)
      const clock={prompt:prompt.timing,pose:pose.timing,edit:edit.timing,reset:reset.timing,
        listenerLeadSamples:prompt.listenerLeadSamples,aggregateLate:reset.late}
      return {status,peak,filmError,blockError,sha256,mix,clock}
    }finally{await ctx.close()}
  },args)
  assert.deepEqual(errors,[])
  assert.equal(proof.sha256,args.expected)
  assert.equal(proof.blockError,0)
  assert(proof.filmError<1e-5)
  assert.equal(proof.mix.continuous.state.stops,1)
  assert.equal(proof.status.state.edits,1)
  assert.equal(proof.status.state.stops,1)
  assert.equal(proof.status.state.active.length,0)
  assert.equal(proof.status.deviceRate,44100)
  const {prompt,pose,edit,reset,listenerLeadSamples,aggregateLate}=proof.clock
  assert(listenerLeadSamples>=576)
  assert.equal(pose.listener.late,prompt.listener.late+1)
  assert.equal(pose.listener.cuts,1)
  assert.equal(pose.listener.backward,1)
  assert.equal(pose.transport.late,prompt.transport.late)
  assert.equal(edit.transport.late,pose.transport.late+1)
  assert.equal(edit.listener.late,pose.listener.late)
  assert.equal(aggregateLate,reset.listener.late+reset.transport.late)
  assert.equal(reset.epoch,edit.epoch+1)
  assert(reset.device.quanta>0)
  assert(proof.peak>.01)
  console.log(JSON.stringify(proof))
}finally{
  await browser?.close()
  await host.close()
}
