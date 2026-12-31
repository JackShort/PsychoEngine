// Exercise the same worker and compiled SoundPlayer as an exported player.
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
  for(const name of ['audio-graphs.mjs','keep.mjs'])copyFileSync(new URL('../../web/'+name,import.meta.url),join(root,name))
  copyFileSync(join(base,'player.js'),join(root,'player.js'))
  const player=await import(pathToFileURL(join(root,'player.js')))
  const module=new WebAssembly.Module(readFileSync(join(base,'player_bg.wasm')))
  player.initSync({module})
  let sequence=0
  async function check(files,provided=false,budgets){
    const manifest={schema:1,build:'test',files:{}}
    const graphs={}
    for(const [id,bytes] of Object.entries(files)){
      manifest.files['audio/'+id+'.wav']={bytes:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex')}
      graphs[id]={duration:.03,nodes:[{id:'take',type:'sample',file:id,start:0,end:960}]}
    }
    const options={base:{graphs},budgets}
    let report
    if(provided){
      // Direct transfers use the same compiled asset requests as the worker.
      const d=new player.SoundPlayer(JSON.stringify(options))
      try{
        for(const {id} of JSON.parse(d.requests()))d.bind(id,files[id])
        d.begin()
        report=JSON.parse(d.inspect())
      }finally{d.free()}
    }else{
      const replies=[]
      let reads=0
      globalThis.onmessage=null
      globalThis.postMessage=row=>replies.push(row)
      globalThis.fetch=async url=>{
        if(url.pathname.endsWith('/manifest.json'))return Response.json(manifest)
        reads++
        return new Response(files[url.pathname.split('/').pop().split('.')[0]])
      }
      await import(pathToFileURL(join(root,'audio-graphs.mjs'))+'?trial='+sequence++)
      await globalThis.onmessage({data:{module,build:'test',options}})
      if(budgets?.assets?.maxAudioDecodedBytes&&budgets.assets.maxAudioStreamBytes)assert.equal(reads,0)
      for(const reply of replies){
        if(reply.error||reply.failure)throw Error(reply.error||reply.failure)
        if(reply.ready)report=reply.report
      }
      assert.equal(reads,Object.keys(files).length)
    }
    assert.deepEqual(report.errors||[],[])
    const samples=report.graphs.samples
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
    await assert.rejects(check({a:stream(8420)},provided,small),/Audio budget exceeded/)
  console.log('Audio graph file budgets passed')
  // A trimmed take must sound exactly like the same samples of the full
  // render, including with a nonintegral number of mixer and transfer blocks.
  copyFileSync(new URL('../runtime/cinema-mix.mjs',import.meta.url),join(root,'mix.mjs'))
  const {soundtrack}=await import(pathToFileURL(join(root,'mix.mjs')))
  const clip=pcm(1)
  for(let i=44;i<clip.length;i+=2)clip.writeInt16LE((i*331)%8191+1,i)
  const entry={bytes:clip.length,sha256:createHash('sha256').update(clip).digest('hex')}
  const manifest={schema:1,build:'test',files:{'audio/pulse.wav':entry}}
  globalThis.fetch=async url=>url.pathname.endsWith('/manifest.json')?Response.json(manifest):new Response(clip)
  const project={reverb:0,cues:{pulse:{file:'pulse',bus:'effects'}}}
  const event={id:'one',cue:'pulse',sample:887}
  const take={samples:24001,offset:0,events:[event],listeners:[{sample:0,eye:[0,0,0],target:[0,0,-1]}]}
  async function mix(changes={}){
    const input={...take,...changes},out=new Float32Array(input.samples*2)
    let cursor=0,progress=0
    const report=await soundtrack(input,project,'test',chunk=>{
      out.set(chunk,cursor)
      cursor+=chunk.length
    },(done,total)=>{progress=done/total})
    assert.equal(progress,1)
    assert.equal(cursor,out.length)
    assert.equal(report.samples,input.samples)
    assert.equal(report.offset,input.offset)
    assert.equal(report.rate,48000)
    assert.equal(report.maxDriftSamples,0)
    assert.equal(report.voices,1)
    assert.equal(report.stem,input.stem||'mix')
    assert.deepEqual(report.files,['pulse'])
    assert(out.every(Number.isFinite))
    return out
  }
  const all=await mix()
  assert.equal(all.findIndex(x=>x!==0),event.sample*2)
  assert.deepEqual(await mix({offset:8731,samples:take.samples-8731}),all.slice(8731*2))
  assert.deepEqual(await mix({stem:'effects'}),all)
  assert((await mix({stem:'ambient'})).every(x=>x===0))
  const cursor={playing:true,instance:'air',cue:'pulse',tick:0,sourceSample:123,sourceFraction:.25,
    generation:1,revision:1,sourceRate:48000,frames:48000,rate:1,loop:true}
  const named={...event,cursor,sample:231,untilSample:1892}
  const steady=await mix({events:[named]})
  const retimed=await mix({events:[{...named,rates:[.5,.75,1.25,1.5]}]})
  assert.equal(steady.findIndex(x=>x!==0),named.sample*2)
  assert(steady.slice(named.untilSample*2).every(x=>x===0))
  assert.deepEqual(steady.slice(0,257*2),retimed.slice(0,257*2))
  assert.notDeepEqual(steady,retimed)
  await assert.rejects(mix({events:[event,event]}),/duplicate audio event/)
  await assert.rejects(mix({events:[{...event,sample:take.samples}]}),/cue out of bounds/)
  await assert.rejects(mix({events:[{...named,untilSample:0}]}),/invalid cursor interval/)
  await assert.rejects(mix({listeners:[]}),/invalid PCM range/)
  entry.sha256='wrong'
  await assert.rejects(mix(),/digest mismatch/)
  console.log('Film samples, off-grid onsets, trims, stems, cursor rates and sealed files passed')
}finally{
  globalThis.fetch=originalFetch
  delete globalThis.onmessage
  delete globalThis.postMessage
  rmSync(root,{force:true,recursive:true})
}
