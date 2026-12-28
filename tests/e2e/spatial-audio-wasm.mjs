// Mix tests/fixtures/spatial-audio.json in the Wasm player. The digests of its
// floating point samples must equal the ones the native unit test pins.
// Usage: node tests/e2e/spatial-audio-wasm.mjs target/client
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'

const base=process.argv[2]||'target/client'
const {config,mix,digest,stream,area6}=JSON.parse(readFileSync(new URL('../fixtures/spatial-audio.json',import.meta.url)))
const {SoundBank,initSync}=await import(pathToFileURL(join(process.cwd(),base,'player.js')))
// Audio is always produced by the compiled bank. Unavailable instances
// must not report a successful silent render or a fictional sample budget.
assert.throws(()=>new SoundBank(JSON.stringify(config)),/not initialized/)
const module=new WebAssembly.Module(readFileSync(join(base,'player_bg.wasm')))
initSync({module})
const fnv1a=chunks=>{
  let h=0xcbf29ce484222325n
  for(const pcm of chunks){
    for(const b of new Uint8Array(pcm.buffer,pcm.byteOffset,pcm.byteLength))h=((h^BigInt(b))*0x100000001b3n)&0xffffffffffffffffn
  }
  return h.toString(16).padStart(16,'0')
}
const buildWav=(frames,taps)=>{
  const dataBytes=frames*4,buf=new ArrayBuffer(44+dataBytes),dv=new DataView(buf),u8=new Uint8Array(buf)
  u8.set(Buffer.from('RIFF'),0);dv.setUint32(4,36+dataBytes,true)
  u8.set(Buffer.from('WAVEfmt '),8);dv.setUint32(16,16,true)
  dv.setUint16(20,1,true);dv.setUint16(22,2,true)
  dv.setUint32(24,48000,true);dv.setUint32(28,48000*4,true)
  dv.setUint16(32,4,true);dv.setUint16(34,16,true)
  u8.set(Buffer.from('data'),36);dv.setUint32(40,dataBytes,true)
  for(const [idx,l,r] of taps){
    dv.setInt16(44+idx*4,l,true)
    dv.setInt16(44+idx*4+2,r,true)
  }
  return u8
}
const out={}
const bank=new SoundBank(JSON.stringify(config))
try{
  for(const [stem,key] of [[null,'mix'],['effects','effects']]){
    const pcm=bank.mix(JSON.stringify({...mix,stem}))
    const report=JSON.parse(bank.report())
    assert.equal(pcm.length,mix.samples*2)
    assert(pcm.every(Number.isFinite))
    assert.equal(report.voices.filter(v=>v.spatial).length,6)
    assert.equal(report.digest,digest[key],key)
    out[key]=report.digest
  }
  // The live stream as the audio worklet drives it: five buses for the page's
  // room send, then five of 3D voices and zone returns.
  // FNV-1a over the little-endian sample bytes, as the native test computes it.
  let first=JSON.stringify(stream.events),loud=false
  const chunks=[]
  for(const n of stream.packets){
    const pcm=bank.streamBuses(first,n)
    first=''
    assert.equal(pcm.length,n*20)
    loud||=pcm.some(x=>Math.abs(x)>.01)
    chunks.push(pcm)
  }
  out.stream=fnv1a(chunks)
  assert(loud)
  assert.equal(out.stream,stream.fnv,'stream')
}finally{bank.free()}

// Area 6 parity: FLAC streaming sample node + partitioned convolution reverb
// (procedural preset + imported WAV IR) + seamless zone crossfade + edge diffraction.
const a6=new SoundBank(JSON.stringify(area6.config))
try{
  a6.bindSample('clip_flac',new Uint8Array(Buffer.from(area6.flacHex,'hex')))
  a6.bindSample('ir_wav',buildWav(area6.ir.frames,area6.ir.taps))
  const pcm=a6.mix(JSON.stringify(area6.mix))
  const report=JSON.parse(a6.report())
  assert.equal(pcm.length,area6.mix.samples*2)
  assert(pcm.every(Number.isFinite)&&report.peak>.05)
  out.area6Mix=report.digest
  let first=JSON.stringify(area6.stream.events),loud=false
  const chunks=[]
  for(const n of area6.stream.packets){
    const block=a6.streamBuses(first,n)
    first=''
    assert.equal(block.length,n*20)
    assert(block.every(Number.isFinite))
    loud||=block.some(x=>Math.abs(x)>.01)
    chunks.push(block)
  }
  out.area6Stream=fnv1a(chunks)
  assert(loud)
  assert.equal(out.area6Mix,area6.digest.mix,'area6.mix')
  assert.equal(out.area6Stream,area6.stream.fnv,'area6.stream')
  console.log(JSON.stringify({spatialWasm:'matches native',...out}))
}finally{a6.free()}
a6.free()
for(const operation of [
  ()=>a6.inspect(),()=>a6.clip('flac_rev'),()=>a6.clipInfo('flac_rev'),()=>a6.impulse(),
  ()=>a6.mix('{}'),()=>a6.stream('[]',128),()=>a6.streamBuses('[]',128),()=>a6.streamInspect(),
  ()=>a6.bindClip('stale',new Float32Array(2)),()=>a6.bindSample('stale',new Uint8Array(2)),
  ()=>a6.limitSamples('{}'),()=>a6.resetStream(),()=>a6.report()
])assert.throws(operation,/freed/)
// A new instance can issue the same integer handle. A stale host object
// must neither read the new bank nor close it.
const stale=new SoundBank(JSON.stringify(config))
initSync({module})
const current=new SoundBank(JSON.stringify(config))
try{
  assert.throws(()=>stale.inspect(),/previous Wasm instance/)
  stale.free()
  assert.equal(JSON.parse(current.inspect()).rate,48000)
  assert.equal(current.stream('[]',37).length,74)
}finally{current.free()}
