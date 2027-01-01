// Local, muted device test. It starts the real worker, hardware transport,
// developer attachment and tap. No custom decoder or clock is substituted.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {copyFileSync,mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join,resolve} from 'node:path'
import {openGPU,observe,serve} from '../runtime/harness.mjs'
import {audioHook,audioHost} from '../../tools/live/audio.mjs'

const root=mkdtempSync(join(tmpdir(),'live-audio-')),out=join(root,'app')
const bin=resolve(process.argv[2]||'target/client')
const digest=b=>createHash('sha256').update(b).digest('hex')
const source=value=>{
  const frames=2400,b=Buffer.alloc(44+frames*2)
  b.write('RIFF');b.writeUInt32LE(b.length-8,4);b.write('WAVEfmt ',8)
  b.writeUInt32LE(16,16);b.writeUInt16LE(1,20);b.writeUInt16LE(1,22);b.writeUInt32LE(48000,24)
  b.writeUInt32LE(96000,28);b.writeUInt16LE(2,32);b.writeUInt16LE(16,34)
  b.write('data',36);b.writeUInt32LE(frames*2,40)
  for(let i=0;i<frames;i++)b.writeInt16LE(value,44+2*i)
  return b
}
const original=source(1700),preview=source(-3200),deviceRate=48000
const manifest={schema:1,build:'fixture',files:{'audio/test.wav':{bytes:original.length,sha256:digest(original)}}}
let server,browser,ask
try{
  mkdirSync(join(out,'audio'),{recursive:true})
  for(const name of ['audio.mjs','audio-graphs.mjs','audio-worklet.mjs','keep.mjs','input.mjs','webrtc_voip.mjs'])
    copyFileSync(new URL('../../web/'+name,import.meta.url),join(out,name))
  for(const name of ['player_bg.wasm','player.js'])copyFileSync(join(bin,name),join(out,name))
  writeFileSync(join(out,'audio/test.wav'),original)
  writeFileSync(join(out,'manifest.json'),JSON.stringify(manifest))
  writeFileSync(join(out,'index.html'),'<!doctype html><meta charset=utf-8><link rel="icon" href="data:,"><title>Device</title><button>Attach</button><script type="module" src="./main.mjs"></script>')
  writeFileSync(join(out,'main.mjs'),`
    import * as glue from './player.js'
    import {connect} from './input.mjs'
    import {Mixer} from './audio.mjs'
    const module=await WebAssembly.compileStreaming(fetch('./player_bg.wasm'))
    await glue.default({module_or_path:module})
    connect(glue)
    const base={reverb:0,cues:{pulse:{file:'test',bus:'effects'},air:{graph:'hiss'}},
      graphs:{hiss:{continuous:true,bus:'ambient',nodes:[{id:'tone',type:'noise',seed:3}]}}}
    const audio=globalThis.desk=new Mixer({base},{sound:true,volume:.6},'fixture',null,module)
    await audio.preload()
    audio.scene('playing',1)
    audio.state(5,{camera:{eye:[1,2,3],target:[0,0,0],roll:.25}},[],false)
    document.querySelector('button').addEventListener('click',()=>audio.unlock())
  `+audioHook(manifest))
  server=await serve(out,{gzip:false,brotli:false})
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:640,height:360}})
  const errors=observe(page)
  await page.goto(server.url)
  await page.waitForFunction(()=>!!globalThis.__developmentAudio,null,{timeout:10000})
  ask=audioHost(page,{controls:true,socket:join(root,'control')})
  let key=1
  const call=(op,options={})=>ask(op,{listener:'camera',attachment:'a',requestKey:String(key++),...options})
  assert.match((await call('audio')).unavailable,/gesture/)
  await page.click('button')
  await page.waitForFunction(()=>desk.node&&desk.ctx.state==='running',null,{timeout:5000})
  const start=await call('audioPrepare')
  assert.equal(start.available,true,start.unavailable)
  assert.deepEqual(start.buses,['master','music','ambient','effects','dialogue','ui'])
  assert.deepEqual(start.listener.eye,[1,2,3])
  assert.equal(start.listener.roll,.25)
  assert.ok(Array.isArray(start.voices))
  const capture=async (buses,events=[],op='audioCapture')=>{
    const r=await call(op,{buses,frames:8192,leadSamples:9600,events})
    assert.equal(r.available,true,r.unavailable)
    assert.equal(r.complete,true)
    assert.equal(r.frames,8192)
    assert.equal(r.sampleRate,deviceRate)
    assert.deepEqual(r.range,r.requested)
    assert.equal(r.missingFrames,0)
    assert.ok(r.diagnostics.clockBracketed)
    assert.equal(r.diagnostics.physicalOutput,'unmeasured')
    assert.equal(r.scheduled.length,events.length)
    for(const entry of r.scheduled){
      assert.equal(entry.accepted,true)
      assert.equal(entry.sample,r.requested[0]+entry.offset)
      assert.equal(entry.scheduledSample,entry.sample)
    }
    const data=r.pcmFile?readFileSync(join(root,r.pcmFile)):Buffer.from(r.pcm,'base64')
    if(r.pcmSha256)assert.equal(r.pcmSha256,digest(data))
    assert.equal(data.length,8192*8)
    const floats=new Float32Array(data.buffer,data.byteOffset,data.length/4)
    const onset=floats.findIndex(x=>x!==0)/2
    if(events[0]?.cue==='pulse'&&buses[0]!=='master'&&!r.diagnostics.deviceUnderruns)
      assert.equal(onset,events[0].offset)
    console.log(JSON.stringify({buses,frames:r.frames,peak:r.meters.map(m=>m.peak),onset,underruns:r.diagnostics.deviceUnderruns}))
    return {floats,meters:r.meters}
  }
  const install=(id,asset,extra)=>{
    const preview='aud_'+id.repeat(32)
    writeFileSync(join(root,preview),asset)
    return call('audition',{action:'preview',candidate:{preview,bytes:asset.length,sha256:digest(asset),...extra}})
  }
  const restore=preview=>call('audition',{action:'restore',preview})
  const a=await install('a',preview,{kind:'wav',asset:'clip',cue:'pulse',pcm:{frames:2400,channels:1,sampleRate:48000}})
  assert.equal(a.preview.prior,'test')
  const first=await capture(['effects','ui'],[{cue:'pulse',offset:1027}])
  assert.ok(first.floats.some(x=>x<0))
  assert.equal(first.meters[1].peak,0)
  await page.evaluate(()=>desk.scene('paused',5))
  await page.waitForTimeout(80)
  await page.evaluate(()=>desk.scene('playing',5))
  const resumed=await capture(['effects'],[{cue:'pulse',offset:511}])
  assert.ok(resumed.floats.some(x=>x<0))
  await restore(a.preview.preview)
  const second=await capture(['master'],[{cue:'pulse',offset:1027}])
  assert.ok(second.floats.some(x=>x>0))
  const bank={graphs:{guest:{duration:.024,bus:'ui',nodes:[{id:'take',type:'sample',file:'input',start:0,end:960}]}},cues:{air:{graph:'guest'}}}
  const meta={file:'input',asset:'test',bytes:preview.length,sha256:digest(preview)}
  const header=Buffer.from(JSON.stringify({version:1,bank,files:[meta]}))
  const length=Buffer.alloc(4)
  length.writeUInt32LE(header.length)
  const packet=Buffer.concat([length,header,preview])
  const g=await install('b',packet,{cue:'air',kind:'graph',graph:'guest',sampleBindings:{input:meta}})
  assert.equal(g.preview.prior,'hiss')
  const event=await call('audition',{action:'play',events:[{cue:'air',offset:0}]})
  assert.equal(event.scheduled[0].accepted,true)
  const graph=await capture(['ui'],[{cue:'air',offset:234}])
  assert.ok(graph.meters[0].peak>0)
  await call('detach')
  assert.equal((await call('audio')).preview,null)
  await page.evaluate(()=>desk.play('air',{instance:'weather'}))
  const sync=await capture(['ambient'],[],'audioTap')
  assert.ok(sync.meters[0].peak>0)
  await page.evaluate(async()=>{desk.stop();await desk.ctx.close()})
  assert.deepEqual(errors,[])
  console.log('Live controls, device timestamps, dry and master capture passed')
}finally{
  await ask?.close?.()
  await browser?.close()
  await server?.close()
  rmSync(root,{recursive:true,force:true})
}
