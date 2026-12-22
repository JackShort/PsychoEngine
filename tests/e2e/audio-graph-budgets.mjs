// Exercise the same module and Wasm SoundBank as an exported player.
// Usage: node tests/e2e/audio-graph-budgets.mjs target/client
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {copyFileSync,mkdtempSync,readFileSync,rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'

const base=process.argv[2]||'target/client'
const root=mkdtempSync(join(tmpdir(),'player-graph-'))
const block=2041,rate=48000
function stream(blocks){
  const file=Buffer.alloc(60+blocks*1024)
  file.write('RIFF');file.writeUInt32LE(file.length-8,4);file.write('WAVEfmt ',8)
  file.writeUInt32LE(20,16);file.writeUInt16LE(17,20);file.writeUInt16LE(1,22);file.writeUInt32LE(rate,24)
  file.writeUInt32LE(Math.floor(rate*1024/block),28);file.writeUInt16LE(1024,32);file.writeUInt16LE(4,34)
  file.writeUInt16LE(2,36);file.writeUInt16LE(block,38);file.write('fact',40);file.writeUInt32LE(4,44)
  file.writeUInt32LE(blocks*block,48);file.write('data',52);file.writeUInt32LE(blocks*1024,56)
  return file
}
function pcm(seconds){
  const file=Buffer.alloc(44+seconds*rate*2)
  file.write('RIFF');file.writeUInt32LE(file.length-8,4);file.write('WAVEfmt ',8)
  file.writeUInt32LE(16,16);file.writeUInt16LE(1,20);file.writeUInt16LE(1,22);file.writeUInt32LE(rate,24)
  file.writeUInt32LE(rate*2,28);file.writeUInt16LE(2,32);file.writeUInt16LE(16,34)
  file.write('data',36);file.writeUInt32LE(file.length-44,40)
  return file
}
const originalFetch=globalThis.fetch
try{
  for(const name of ['audio.mjs','audio-graphs.mjs'])copyFileSync(new URL('../../web/'+name,import.meta.url),join(root,name))
  copyFileSync(join(base,'player.js'),join(root,'player.js'))
  const {prepare}=await import(pathToFileURL(join(root,'audio-graphs.mjs')))
  const wasm=new WebAssembly.Module(readFileSync(join(base,'player_bg.wasm')))
  async function check(files,provided=false,budgets){
    const manifest={schema:1,build:'test',files:{}}
    const graphs={}
    for(const [id,bytes] of Object.entries(files)){
      manifest.files['audio/'+id+'.wav']={bytes:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex')}
      graphs[id]={duration:.03,nodes:[{id:'take',type:'sample',file:id,start:0,end:960}]}
    }
    globalThis.fetch=async url=>{
      if(url.pathname.endsWith('/manifest.json'))return Response.json(manifest)
      assert(!provided)
      return new Response(files[url.pathname.split('/').pop().split('.')[0]])
    }
    const mixer={config:{graphs},build:'test',waiting:[],budgets}
    await prepare(mixer,wasm,null,provided?new Map(Object.entries(files)):null)
    const samples=mixer.graphs.plan.samples
    assert(samples.ready)
    assert.equal(samples.bytes,Object.values(files).reduce((sum,v)=>sum+v.length,0))
    return samples
  }
  for(const provided of [false,true]){
    // PCM and streams stay separate in one bank.
    const samples=await check({air:stream(5400),wind:stream(3600),click:pcm(2)},provided)
    assert(samples.files.air.stream&&samples.files.wind.stream&&!samples.files.click.stream)
    // Without game.budgets neither kind of file is limited.
    await check({a:pcm(50),b:pcm(50)},provided)
    await check({a:stream(24576)},provided)
    // Budgets a project asks for apply to each kind separately.
    const files={rain:stream(8420),click:pcm(1)},assets={maxAudioDecodedBytes:100000}
    await check(files,provided,{assets})
    const refused=(files,assets,error)=>assert.rejects(check(files,provided,{assets}),error)
    await refused({a:pcm(1),b:pcm(1)},assets,/PCM sample files total .* limit 100000 \(raise game\.budgets\.assets\.maxAudioDecodedBytes\)/)
    await refused({a:stream(60),b:stream(60)},{maxAudioStreamBytes:100000},/streamed sample files total .*maxAudioStreamBytes/)
    await refused({a:pcm(2)},{maxAudioSeconds:1},/maxAudioSeconds/)
    await refused(files,{maxAudioFiles:1},/2 sample files, limit 1 .*maxAudioFiles/)
    await assert.rejects(check({a:pcm(100)},provided,{profile:'web'}),/limit 8388608 .*maxAudioFileBytes/)
  }
  // A file no allowance can hold is refused before it is read.
  const small={assets:{maxAudioDecodedBytes:100000,maxAudioStreamBytes:100000}}
  for(const provided of [false,true])
    await assert.rejects(check({a:stream(8420)},provided,small),/budget exceeded: a is \d+ bytes, limit 100000 .*game\.budgets\.assets/)
  console.log('Audio graph file budgets passed')
}finally{
  globalThis.fetch=originalFetch
  rmSync(root,{force:true,recursive:true})
}
