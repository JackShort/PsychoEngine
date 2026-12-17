// Compare every exported PCM16 sample and each raw floating point digest.
// Run through tests/audio.py for isolated game and evidence inputs.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'

const [base,reference,wav]=process.argv.slice(2)
const {clips,config,mix,report}=JSON.parse(readFileSync(reference))
const native=readFileSync(wav)
const {SoundBank,initSync}=await import(pathToFileURL(join(base,'player.js')))
initSync({module:readFileSync(join(base,'player_bg.wasm'))})
const bank=new SoundBank(JSON.stringify(config))
try{
  assert.throws(()=>bank.report(),/no completed mix/)
  const plan=JSON.parse(bank.inspect())
  assert.equal(plan.samplesPerTick,800)
  assert(plan.graphs.every(g=>g.clip===null))
  for(const [id,expected] of Object.entries(clips)){
    const pcm=bank.clip(id)
    assert(pcm instanceof Float32Array)
    assert.equal(pcm.length,2*expected.frames)
    const info=JSON.parse(bank.clipInfo(id))
    assert.equal(info.digest,expected.digest)
    assert(pcm.every(Number.isFinite))
    assert.deepEqual(bank.clip(id),pcm)
  }
  const result=bank.mix(JSON.stringify(mix))
  const audio=JSON.parse(bank.report())
  assert.equal(audio.digest,report.digest)
  assert.equal(result.length,report.samples*2)
  assert.equal(audio.scheduled,report.scheduled)
  for(let i=0;i<result.length;i++){
    const x=result[i]*32768
    const quantized=Math.max(-32768,Math.min(32767,Math.sign(x)*Math.floor(Math.abs(x)+.5)))
    assert.equal(quantized||0,native.readInt16LE(44+2*i))
  }
  assert.throws(()=>bank.mix('{"samples":1440001}'),/1440000/)
  assert.throws(()=>bank.report(),/no completed mix/)
  console.log(JSON.stringify({graphs:plan.graphs.length,bytes:plan.bytes,
    digest:audio.digest,stereoFrames:audio.samples}))
}finally{
  bank.free()
}
