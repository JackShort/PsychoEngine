// The compiled player runs on its own thread. Only verified I/O, host message
// delivery and the connection to an AudioWorklet cross this boundary.
import {initSync,SoundPlayer} from './player.js'
import {endings} from './keep.mjs'

let device,mixer,ready,taps=false,deviceSample,frames=0,missed=0,generation=0
let held=false
const observers=new Set()
function wake(){
  for(const resolve of observers)resolve()
  observers.clear()
}
// Wait for the timestamp of an actual consumed packet. At startup the
// hardware can move by several quanta between the first two callbacks.
// A first-quantum estimate, or the page clock, would shift every trigger.
async function outputClock(){
  if(!device||held||deviceSample!==undefined)return
  let done,timer
  try{
    await new Promise(resolve=>{
      done=resolve
      observers.add(done)
      timer=setTimeout(done,1000)
    })
    if(deviceSample===undefined)throw Error('No output device timestamp')
  }finally{observers.delete(done);clearTimeout(timer)}
}
const fail=e=>postMessage({error:String(e?.message??e)})
const request=async path=>{
  const res=await fetch(new URL(path,import.meta.url),{mode:'same-origin',redirect:'error'})
  if(!res.ok)throw Error('Audio unavailable')
  return res
}
async function recording(manifest,{id,limit}) {
  const name='audio/'+id+'.wav', entry=manifest.files?.[name]
  if(!entry?.bytes)throw Error('Missing audio')
  if(entry.bytes>limit)throw Error('Audio budget exceeded')
  // One over the limit of its host lies there in pieces.
  const parts=await Promise.all(endings(entry).map(async part=>(await request(name+part)).blob()))
  const data=await new Blob(parts).arrayBuffer()
  if(data.byteLength!==entry.bytes)throw Error('Audio length mismatch')
  const hash=new Uint8Array(await crypto.subtle.digest('SHA-256',data))
  if(Array.from(hash,n=>n.toString(16).padStart(2,'0')).join('')!==entry.sha256)throw Error('Audio digest mismatch')
  return new Uint8Array(data)
}

function fill() {
  if(!device)return
  for(;;) {
    const count=mixer.packetSize(frames,missed)
    if(!count)break
    const pcm=taps?mixer.renderTap(count):mixer.render(count)
    device.postMessage({pcm},[pcm.buffer])
    frames+=count
  }
}
function flush() {
  frames=0
  deviceSample=undefined
  device?.postMessage({reset:++generation})
  fill()
}
function connect(line) {
  device?.close()
  device=line
  line.onmessage=({data})=>{
    if(line!==device||data.generation!==generation)return
    frames-=data.accepted||0
    deviceSample=data.missing?undefined:data.sample
    if(deviceSample!==undefined&&observers.size)wake()
    if(data.missing)missed++
    try { fill() } catch(e) { line.close(); device=null; fail(e) }
  }
  flush()
}
const textEncoder=new TextEncoder()
function withSpeakerU8(e,text,fn){
  const bytes=typeof text==='string'?textEncoder.encode(text):text
  if(!e?.memory||typeof e.blood_alloc!=='function'||typeof e.blood_free!=='function')return false
  const cap=Math.max(1,bytes.byteLength)
  const ptr=e.blood_alloc(cap,16)>>>0
  if(!ptr)return false
  try{
    if(bytes.byteLength>0)new Uint8Array(e.memory.buffer,ptr,bytes.byteLength).set(bytes)
    return Boolean(fn(ptr,bytes.byteLength))
  }finally{e.blood_free(ptr,cap)}
}
function withSpeakerF32(e,pcm,fn){
  const f32=pcm instanceof Float32Array?pcm:new Float32Array(pcm||0)
  if(!e?.memory||typeof e.blood_alloc!=='function'||typeof e.blood_free!=='function')return false
  const bytes=Math.max(4,f32.byteLength)
  const ptr=e.blood_alloc(bytes,4)>>>0
  if(!ptr)return false
  try{
    if(f32.length>0)new Float32Array(e.memory.buffer,ptr,f32.length).set(f32)
    return Boolean(fn(ptr,f32.length))
  }finally{e.blood_free(ptr,bytes)}
}

/**
 * Handles `spatialMode`, `syncGameAcoustics`, and `voip{Enable,Seat,Submit}` directly
 * against live WASM `pe_speaker_*` exports (falling back to `mixer.control(...)`).
 */
export function dispatchSpeakerOp(target,data){
  if(!target||!data?.op)return false
  const e=target.e??target.wasm??null
  const h=target.h??target.speakerHandle??0n
  if(data.op==='spatialMode'){
    const mode=String(data.mode||'legacy')
    if(h&&typeof e?.pe_speaker_set_spatial_mode==='function'){
      if(withSpeakerU8(e,mode,(p,n)=>e.pe_speaker_set_spatial_mode(h,p,n)))return true
    }
    if(typeof target.control==='function'){target.control(JSON.stringify({op:'spatialMode',mode}));return true}
    return false
  }
  if(data.op==='syncGameAcoustics'){
    if(h&&data.gameHandle&&typeof e?.pe_speaker_sync_game_acoustics==='function'){
      return Boolean(e.pe_speaker_sync_game_acoustics(h,BigInt(data.gameHandle)))
    }
    return false
  }
  if(data.op==='applyAcoustics'){
    const json=typeof data.snapshot==='string'?data.snapshot:(data.snapshot?JSON.stringify(data.snapshot):'')
    if(!json)return false
    if(h&&typeof e?.pe_speaker_apply_acoustics_json==='function'){
      if(withSpeakerU8(e,json,(p,n)=>e.pe_speaker_apply_acoustics_json(h,p,n)))return true
    }
    if(typeof target.applyAcousticsSnapshot==='function')return Boolean(target.applyAcousticsSnapshot(json))
    if(typeof target.control==='function'){target.control(JSON.stringify({op:'applyAcoustics',snapshot:json}));return true}
    return false
  }
  if(data.op==='voipEnable'){
    const order=(data.order===2||data.order==='second')?2:1
    const maxSeats=Math.max(1,(data.maxSeats??16)>>>0)
    if(h&&typeof e?.pe_speaker_voip_enable==='function'){
      return Boolean(e.pe_speaker_voip_enable(h,order>>>0,maxSeats))
    }
    if(typeof target.control==='function'){target.control(JSON.stringify({op:'voipEnable',order,maxSeats}));return true}
    return false
  }
  if(data.op==='voipSeat'){
    const seatId=(data.seatId??0)>>>0
    const pos=Array.isArray(data.worldPos)?data.worldPos:[0,0,-1]
    const gain=Number(data.gain??1)
    const muted=data.muted?1:0
    if(h&&typeof e?.pe_speaker_voip_seat==='function'){
      return Boolean(e.pe_speaker_voip_seat(h,seatId,Number(pos[0]??0),Number(pos[1]??0),Number(pos[2]??-1),gain,muted))
    }
    if(typeof target.control==='function'){
      target.control(JSON.stringify({op:'voipSeat',seatId,worldPos:pos,gain,muted:Boolean(muted)}))
      return true
    }
    return false
  }
  if(data.op==='voipSubmit'){
    const seatId=(data.seatId??0)>>>0
    const f32=data.pcm instanceof Float32Array?data.pcm:new Float32Array(data.pcm||0)
    if(f32.length===0)return false
    if(h&&typeof e?.pe_speaker_voip_submit==='function'){
      if(withSpeakerF32(e,f32,(p,n)=>e.pe_speaker_voip_submit(h,seatId,p,n)))return true
    }
    if(typeof target.control==='function'){
      target.control(JSON.stringify({op:'voipSubmit',seatId,pcm:Array.from(f32)}))
      return true
    }
    return false
  }
  return false
}

async function open({module,build,options}) {
  initSync({module})
  const manifest=await (await request('manifest.json')).json()
  if(manifest.schema!==1||manifest.build!==build)throw Error('Audio manifest mismatch')
  mixer=new SoundPlayer(JSON.stringify({...options,limits:manifest.audioLimits}))
  for(const item of JSON.parse(mixer.requests())) {
    try { mixer.bind(item.id,await recording(manifest,item)) }
    catch(e) { fail(item.id+' · '+(e?.message??String(e))) }
  }
  const {probe}=JSON.parse(mixer.begin())
  postMessage({ready:true,probe,report:JSON.parse(mixer.inspect())})
}
if(typeof globalThis.postMessage==='function'){
globalThis.onmessage=async({data})=>{
  try {
    if(data.module) {
      ready=open(data)
      await ready
      return
    }
    try { await ready } catch { return }
    if(data.audit) {
      const {audit,command,bytes}=data
      try {
        if(command?.op==='schedule')await outputClock()
        const answer=command?JSON.parse(mixer.audition(JSON.stringify({...command,device:deviceSample,queued:frames}),bytes)):null
        if(answer?.captions?.length)postMessage({captions:answer.captions})
        audit.postMessage({answer,report:JSON.parse(mixer.inspect())})
      } catch(e) {audit.postMessage({error:String(e?.message??e)})}
      finally {audit.close()}
    }
    else if(data.line){taps=data.taps;connect(data.line)}
    else if(data.disconnect) {device?.close();device=null;deviceSample=undefined;wake()}
    else if(data.inspect)postMessage({report:JSON.parse(mixer.inspect())})
    else if(data.op==='spatialMode'||data.op==='syncGameAcoustics'||data.op==='applyAcoustics'||data.op==='voipEnable'||data.op==='voipSeat'||data.op==='voipSubmit') {
      dispatchSpeakerOp(mixer,data)
      if(data.op==='spatialMode')postMessage({spatialMode:String(data.mode||'legacy')})
    }
    else {
      const answer=mixer.control(JSON.stringify(data))
      if(answer) {
        const {captions,flush:reset,hold}=JSON.parse(answer)
        if(hold!==undefined){
          held=hold
          deviceSample=undefined
          device?.postMessage({hold})
          if(held)wake()
        }
        if(reset)flush()
        else if(hold===false)fill()
        if(captions?.length)postMessage({captions})
      }
    }
  } catch(e) {
    if(data.module||data.line||data.inspect)postMessage({failure:String(e?.message??e)})
    else fail(e)
  }
}
}
