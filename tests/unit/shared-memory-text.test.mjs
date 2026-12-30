// A browser's TextDecoder refuses a view into memory that threads share, and Node's does not.
// So the page's readers run here against a decoder as strict as a browser's.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {test} from 'node:test'

class StrictDecoder{
  decode(bytes){
    if(bytes&&(bytes.buffer??bytes) instanceof SharedArrayBuffer)throw TypeError('The provided ArrayBufferView value must not be shared.')
    return bytes?new TextDecoder().decode(bytes):''
  }
}
const web=name=>readFileSync(new URL('../../web/'+name,import.meta.url),'utf8')
const reader=(name,start,end,result)=>{
  const source=web(name),from=source.indexOf(start),to=source.indexOf(end,from)
  assert(from>=0&&to>from,`${name} holds ${start}`)
  return Function('TextDecoder',source.slice(from,to)+`\nreturn ${result}`)(StrictDecoder)
}
const readers={
  'player.mjs':reader('player.mjs','let _decoder =','const getEncoder','decodePlayerText'),
  'runtime.mjs':reader('runtime.mjs','const utf8Reader =','const message =','text'),
}

for(const [name,read] of Object.entries(readers))test(`${name} reads text out of shared and of its own memory`,()=>{
  const words=new TextEncoder().encode('…burnt snow')
  const shared=new Uint8Array(new SharedArrayBuffer(64),8,words.length)
  shared.set(words)
  assert.equal(read(shared),'…burnt snow')
  assert.equal(read(words),'…burnt snow')
  assert.equal(read(words.slice()),'…burnt snow')
})

test('no other part of the page reads text straight out of the module\'s memory',()=>{
  for(const name of ['audio.mjs','audio-graphs.mjs','levels.mjs','materials.mjs','network-render.mjs','thread-player.mjs','transfer.mjs','video.mjs','webrtc_voip.mjs']){
    const source=web(name)
    assert(!/memory\.buffer/.test(source)||!/\.decode\(/.test(source),`${name} decodes text and looks into the module's memory`)
  }
})
