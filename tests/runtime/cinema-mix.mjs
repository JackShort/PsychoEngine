// The player schedules and mixes the sealed take. This host only delivers
// verified recordings and forwards interleaved stereo packets to the encoder.
import {SoundPlayer} from './player.js'

async function read(name){
  const r=await fetch(new URL(name,import.meta.url),{mode:'same-origin',redirect:'error'})
  if(!r.ok)throw Error('missing audio: '+name)
  return r
}

async function playback(options,build,render){
  const manifest=await (await read('manifest.json')).json()
  if(manifest.schema!==1||manifest.build!==build)throw Error('Audio manifest mismatch')
  const overlay=options.clip?manifest.presentation?.audio:options.overlay
  const player=new SoundPlayer(JSON.stringify({...options,overlay,limits:manifest.audioLimits}))
  try{
    for(const {id,limit} of JSON.parse(player.requests())){
      const name='audio/'+id+'.wav', entry=manifest.files?.[name]
      if(!entry?.bytes)throw Error('missing audio: '+name)
      if(entry.bytes>limit)throw Error('Audio budget exceeded')
      const bytes=await (await read(name)).arrayBuffer()
      if(bytes.byteLength!==entry.bytes)throw Error('Audio length mismatch')
      const hash=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))
      if(Array.from(hash,n=>n.toString(16).padStart(2,'0')).join('')!==entry.sha256)
        throw Error('Audio digest mismatch')
      player.bind(id,new Uint8Array(bytes))
    }
    player.begin()
    return await render(player)
  } finally {player.free()}
}

export async function soundtrack(input,base,build,send,progress){
  const options=base&&Object.hasOwn(base,'base')?base:{base}
  return playback({...options,film:input},build,async player=>{
    let last=performance.now()
    for(;;){
      const {count,skip,done,total}=JSON.parse(player.control('{"op":"film"}'))
      if(!count)break
      const pcm=player.render(count)
      if(count>skip)await send(skip?pcm.slice(2*skip):pcm)
      if(progress&&(done===total||performance.now()-last>=500)){
        await progress(done,total)
        last=performance.now()
      }
    }
    return JSON.parse(player.inspect()).film
  })
}

// A game recording is observed beside the running simulation. The native
// desk owns the event cursor, listener, probe, source timing and PCM format.
// The host supplies the selected camera and batches writes to the encoder.
export async function recordPreview(clip,options,build,game,seek,lens,send,progress){
  return playback({...options,clip},build,async player=>{
    const status=()=>JSON.parse(player.control('{"op":"clip"}'))
    let step=status()
    await seek(step.baseTick)
    let last=performance.now(),used=0
    const output=new Uint8Array(65536)
    while(!step.complete){
      if(step.advance)game.advance(1)
      const packet=player.recordGame(game,step.observe?JSON.stringify(lens()):'null')
      if(used+packet.length>output.length){
        await send(output.subarray(0,used))
        used=0
      }
      output.set(packet,used)
      used+=packet.length
      step=status()
      if(progress&&(step.complete||performance.now()-last>=500)){
        await progress(step.done,step.total)
        last=performance.now()
      }
    }
    if(used)await send(output.subarray(0,used))
    return JSON.parse(player.inspect()).clip
  })
}
