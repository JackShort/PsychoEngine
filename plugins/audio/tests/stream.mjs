// Compare the exported player with native audio.render on the same clock.
import {readFileSync} from 'node:fs'
import {pathToFileURL} from 'node:url'
import {resolve} from 'node:path'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'

const [base,file] = process.argv.slice(2)
const {config,events,samples,expected,library} = JSON.parse(readFileSync(file))
const {initSync,SoundBank} = await import(pathToFileURL(resolve(base,'player.js')).href)
const module = new WebAssembly.Module(readFileSync(resolve(base,'player_bg.wasm')))
initSync({module})
const linked = SoundBank.link(JSON.stringify(config),JSON.stringify({audio:library}))
const bank = new SoundBank(linked)
try {
  const pcm = bank.mix(JSON.stringify({samples,events}))
  const toPCM16 = x => Math.max(-32768,Math.min(32767,Math.sign(x)*Math.round(Math.abs(x)*32768)))
  const hash = x => createHash('sha256').update(x).digest('hex')
  const sha256 = hash(Int16Array.from(pcm,toPCM16))
  assert.equal(sha256,expected)
  const blockSizes = [1,17,127,128,353,800,4096]
  let peakError = 0
  for (const block of blockSizes) {
    bank.resetStream()
    for (let i=0;i<samples;i+=block) {
      const b=bank.stream(i ? '' : JSON.stringify(events),Math.min(samples-i,block))
      for (let j=0;j<b.length;j++) peakError=Math.max(peakError,Math.abs(pcm[i*2+j]-b[j]))
    }
  }
  assert.equal(peakError,0)
  const status=JSON.parse(bank.streamInspect())
  assert.deepEqual([status.starts,status.stops,status.edits,status.active.length],[1,1,2,0])
  console.log(JSON.stringify({sha256,samples,blockSizes,peakError,starts:status.starts,edits:status.edits,
    stops:status.stops,dropped:status.dropped,playerSha256:hash(readFileSync(resolve(base,'player_bg.wasm')))}))
} finally {bank.free()}

