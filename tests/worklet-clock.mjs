// Drive the actual exported Wasm mixer and worklet using a deterministic
// AudioWorkletGlobalScope clock to reproduce missing output quanta.
import assert from 'node:assert/strict'
import {copyFileSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {join} from 'node:path'
import {tmpdir} from 'node:os'
import {pathToFileURL} from 'node:url'
const client=process.argv[2]||'target/client'
const module=await WebAssembly.compile(readFileSync(join(client,'player_bg.wasm')))
const dir=mkdtempSync(join(tmpdir(),'worklet-clock-'))
let Player
globalThis.AudioWorkletProcessor=class {
  constructor(){this.port={postMessage:data=>{if(data.error)throw Error(data.error)}}}
}
globalThis.registerProcessor=(name,k)=>{
  assert.equal(name,'engine-sound-v1')
  Player=k
}
try{
  writeFileSync(join(dir,'package.json'),'{"type":"module"}')
  copyFileSync(join(client,'player.js'),join(dir,'player.js'))
  for(const name of ['audio-worklet.mjs','audio-utf8.mjs'])
    copyFileSync(new URL('../web/'+name,import.meta.url),join(dir,name))
  await import(pathToFileURL(join(dir,'audio-worklet.mjs')))
}finally{rmSync(dir,{recursive:true,force:true})}
const config=JSON.stringify({
  parameters:{tone:{min:40,max:900,default:440,smoothMs:3}},
  graphs:{hum:{continuous:true,bus:'effects',nodes:[
    {id:'carrier',type:'oscillator',hz:{parameter:'tone'}},
    {id:'band',type:'filter',input:'carrier',hz:710},
    {id:'tail',type:'delay',input:'band',seconds:.003,mix:.3}
  ]}}
})
function start(rate){
  globalThis.sampleRate=rate
  globalThis.currentFrame=0
  return new Player({processorOptions:{module,config}})
}
function block(engine,at,events=[]){
  globalThis.currentFrame=at
  if(events.length)engine.port.onmessage({data:events})
  const out=Array.from({length:5},()=>[new Float32Array(128),new Float32Array(128)])
  assert.equal(engine.process([],out),true)
  return out.flat()
}
const stop=m=>m.port.onmessage({data:{dispose:true}})
const clock=m=>JSON.parse(m.bank.streamInspect())
function trial(rate,lost){
  const toSource=frame=>Math.round(frame*48000/rate)
  const tone=(t,hz)=>({sample:toSource(t),parameter:'tone',value:hz})
  const first=rate,at=first+128+lost
  const continuous=start(rate),paused=start(rate)
  for(const m of [continuous,paused]){
    block(m,first,[{cue:'hum',instance:'voice',sample:toSource(first+17)},tone(first+172,320)])
    assert.equal(m.timing.transport.late,0)
    assert.equal(clock(m).active[0].start,toSource(first+17)-48000)
  }
  for(let gap=first+128;gap<at;gap+=128)block(continuous,gap)
  let error=0,peak=0
  for(let i=0;i<6;i++){
    const now=at+i*128
    const ref=block(continuous,now,i===0?[tone(now+52,810)]:[])
    const test=block(paused,now,i===0?[tone(now+52,810)]:[])
    for(let b=0;b<10;b++)for(let j=0;j<128;j++){
      peak=Math.max(peak,Math.abs(ref[b][j]))
      error=Math.max(error,Math.abs(test[b][j]-ref[b][j]))
    }
  }
  const device=paused.timing.device
  assert.deepEqual(clock(continuous),clock(paused))
  assert.equal(clock(paused).edits,2)
  assert.equal(device.discontinuities,1)
  assert.equal(device.missingFrames,lost)
  assert.equal(device.reanchors,0)
  assert(paused.timing.transport.lastLeadSamples>0)
  assert(peak>.02&&error<1e-6,JSON.stringify({rate,lost,peak,error}))
  stop(continuous)
  stop(paused)
  return {rate,lost,device,error,peak}
}
function rebase(){
  const m=start(48000)
  const yes=(instance,sample)=>({cue:'hum',instance,sample})
  block(m,0)
  block(m,96128,[yes('first',96159)])
  assert.equal(clock(m).active[0].start,159)
  assert.equal(m.timing.device.reanchors,1)
  assert.equal(m.timing.device.lastAnchorShiftSamples,96000)
  block(m,96128,[yes('second',96139)])
  const active=clock(m).active
  assert.equal(active.find(v=>v.instance==='second').start,267)
  assert.equal(m.timing.device.reanchors,2)
  assert.equal(m.timing.device.lastAnchorShiftSamples,-128)
  assert.equal(m.timing.transport.late,0)
  stop(m)
  return {device:m.timing.device,starts:active.map(v=>v.start)}
}
const gaps=[44100,48000,96000].flatMap(rate=>[128,384].map(lost=>trial(rate,lost)))
console.log(JSON.stringify({gaps,longAndRepeated:rebase()}))
