// Compare committed samples to the exported worker's clock, then listen to a
// promoted cursor through the same compiled device's dry stereo bus.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {serve,openGPU,observe} from '../runtime/harness.mjs'

const root=resolve(process.argv[2])
const report=JSON.parse(readFileSync(process.argv[3]))
const server=await serve(root,{fixture:true})
let browser
try{
  browser=await openGPU({args:['--disable-gpu','--mute-audio']})
  const page=await browser.newPage(),errors=observe(page)
  await page.goto(server.url)
  const result=await page.evaluate(async ({build,cursors,events})=>{
    const module=await WebAssembly.compile(await (await fetch('./player_bg.wasm')).arrayBuffer())
    const {SoundPlayer,default:init}=await import('./player.js')
    await init({module_or_path:module})
    const {Mixer,audioConfig}=await import('./audio.mjs')
    const config=(await (await fetch('./world.json')).json()).game.play.audio
    const prefs={sound:true,volume:1}
    const device=new AudioContext({sampleRate:48000})
    await device.suspend()
    const m=new Mixer(audioConfig(config),prefs,build,undefined,module)
    const dry=new SoundPlayer(JSON.stringify({base:{...config,reverb:0},rate:48000,prefs}))
    try{
      m.install(device)
      await m.preload()
      m.scene('playing')
      const played=events.filter(e=>{
        const d=typeof e.detail==='string'?JSON.parse(e.detail):e.detail
        return d.cue&&!d.cursor
      })
      m.state(10,{},played)
      m.state(10,{},played)
      // inspect() takes a snapshot on the worker. Wait for the duplicate batch.
      let scheduled
      const end=performance.now()+5000
      do{
        scheduled=m.inspect()
        if(scheduled.errors.length)throw Error(scheduled.errors.join(', '))
        if(scheduled.duplicates)break
        await new Promise(done=>setTimeout(done,15))
      }while(performance.now()<end)
      const starts=scheduled.history.map(({eventSample,clockSample,cue})=>({eventSample,clockSample,cue}))
      if(Object.keys(cursors['1']).length!==2)throw Error('missing named voices')
      const bytes=await (await fetch('./audio/source.wav')).arrayBuffer()
      dry.bind('source',new Uint8Array(bytes))
      // Browser decoding supplies only the independent source reference.
      const ref=(await device.decodeAudioData(bytes)).getChannelData(0)
      const update=tick=>dry.control(JSON.stringify({op:'state',tick,state:{soundCursors:cursors[tick]}}))
      dry.begin()
      dry.control(JSON.stringify({op:'scene',phase:'playing',tick:1}))
      update(1)
      dry.render(800)
      update(2)
      const first=JSON.parse(dry.inspect())
      dry.render(2400)
      update(5)
      const promoted=JSON.parse(dry.inspect())
      const joined=promoted.history.find(x=>x.instance==='quiet')?.sourceSample
      const bus=promoted.tapBuses.indexOf('music')*2
      if(bus<0||joined===undefined)throw Error('missing cursor start or music bus')
      const data=dry.renderTap(4800)
      const channels=promoted.tapBuses.length*2
      let power=0,error=0,measured=0
      // The dialogue voice ducks the music. Fit only the post-fader level in
      // each 200-frame window so a shifted or restarted source still fails.
      for(let first=800;first<4800;first+=200){
        let square=0,dot=0
        for(let i=first;i<first+200;i++){
          const x=ref[joined+i],y=data[channels*i+bus]
          square+=x*x
          dot+=x*y
          measured+=y*y
        }
        const gain=Math.max(0,dot/square)
        for(let i=first;i<first+200;i++){
          const expected=gain*ref[joined+i]
          power+=expected**2
          error+=(expected-data[channels*i+bus])**2
        }
      }
      return {starts,errors:[...scheduled.errors,...first.errors,...promoted.errors],duplicates:scheduled.duplicates,
        virtual:first.virtual,voiced:first.instances.map(x=>x.id),promoted:promoted.promotions,
        joined,energy:measured,relativeError:Math.sqrt(error/power)}
    }finally{
      dry.free()
      m.stop()
      await device.close()
    }
  },report)
  assert.deepEqual([...errors,...result.errors],[])
  assert.equal(result.duplicates,5)
  assert.deepEqual(result.starts.map(v=>[v.eventSample,v.cue]),report.sounds)
  assert.equal(new Set(result.starts.map(v=>v.clockSample-v.eventSample)).size,1)
  assert.equal(result.virtual.length,1)
  assert.equal(result.virtual[0].id,'quiet')
  assert.equal(result.virtual[0].sourceSample,800)
  assert.equal(result.virtual[0].tick,2)
  assert.deepEqual(result.voiced,['line'])
  assert.equal(result.promoted,1)
  assert.equal(result.joined,3200)
  assert(result.energy>1&&result.relativeError<.05,JSON.stringify(result))
  console.log(JSON.stringify({...result,chromium:browser.version()}))
}finally{
  await browser?.close()
  await server.close()
}
