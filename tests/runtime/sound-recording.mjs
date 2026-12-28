// Independent cooked fixtures and a real engine instance for the sound tests.
import assert from 'node:assert/strict'
import {openPlayer, play} from './sound-player.mjs'

export const {SoundPlayer} = await openPlayer()
function chunk(name,data){
  const raw=Buffer.alloc(8+data.length+(data.length&1))
  raw.write(name)
  raw.writeUInt32LE(data.length,4)
  data.copy(raw,8)
  return raw
}
export const code=(i,c)=>((i*1327+32767*c)%65536)-32768
export function media(rate,channels,frames,opts={}){
  const fmt=Buffer.alloc(16)
  fmt.writeUInt16LE(1)
  fmt.writeUInt16LE(channels,2)
  fmt.writeUInt32LE(rate,4)
  fmt.writeUInt32LE(rate*channels*2,8)
  fmt.writeUInt16LE(2*channels,12)
  fmt.writeUInt16LE(opts.bits??16,14)
  const pcm=Buffer.alloc(frames*channels*2)
  for(let c=0;c<channels;c++)for(let i=0;i<frames;i++)pcm.writeInt16LE(opts.samples ? Math.round(opts.samples[c][i] * 32768) : code(i,c),2*(c+i*channels))
  const chunks=[chunk('JUNK',Buffer.from([3,2,1])),chunk('fmt ',fmt),chunk('data',pcm)]
  if(opts.repeat)chunks.push(chunks[opts.repeat])
  const size=chunks.reduce((n,x)=>n+x.length,12)
  const file=Buffer.alloc(size)
  file.write('RIFF')
  file.writeUInt32LE(size-8,4)
  file.write('WAVE',8)
  Buffer.concat(chunks).copy(file,12)
  return file
}

export function device(base, limits={}, prefs={}, rate=48000) {
  return new SoundPlayer(JSON.stringify({base:{reverb:0,...base},rate,prefs:{volume:1,sound:true,...prefs},limits}))
}
export const inspect = d => JSON.parse(d.inspect())

export function recording(source, limits={}, settings={}) {
  const d=device(settings.base ?? {cues:{line:{file:'one',bus:'dialogue'}}},limits,settings.prefs,settings.rate)
  try {
    const files=JSON.parse(d.requests())
    assert.deepEqual(files.map(r=>r.id),['one'])
    d.bind('one', new Uint8Array(source))
    play(d,settings.tick??0)
    return d
  } catch (e) {
    d.free()
    throw e
  }
}
