// Live play under graphMix.spatial in a muted browser: the exported game
// runs tick by tick as the simulation worker runs it, the real worklet places
// its positional clips, and the probe measures them against the game's
// colliders. Then the film mix of a spatial bank is compared with the
// deterministic Rust mixer.
import {serve,openGPU,observe} from './harness.mjs'
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const [base,ref,dist]=process.argv.slice(2)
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
  const proof=await page.evaluate(async({build,ticks,eye,target,OPEN,SIDE})=>{
    const [player,{soundtrack},{Mixer},{Occlusion}]=await Promise.all([
      import('./player.js'),import('./mix.mjs'),import('./audio.mjs'),import('./audio-graphs.mjs')])
    const module=await WebAssembly.compileStreaming(fetch('./player_bg.wasm'))
    await player.default({module_or_path:module})
    const world=await (await fetch('./world.json')).text()
    const code=new Uint8Array(await (await fetch('./orders.psbc')).arrayBuffer())
    const config=JSON.parse(world).game.play.audio
    const prefs={sound:true,volume:1,effects:1,music:1,ambient:1,ui:1,dialogue:1}
    const sleep=ms=>new Promise(r=>setTimeout(r,ms))

    // Play the game as web/runtime.mjs and web/arcade.mjs do: advance a
    // tick, name and measure its sounds, then hand both to the mixer.
    async function live(rate){
      const game=new player.Game(world,code)
      const m=new Mixer(config,prefs,build,undefined,module,{})
      const ctx=new AudioContext({sampleRate:rate})
      let occlusion
      try{
        m.install(ctx)
        await ctx.resume()
        await m.preload()
        await m.graphs.stream.load
        if(m.errors.length)throw Error(m.errors.join(' '))
        m.scene('playing')
        // Each ear of the 3D effects lane, ahead of the master and limiter.
        const split=ctx.createChannelSplitter(2)
        m.placed.effects.connect(split)
        const ears=[0,1].map(c=>{
          const a=ctx.createAnalyser()
          a.fftSize=32768
          split.connect(a,c)
          return a
        })
        const flat=ctx.createAnalyser()
        flat.fftSize=32768
        m.bus.effects.connect(flat)
        const read=a=>{const d=new Float32Array(a.fftSize);a.getFloatTimeDomainData(d);return d}
        const energy=d=>d.reduce((s,x)=>s+x*x,0)
        occlusion=new Occlusion(player.SoundProbe,m.occlusion)
        const names={},waiting=[],clips={},rows=[]
        let index=0,hum=null,legacy=0
        const began=performance.now()
        for(let tick=1;tick<=ticks.end;tick++){
          game.advance(1)
          const hud=JSON.parse(game.hud())
          const events=JSON.parse(game.events(index))
          index+=events.length
          const measured=occlusion.measure(game,hud.play.camera.eye,events)
          m.update(hud.tick,hud.play)
          m.events(events,hud.tick)
          m.acoustics(measured)
          for(const r of measured||[])rows.push({tick:hud.tick,...r})
          for(const e of events){
            // The knock is a game event that play.audio.events maps to a clip.
            const id=e.kind==='game.knock'?'knock':e.kind==='audio'?JSON.parse(e.detail).id:null
            if(!id)continue
            const row=m.history.at(-1)
            if(!row.placed||row.instance!==e.voice)throw Error('clip left the stream: '+JSON.stringify(row))
            names[id]=e.voice
            waiting.push({id,until:row.time+row.duration+.12})
          }
          // A clip is whole inside the analysers' window once it has ended.
          while(waiting.length&&ctx.currentTime>=waiting[0].until){
            const {id}=waiting.shift()
            const [l,r]=ears.map(read)
            const mono=l.map((x,i)=>x+r[i])
            let rough=0
            for(let i=1;i<mono.length;i++)rough+=(mono[i]-mono[i-1])**2
            clips[id]={left:energy(l),right:energy(r),both:energy(mono),rough:rough/energy(mono)}
            legacy=Math.max(legacy,energy(read(flat)))
          }
          if(tick===ticks.stop-2)hum=m.graphs.inspect().continuous.state.active.find(v=>v.instance==='h')
          if(m.errors.length)throw Error(m.errors.join(' '))
          await sleep(Math.max(0,began+tick*1000/60-performance.now()))
        }
        for(let i=0;i<80&&m.graphs.inspect().continuous.state.active.length;i++)await sleep(25)
        const status=m.graphs.inspect().continuous
        return {clips,names,rows,hum,legacy,status,probe:occlusion.error??null,
          placed:m.history.filter(v=>v.placed).length,graphVoices:[...m.active].filter(v=>v.graph).length}
      }finally{
        occlusion?.free()
        await ctx.close()
        game.free()
      }
    }
    const at48=await live(48000)
    const at44=await live(44100)

    // Film: the offline browser mix of a spatial bank against the Rust mixer.
    const film=async(spatial,zones)=>{
      const audio={...config,graphMix:{...config.graphMix,spatial,...(zones&&{zones})}}
      const samples=48000
      const events=[{id:'a',sample:1000,cue:'hiss',at:OPEN},{id:'b',sample:9000,cue:'hiss',at:SIDE,gain:.7},
        {id:'c',sample:20000,cue:'hiss',at:OPEN,pitch:1.25,spatial:{panning:'pan'}}]
      const listeners=[{sample:0,eye,target,gains:{master:1}}]
      const bank=new player.SoundBank(JSON.stringify(audio))
      const pcm=bank.mix(JSON.stringify({samples,events,listeners:[{eye,target}]}))
      bank.free()
      const render=async()=>{
        const out=new Float32Array(samples*2)
        let pos=0
        const mix=await soundtrack({samples,offset:0,events,listeners},audio,build,async chunk=>{out.set(chunk,pos);pos+=chunk.length})
        if(pos!==samples*2)throw Error('short film')
        return {out,mix}
      }
      const first=await render(),second=await render()
      let error=0,repeat=0,peak=0
      for(let i=0;i<pcm.length;i++){
        error=Math.max(error,Math.abs(first.out[i]-pcm[i]))
        repeat=Math.max(repeat,Math.abs(first.out[i]-second.out[i]))
        peak=Math.max(peak,Math.abs(pcm[i]))
      }
      return {error,repeat,peak,starts:first.mix.continuous?.state?.starts}
    }
    const still={...config.graphMix.spatial,doppler:0}
    const hall=[{id:'hall',center:eye,halfExtents:[40,20,40],send:.5,room:.6}]
    return {at48,at44,
      film:{dry:await film(still),zoned:await film(still,hall),doppler:await film(config.graphMix.spatial,hall)}}
  },args)
  assert.deepEqual(errors,[])
  for(const [rate,run] of [[48000,proof.at48],[44100,proof.at44]]){
    const {clips,names,rows,hum,status}=run
    assert.equal(run.probe,null)
    assert.equal(status.deviceRate,rate)
    // Every positional clip played in the stream, none in the page's own voices.
    assert.equal(run.placed,4)
    assert.equal(run.graphVoices,0)
    assert.equal(run.legacy,0)
    assert.equal(status.state.starts,5)
    assert.equal(status.state.dropped,0)
    assert.equal(status.state.active.length,0)
    // The probe found the shell around one source and nothing before the others.
    const of=id=>rows.filter(r=>r.voice===names[id])
    for(const id of ['boxed','knock'])assert(of(id).length>=3&&of(id).every(r=>r.obstruction[0]<=.2+1e-6&&r.obstruction[1]<=1000),JSON.stringify(of(id)))
    for(const id of ['open','side'])assert(of(id).length>=3&&of(id).every(r=>r.obstruction[0]===1),id)
    assert.equal(of('boxed')[0].tick,args.ticks.boxed)
    assert.equal(of('knock')[0].tick,args.ticks.knock)
    // Behind the collider the same clip is quieter and duller.
    for(const id of ['boxed','knock']){
      assert(clips.open.both>10*clips[id].both,JSON.stringify(clips))
      assert(clips[id].rough<.5*clips.open.rough,JSON.stringify(clips))
    }
    // Each ear follows the side the source is on.
    assert(clips.side.right>1.5*clips.side.left,JSON.stringify(clips.side))
    assert(clips.boxed.right>clips.boxed.left&&clips.open.left>clips.open.right,JSON.stringify(clips))
    // The sustained voice behind the shell was measured too.
    assert(hum&&hum.obstruction[0]<=.2+1e-4,JSON.stringify(hum))
    assert(rows.some(r=>r.voice==='h'&&r.obstruction[0]<=.2+1e-6))
  }
  // Film plays positional clips through the same renderer. With no Doppler
  // range to reserve it is the Rust mix, zone reverb included and not doubled.
  const {dry,zoned,doppler}=proof.film
  for(const f of [dry,zoned,doppler]){
    assert.equal(f.repeat,0)
    assert.equal(f.starts,3)
    assert(f.peak>.02)
  }
  assert(dry.error<1e-5,JSON.stringify(dry))
  assert(zoned.error<1e-5,JSON.stringify(zoned))
  // Last, the exported player itself: its worker measures, its page forwards.
  const site=await serve(dist)
  try{
    const game=await browser.newPage({viewport:{width:960,height:540}})
    const problems=observe(game)
    await game.goto(site.url)
    const inspect=()=>game.evaluate(async()=>(await import(document.querySelector('script[type=module]').src)).inspect())
    const until=async(what,test)=>{
      for(let i=0;i<600;i++){
        const s=await inspect()
        if(s.failure)throw Error(s.failure)
        if(await test(s))return s
        await new Promise(r=>setTimeout(r,25))
      }
      throw Error('The player never reached '+what)
    }
    await until('the menu',async s=>{
      const node=s.phase==='menu'&&s.ui?.semantics.find(n=>n.id==='begin'&&n.interactive&&!n.disabled)
      if(!node)return false
      await game.mouse.click(node.bounds.x+node.bounds.width/2,node.bounds.y+node.bounds.height/2)
      return true
    })
    const seen={tick:0,hum:null,placed:new Set(),starts:0,errors:[]}
    await until('the end of the scene',s=>{
      if(s.phase!=='playing')return false
      seen.tick=s.tick
      seen.errors=[...s.errors,...(s.audio?.errors||[])]
      const stream=s.audio?.graphs?.continuous
      seen.starts=stream?.state?.starts??seen.starts
      for(const row of s.audio?.history||[])if(row.placed)seen.placed.add(row.instance)
      const hum=stream?.state?.active.find(v=>v.instance==='h')
      if(hum&&(!seen.hum||hum.obstruction[0]<seen.hum.obstruction[0]))seen.hum=hum
      return s.tick>=args.ticks.end+20
    })
    assert.deepEqual(problems,[])
    assert.deepEqual(seen.errors,[])
    assert(seen.tick>=args.ticks.end,JSON.stringify(seen))
    assert.equal(seen.starts,5)
    assert.equal(seen.placed.size,4)
    // Only a row measured in the worker can have closed this voice.
    assert(seen.hum&&seen.hum.obstruction[0]<.25,JSON.stringify(seen.hum))
    proof.player={tick:seen.tick,starts:seen.starts,placed:[...seen.placed],hum:seen.hum}
  }finally{await site.close()}
  console.log(JSON.stringify(proof))
}finally{
  await browser?.close()
  await host.close()
}
