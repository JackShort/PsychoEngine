// All data go through the same compiled source and mix path as a release.
import assert from 'node:assert/strict'
import {send,play,capture,power} from '../runtime/sound-player.mjs'
import {media,recording,device,inspect} from '../runtime/sound-recording.mjs'

function reject(bytes,limits={},message) {
  assert.throws(()=>recording(bytes,limits).free(),message)
}
for (const [rate,channels,frames] of [[8000,1,8001],[16000,1,4000],[22050,2,22049],
  [44100,1,44101],[48000,2,48000],[48000,1,60000],[96000,2,479]]) {
  const file=media(rate,channels,frames)
  const bytes=frames*channels*4
  const d=recording(file,{decodedBytes:bytes})
  try {
    const meta=inspect(d)
    assert.deepEqual(meta.decodedFiles,[{id:'one',channels,frames,rate,bytes}])
    assert.deepEqual(meta.decodedRates,[rate])
    assert.equal(meta.decodedRate,rate)
    assert.equal(meta.decodedBytes,bytes)
    assert.equal(meta.streamBytes,0)
    send(d,{op:'play',cue:'line'})
    const samples=capture(d,Math.ceil(frames*48000/rate)+4096)
    assert.ok(power(samples,0)>0 && power(samples,1)>0)
  } finally { d.free() }
  reject(file,{decodedBytes:bytes-1},/budget/i)
}
for(const file of [media(7999,1,1),media(96001,1,1),media(48000,3,20),
  media(48000,1,1,{bits:8}),media(48000,2,0),
  media(48000,1,4,{repeat:1}),media(48000,1,4,{repeat:2}),
  media(48000,1,4).subarray(0,-1),new ArrayBuffer(11)]) reject(file)
{
  const d=device({cues:{a:{file:'a'},b:{file:'b'},c:{file:'c'}}})
  try {
    d.bind('a',media(48000,2,48000))
    d.bind('b',media(48000,1,60000))
    d.bind('c',media(22050,1,32))
    play(d)
    const status=inspect(d)
    assert.deepEqual(status.decodedRates,[22050,48000])
    assert.equal(status.decodedRate,null)
    assert.equal(status.decodedBytes,(2*48000+60000+32)*4)
  } finally {d.free()}
}
{
  const long=media(8000,1,8000*181)
  const d=recording(long)
  try {assert.equal(inspect(d).decodedFiles[0].frames,8000*181)} finally { d.free() }
  reject(long,{seconds:180},/181(?:\.0+)? seconds, limit 180(?:\.0+)?\b.*game\.budgets\.assets/)
}
const short=media(8000,1,80)
reject(short,{seconds:0.005},/seconds, limit.*game\.budgets\.assets/)
recording(short,{seconds:0.01}).free()
reject(short,{fileBytes:short.length-1},/bytes, limit.*game\.budgets\.assets/)
{
  const names=Array.from({length:40},(_,i)=>'s'+i)
  const config={cues:Object.fromEntries(names.map(file=>[file,{file}]))}
  for(const limit of [undefined,32]){
    const d=device(config,{files:limit})
    try {
      const requests=JSON.parse(d.requests())
      assert.equal(requests.length,limit??40)
      for (const {id} of requests)d.bind(id,short)
      play(d)
      const info=inspect(d)
      assert.equal(info.decodedBytes,(limit??40)*320)
      if(limit)assert.match(info.errors[0],/8 files past the limit of 32.*game\.budgets\.assets/)
    } finally {d.free()}
  }
}
console.log('Compiled source-rate PCM, metadata and decode budgets passed')
