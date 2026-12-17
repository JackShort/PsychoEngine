// Compare the verified sealed Wasm player's committed state and channel bytes
// with the native run. All sound tests are offline or have a silent browser sink.
import assert from 'node:assert/strict'
import {readFileSync,writeFileSync} from 'node:fs'
import {resolve,join} from 'node:path'
import {openGPU,observe,serve,delay} from './harness.mjs'

const folder=resolve(process.argv[2])
const receipt=JSON.parse(readFileSync(join(folder,'sound.json'),'utf8'))
const exported=join(folder,'game/.engine/builds',receipt.build)

async function check(browser) {
  const server=await serve(exported,{fixture:true})
  const page=await browser.newPage()
  const errors=observe(page)
  try {
    await page.goto(server.url)
    const out=await page.evaluate(async({client,rows,build})=>{
      const get=async file=>{
        const r=await fetch('./'+client+'/'+file)
        if(!r.ok)throw Error(file+': '+r.status)
        return r
      }
      const [{Game,default:init},{Mixer},world,code,bin]=await Promise.all([
        import('./'+client+'/player.js'),import('./'+client+'/audio.mjs'),
        get('world.json').then(r=>r.text()),get('orders.psbc').then(r=>r.arrayBuffer()),
        get('player_bg.wasm').then(r=>r.arrayBuffer())
      ])
      const module=await WebAssembly.compile(bin)
      await init({module_or_path:module})
      const scene=JSON.parse(world)
      const game=new Game(world,new Uint8Array(code))
      const summary={checks:[],controls:0}
      const ensure=(ok,msg)=>{if(!ok)throw Error(msg+' at tick '+game.tick())}
      try{
        game.reset(scene.game.seed,0)
        const inspect=row=>{
          const ledger=JSON.parse(game.ledger()).play
          ensure(game.tick()===row.tick,'wrong tick')
          ensure(game.digest()===row.digest,'native digest mismatch')
          const packet=ledger.extensions.meter.channels.position
          const bytes=Array.from(atob(packet.data),c=>c.charCodeAt(0).toString(16).padStart(2,'0')).join('')
          ensure(bytes===row.expectedGuest,'guest source frame packet mismatch')
          const hud=JSON.parse(game.hud())
          ensure(JSON.stringify(hud.play.soundCursors)===JSON.stringify(row.cursors),'received cursor mismatch')
          ensure(JSON.stringify(ledger.state.clock)===JSON.stringify(row.prior),'PS cursor mismatch')
          summary.checks.push(row.tick)
        }
        let checkpoint
        for(const row of rows){
          game.advance(row.tick-game.tick())
          inspect(row)
          if(row.tick===40)checkpoint=game.save()
        }
        game.restore(checkpoint)
        inspect(rows.find(r=>r.tick===40))
        game.advance(140)
        inspect(rows.find(r=>r.tick===180))
        game.seek(3)
        inspect(rows.find(r=>r.tick===3))
        game.advance(177)
        inspect(rows.find(r=>r.tick===180))
        const controls=JSON.parse(game.events(0)).filter(e=>e.kind==='audio')
        summary.controls=controls.length
        // Offline AudioContext shares the actual decoding and source scheduling
        // paths. Use a fixed presentation clock to test replacements separately.
        const mixer=new Mixer(scene.game.play.audio,{volume:1,sound:true},build,null,module)
        ensure(!mixer.ctx&&mixer.inspect().state==='locked','eager output')
        await mixer.preload()
        const ctx=new OfflineAudioContext(2,48000*3,48000)
        mixer.install(ctx)
        mixer.scene('playing',0)
        const stats=mixer.inspect()
        ensure(!stats.errors.length,stats.errors.join('; '))
        ensure(stats.graphs.ready&&stats.decodedRate===22050&&stats.outputRate===48000,'decoder rates')
        mixer.events(controls,180)
        mixer.events(controls,180)
        ensure(mixer.inspect().duplicates===controls.length,'duplicate accounting')
        ensure(mixer.scheduled===0,'treated a control packet like a one-shot')
        for(const row of rows.filter(r=>r.tick<=180)){
          const count=Object.values(row.cursors).filter(v=>v.playing).length
          mixer.syncCursors(row.cursors,row.tick/60)
          ensure(mixer.instances.size===count,'wrong number of active instances at '+row.tick)
          const before=mixer.scheduled
          mixer.syncCursors(row.cursors,row.tick/60)
          ensure(mixer.scheduled===before,'duplicate named voice')
          for(const [id,v] of mixer.instances){
            const src=[...v.sources][0]
            const r=row.cursors[id]
            ensure(src.playbackRate.value===r.rate&&src.loop===r.loop,'wrong source rate or loop')
            ensure(Math.abs(v.drift)<1e-7,'aligned voice was off clock')
            ensure(src.buffer.sampleRate===(r.cue==='line'?22050:48000),'wrong PCM source')
          }
        }
        ensure(!mixer.realignments,'aligned clock drift')
        const at=t=>rows.find(r=>r.tick===t).cursors
        const starts=mixer.scheduled
        mixer.syncCursors(at(45),5)
        mixer.syncCursors(at(46),5+1/60)
        const narrator=mixer.instances.get('narrator')
        ensure(narrator.offset===1,'late resume did not seek to source sample')
        mixer.syncCursors(at(48),6)
        ensure(mixer.realignments>=1,'late snapshot did not recover')
        mixer.scene('paused',48)
        ensure(!mixer.instances.size,'voices survived pause')
        mixer.scene('replay',40,true)
        mixer.syncCursors(at(40),0)
        ensure(mixer.instances.size===2&&mixer.instances.has('full')&&mixer.instances.has('bell'),
          'paused voice restarted on replay')
        mixer.prefs.sound=false;mixer.settings()
        ensure(!mixer.instances.size,'voice survived mute')
        summary.rebinds=mixer.scheduled-starts
        summary.driftResync=mixer.realignments
        summary.rates=[rows[0].cursors.narrator.sourceRate,stats.decodedRate,stats.outputRate]
        const context=new OfflineAudioContext(2,1440800,48000)
        const entire=new Mixer({cues:{line:{file:'recording',bus:'dialogue'}}},{volume:1,sound:true},build)
        entire.install(context)
        entire.files.set('recording',mixer.files.get('recording'))
        entire.master.disconnect();entire.master.connect(context.destination)
        entire.master.gain.cancelScheduledValues(0)
        entire.master.gain.setValueAtTime(1,0)
        entire.cursorVoice(at(1).narrator,800/48000)
        const full=(await context.startRendering()).getChannelData(0)
        const offsets=[]
        for(let n=0;n<72;n++){
          // Each authored source marker is exactly 20000 samples apart on
          // the 48 kHz output. Locate the waveform independently from metadata.
          const expected=800+n*20000
          let onset=expected-200
          while(onset<expected+800&&Math.abs(full[onset])<.02)onset++
          ensure(Math.abs(onset-expected)<20,'late marker '+n)
          offsets.push(onset-expected)
          for(let j=expected+11000;j<expected+19800;j+=10){
            ensure(Math.abs(full[j])<.005,'unexpected tone in interval '+n)
          }
        }
        summary.full={sourceFrames:at(1).narrator.frames,markers:offsets.length,
          minOffset:Math.min(...offsets),maxOffset:Math.max(...offsets),rate:context.sampleRate}
        const pcm=new OfflineAudioContext(2,48000*3,48000)
        const offline=new Mixer(scene.game.play.audio,{volume:1,sound:true},build)
        offline.install(pcm)
        await offline.preload()
        offline.master.disconnect()
        offline.master.connect(pcm.destination)
        offline.master.gain.cancelScheduledValues(0)
        offline.master.gain.setValueAtTime(1,0)
        const intervals=[]
        let prior
        for(const event of controls){
          const {cursor}=JSON.parse(event.detail)
          if(cursor.instance!=='narrator')continue
          if(prior){
            const t=prior.tick/60,end=cursor.tick/60
            const v=offline.cursorVoice(prior,t,end)
            ensure(v&&v.offset===(prior.sourceSample+prior.sourceFraction)/prior.sourceRate,
              'PCM playback offset')
            intervals.push([prior.tick,cursor.tick])
          }
          prior=cursor.playing?cursor:null
        }
        const pcmData=(await pcm.startRendering()).getChannelData(0)
        // Compare the decoded source position using pitch-independent signal
        // transitions. 72 tone/rest pairs are placed at known source frames.
        const expected=new Float32Array(pcmData.length)
        for(const event of controls){
          const {cursor:v}=JSON.parse(event.detail)
          if(v.instance!=='narrator'||!v.playing)continue
          const last=intervals.find(([a])=>a===v.tick)[1]*800
          for(let i=v.tick*800;i<last;++i){
            const x=v.sourceSample+v.sourceFraction+(i-v.tick*800)*v.rate*v.sourceRate/48000
            expected[i]=(x*72)%v.frames<v.frames*.52?1:0
          }
        }
        let tested=0,wrong=0,peak=0
        for(let i=80;i<expected.length-80;i+=80){
          if(expected[i-80]!==expected[i+79])continue
          let amp=0
          for(let j=i-40;j<i+40;j++)amp=Math.max(amp,Math.abs(pcmData[j]))
          tested++;peak=Math.max(peak,amp)
          if((amp>=.015)!==Boolean(expected[i]))wrong++
        }
        ensure(wrong===0&&peak>.05,'PCM sample alignment wrong='+wrong+' peak='+peak)
        summary.pcm={intervals,tested,wrong,peak}
        return summary
      }finally{game.free()}
    },receipt)
    assert.deepEqual(errors,[])
    return out
  }finally{await page.close();await server.close()}
}

async function live(browser){
  const server=await serve(exported)
  const page=await browser.newPage({viewport:{width:640,height:360}})
  const errors=observe(page)
  try{
    await page.goto(server.url)
    await page.evaluate(async()=>{
      const {inspect}=await import(document.querySelector("script[type=module]").src)
      globalThis.read=()=>{
        const {phase,tick,audio,hud,failure,errors}=inspect()
        return {phase,tick,cursors:hud?.play?.soundCursors,audio,failure,errors}
      }
    })
    async function wait(check){
      const deadline=Date.now()+15000
      let state
      while(Date.now()<deadline){
        state=await page.evaluate(()=>read())
        if(state.failure||state.errors?.length||errors.length)throw Error(JSON.stringify({errors,state}).slice(0,600))
        if(check(state))return state
        await delay(20)
      }
      throw Error('timed out '+JSON.stringify({phase:state.phase,tick:state.tick,
        state:state.audio?.state,scheduled:state.audio?.scheduled,errors:state.audio?.errors,
        instances:state.audio?.instances}).slice(0,1200))
    }
    const first=await wait(s=>s.phase==='menu')
    assert.equal(first.audio.state,'locked')
    await page.keyboard.press('Enter')
    const playing=await wait(s=>s.phase==='playing'&&s.tick>=23&&s.audio.running&&s.audio.instances.some(i=>i.id==='full'))
    assert.equal(playing.cursors.full.sourceRate,22050)
    const late=await wait(s=>s.tick>=158&&s.audio.instances.length===1)
    assert.equal(late.audio.instances[0].id,'full')
    assert.equal(late.audio.errors.length,0)
    assert.equal(late.audio.events,17)
    assert.equal(late.audio.duplicates,0)
    assert(late.audio.time-playing.audio.time>1,'running output clock did not advance')
    const count=late.cursors.full.sourceSample+late.cursors.full.sourceFraction
    assert.equal(count,(late.cursors.full.tick-1)*367.5)
    await page.keyboard.press('Escape')
    const paused=await wait(s=>s.phase==='paused'&&!s.audio.instances.length)
    await page.keyboard.press('Escape')
    const resumed=await wait(s=>s.phase==='playing'&&s.tick>paused.tick+8&&s.audio.instances.length===1)
    assert.equal(resumed.audio.instances[0].id,'full')
    assert(resumed.audio.instances[0].startTick>=paused.cursors.full.tick)
    assert.deepEqual(errors,[])
    return {atStart:first.audio.state,joined:playing.tick,instances:playing.audio.instances.map(r=>r.id),
      controls:late.audio.events,paused:paused.tick,resumed:resumed.tick,
      active:resumed.audio.instances,scheduled:resumed.audio.scheduled,dropped:resumed.audio.dropped,
      advancedSeconds:late.audio.time-playing.audio.time,realignments:late.audio.realignments,
      physicalOutput:resumed.audio.physicalOutput}
  }finally{await page.close();await server.close()}
}

const browser=await openGPU({args:['--mute-audio']})
try{
  const report={browser:browser.version(),build:receipt.build,playerSha256:receipt.playerSha256}
  Object.assign(report,await check(browser))
  if(!process.argv.includes('--offline'))report.live=await live(browser)
  console.log(JSON.stringify(report))
  writeFileSync(join(folder,'sound-browser.json'),JSON.stringify(report,null,2)+'\n')
}finally{await browser.close()}
