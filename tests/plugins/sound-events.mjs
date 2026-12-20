// Compare committed samples against browser scheduling, then render the
// virtual source's re-entry and compare its actual phase in a silent sink.
import assert from "node:assert/strict"
import {readFileSync} from "node:fs"
import {resolve} from "node:path"
import {serve,openGPU,observe} from "../runtime/harness.mjs"

const root=resolve(process.argv[2])
const report=JSON.parse(readFileSync(process.argv[3]))
const server=await serve(root,{fixture:true})
let browser
try{
  browser=await openGPU({args:["--disable-gpu"]})
  const page=await browser.newPage(),errors=observe(page)
  await page.goto(server.url)
  const result=await page.evaluate(async ({build,cursors,events})=>{
    await (await import("./player.js")).default()
    const {Mixer}=await import("./audio.mjs")
    const config=(await (await fetch('./world.json')).json()).game.play.audio
    const device=new AudioContext({sampleRate:48000})
    await device.suspend()
    const m=new Mixer(config,{volume:1,sound:true},build)
    m.install(device)
    await m.preload()
    m.scene('playing')
    const played=events.filter(e=>{
      const d=typeof e.detail==='string'?JSON.parse(e.detail):e.detail
      return d.cue&&!d.cursor
    })
    m.events(played,10)
    m.events(played,10)
    const result=m.inspect()
    const starts=result.history.map(({eventSample,clockSample,cue})=>({eventSample,clockSample,cue}))
    const named=Object.values(cursors["1"])
    if(named.length!==2)throw Error("missing named voices")
    const ctx=new OfflineAudioContext(2,24000,48000)
    const offline=new Mixer({...config,graphs:null,reverb:0},{volume:1,sound:true},build)
    offline.install(ctx)
    await offline.preload()
    offline.scene('playing')
    offline.syncCursors(cursors["1"],0)
    offline.syncCursors(cursors["2"],1/60)
    const first=offline.inspect()
    offline.syncCursors(cursors["5"],4/60)
    const promoted=offline.inspect()
    const voice=offline.instances.get("quiet")
    const buffer=offline.files.get("source")
    // Connect this one file voice to a dry path to check its source position.
    voice.out.disconnect()
    voice.out.connect(ctx.destination)
    const data=(await ctx.startRendering()).getChannelData(0)
    const ref=buffer.getChannelData(0),offset=voice.offset
    let power=0,error=0
    for(let i=800;i<4800;i++){
      const t=(offset+i/48000)*buffer.sampleRate,j=Math.floor(t)
      const expected=ref[j]+(ref[j+1]-ref[j])*(t-j)
      power+=expected**2
      error+=(expected-data[3200+i])**2
    }
    await device.close()
    return {starts,errors:[...result.errors,...promoted.errors],duplicates:result.duplicates,
      virtual:first.virtual,voiced:first.instances.map(x=>x.id),promoted:promoted.promotions,
      joined:offset*48000,energy:power,relativeError:Math.sqrt(error/power)}
  },report)
  assert.deepEqual([...errors,...result.errors],[])
  assert.equal(result.duplicates,5)
  assert.deepEqual(result.starts.map(v=>[v.eventSample,v.cue]),report.sounds)
  assert.equal(new Set(result.starts.map(v=>v.clockSample-v.eventSample)).size,1)
  assert.equal(result.virtual.length,1)
  assert.equal(result.virtual[0].id,"quiet")
  assert.equal(result.virtual[0].sourceSample,800)
  assert.deepEqual(result.voiced,["line"])
  assert.equal(result.promoted,1)
  assert.equal(result.joined,3200)
  assert(result.energy>1&&result.relativeError<.05,JSON.stringify(result))
  console.log(JSON.stringify({...result,chromium:browser.version()}))
}finally{
  await browser?.close()
  await server.close()
}
