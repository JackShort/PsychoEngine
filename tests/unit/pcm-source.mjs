// Exercise every sample independently of the browser device clock.
import assert from 'node:assert/strict'
import {decodePcm,Mixer} from '../../web/audio.mjs'

function chunk(name,data){
  const raw=Buffer.alloc(8+data.length+(data.length&1))
  raw.write(name)
  raw.writeUInt32LE(data.length,4)
  data.copy(raw,8)
  return raw
}
const code=(i,c)=>((i*1327+32767*c)%65536)-32768
function media(rate,channels,frames,opts={}){
  const fmt=Buffer.alloc(16)
  fmt.writeUInt16LE(1)
  fmt.writeUInt16LE(channels,2)
  fmt.writeUInt32LE(rate,4)
  fmt.writeUInt32LE(rate*channels*2,8)
  fmt.writeUInt16LE(2*channels,12)
  fmt.writeUInt16LE(opts.bits??16,14)
  const pcm=Buffer.alloc(frames*channels*2)
  for(let c=0;c<channels;c++)for(let i=0;i<frames;i++)pcm.writeInt16LE(code(i,c),2*(c+i*channels))
  const chunks=[chunk('JUNK',Buffer.from([3,2,1])),chunk('fmt ',fmt),chunk('data',pcm)]
  if(opts.repeat)chunks.push(chunks[opts.repeat])
  const size=chunks.reduce((n,x)=>n+x.length,12)
  const file=Buffer.alloc(size)
  file.write('RIFF')
  file.writeUInt32LE(size-8,4)
  file.write('WAVE',8)
  Buffer.concat(chunks).copy(file,12)
  return file.buffer
}
let allocations=0
globalThis.AudioBuffer=class {
  constructor(config){
    allocations++
    Object.assign(this,config)
    this.channels=Array.from({length:this.numberOfChannels},()=>new Float32Array(this.length))
  }
  getChannelData(c){return this.channels[c]}
}
const m=new Mixer({}, {}, 'test')
for(const [rate,ch,n] of [[8000,1,8001],[16000,1,4000],[22050,2,22049],
  [44100,1,44101],[48000,2,48000],[48000,1,60000],[96000,2,479]]){
  const source=media(rate,ch,n)
  const buffer=decodePcm(source,n*ch*4)
  assert.equal(buffer.numberOfChannels,ch)
  assert.equal(buffer.sampleRate,rate)
  assert.equal(buffer.length,n)
  for(let c=0;c<ch;c++){
    const data=buffer.getChannelData(c)
    for(let i=0;i<n;i++)assert.equal(data[i],code(i,c)/32768)
  }
  if(rate===48000)m.files.set(String(n),buffer)
  assert.throws(()=>decodePcm(source,n*ch*4-1))
}
assert.equal(allocations,7)
assert.equal(m.inspect().decodedRate,48000)
assert.equal(m.inspect().decodedBytes,(2*48000+60000)*4)
m.files.set('extra',m.decodePcm(media(22050,1,32)))
assert.deepEqual(m.inspect().decodedRates,[22050,48000])
assert.equal(m.inspect().decodedRate,null)
for(const bytes of [media(7999,1,1),media(96001,1,1),media(48000,3,20),
  media(48000,1,1,{bits:8}),media(48000,2,0),
  media(48000,1,4,{repeat:1}),media(48000,1,4,{repeat:2}),
  media(48000,1,4).slice(0,-1),new ArrayBuffer(11)])
  assert.throws(()=>decodePcm(bytes))
assert.equal(allocations,8)
// Only a limit the caller passes applies.
const long=media(8000,1,8000*181)
assert.throws(()=>decodePcm(long,undefined,180),/181 seconds, limit 180.*game\.budgets\.assets/)
assert.equal(decodePcm(long).length,8000*181)

// The loader plays every file a project ships, and holds to the limits its
// export states, naming the setting to raise.
{
  const {createHash}=await import('node:crypto')
  const source=Buffer.from(media(8000,1,80)),sha256=createHash('sha256').update(source).digest('hex')
  const names=Array.from({length:40},(_,i)=>'s'+i)
  const load=async audioLimits=>{
    const manifest={build:'test',schema:1,audioLimits,
      files:Object.fromEntries(names.map(id=>['audio/'+id+'.wav',{bytes:source.length,sha256}]))}
    globalThis.fetch=async url=>String(url).endsWith('manifest.json')
      ?{ok:true,json:async()=>manifest}:{ok:true,arrayBuffer:async()=>Uint8Array.from(source).buffer}
    const mixer=new Mixer({cues:Object.fromEntries(names.map(file=>[file,{file}]))},{},'test')
    await mixer.preload()
    return mixer
  }
  const all=await load()
  assert.equal(all.files.size,40)
  assert.deepEqual(all.errors,[])
  for(const [limits,loaded,reason] of [[{files:32},32,/8 files past the limit of 32/],
    [{fileBytes:source.length-1},0,/bytes, limit/],[{decodedBytes:320*3},3,/exceeded/],[{seconds:.005},0,/seconds, limit/]]){
    const some=await load(limits)
    assert.equal(some.files.size,loaded)
    assert.match(some.errors[0],reason)
    assert(some.errors.every(e=>e.includes('game.budgets.assets')))
  }
}
console.log('Source-rate PCM and decode budgets passed')
