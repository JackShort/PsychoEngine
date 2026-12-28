// The compiled player runs on its own thread. Only verified I/O, host message
// delivery and the connection to an AudioWorklet cross this boundary.
import {initSync,SoundPlayer} from './player.js'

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
  const data=await (await request(name)).arrayBuffer()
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
onmessage=async({data})=>{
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
