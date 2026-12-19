// Mix tests/spatial-audio.json in the Wasm player. The digests of its floating
// point samples must equal the ones the native unit test pins.
// Usage: node tests/spatial-audio-wasm.mjs target/client
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'

const base=process.argv[2]||'target/client'
const {config,mix,digest,stream}=JSON.parse(readFileSync(new URL('./spatial-audio.json',import.meta.url)))
const {SoundBank,initSync}=await import(pathToFileURL(join(process.cwd(),base,'player.js')))
initSync({module:readFileSync(join(base,'player_bg.wasm'))})
const bank=new SoundBank(JSON.stringify(config))
try{
  const out={}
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
  let h=0xcbf29ce484222325n
  let first=JSON.stringify(stream.events),loud=false
  for(const n of stream.packets){
    const pcm=bank.streamBuses(first,n)
    first=''
    assert.equal(pcm.length,n*20)
    loud||=pcm.some(x=>Math.abs(x)>.01)
    for(const b of new Uint8Array(pcm.buffer,pcm.byteOffset,pcm.byteLength))h=((h^BigInt(b))*0x100000001b3n)&0xffffffffffffffffn
  }
  out.stream=h.toString(16).padStart(16,'0')
  assert(loud)
  assert.equal(out.stream,stream.fnv,'stream')
  console.log(JSON.stringify({spatialWasm:'matches native',...out}))
}finally{bank.free()}
