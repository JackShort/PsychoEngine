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
// The same graph in 3D: the stream then has five more outputs for its
// placed voices, and plays a positional clip once.
const spatial=JSON.stringify({...JSON.parse(config),
  graphs:{...JSON.parse(config).graphs,
    tick:{duration:.05,gain:.6,nodes:[{id:'n',type:'noise',seed:5}]}},
  graphMix:{spatial:{},zones:[{id:'room',center:[0,1,0],halfExtents:[8,3,8],send:.4}]}})
let wide=false
function start(rate){
  globalThis.sampleRate=rate
  globalThis.currentFrame=0
  return wide?new Player({numberOfOutputs:10,processorOptions:{module,config:spatial}}):
    new Player({processorOptions:{module,config}})
}
function block(engine,at,events=[]){
  globalThis.currentFrame=at
  if(events.length)engine.port.onmessage({data:events})
  const out=Array.from({length:wide?10:5},()=>[new Float32Array(128),new Float32Array(128)])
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
    const at=wide?{at:[3,1,-2],velocity:[0,0,4]}:{}
    block(m,first,[{cue:'hum',instance:'voice',sample:toSource(first+17),...at},tone(first+172,320),
      ...(wide?[{cue:'tick',at:[-2,1,1],sample:toSource(first+140+lost)},
        {instance:'voice',obstruction:[.3,900,1,20000],sample:toSource(first+150+lost)}]:[])])
    assert.equal(m.timing.transport.late,0)
    assert.equal(clock(m).active[0].start,toSource(first+17)-48000)
  }
  for(let gap=first+128;gap<at;gap+=128)block(continuous,gap)
  let error=0,peak=0
  for(let i=0;i<6;i++){
    const now=at+i*128
    const ref=block(continuous,now,i===0?[tone(now+52,810)]:[])
    const test=block(paused,now,i===0?[tone(now+52,810)]:[])
    for(let b=0;b<ref.length;b++)for(let j=0;j<128;j++){
      peak=Math.max(peak,Math.abs(ref[b][j]))
      error=Math.max(error,Math.abs(test[b][j]-ref[b][j]))
      // 3D voices leave on the second five outputs only.
      if(wide&&b<10)assert.equal(ref[b][j],0)
    }
  }
  if(wide)assert.equal(clock(paused).starts,2)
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
const longAndRepeated=rebase()
wide=true
const placed=[44100,48000,96000].flatMap(rate=>[128,384].map(lost=>trial(rate,lost)))
console.log(JSON.stringify({gaps,longAndRepeated,placed}))
