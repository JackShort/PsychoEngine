// Calls of the live host to the engine. A process of its own for every call takes longer to start
// than most calls take, so they go to the one that stays (docs/daemon.md). While there is none, and
// whenever it is gone or refuses, the call runs by itself. Each brings its requestKey, so one that
// was already saved gives its receipt.
import net from 'node:net'
import {execFile} from 'node:child_process'
import {promisify} from 'node:util'

const start=promisify(execFile)
const LARGEST=128*1024*1024
const PATIENCE=720_000

/** One request and its answer, or null if nobody answered. */
function exchange(address,request){
  return new Promise(resolve=>{
    let text='',size=0
    const socket=net.connect(address,()=>socket.write(JSON.stringify(request)+'\n'))
    const done=()=>{socket.destroy();try{resolve(JSON.parse(text))}catch{resolve(null)}}
    socket.setEncoding('utf8')
    socket.setTimeout(PATIENCE,done)
    socket.on('data',part=>{
      size+=part.length
      if(size>LARGEST)return socket.destroy()
      text+=part
      if(part.endsWith('\n'))done()
    })
    socket.on('error',done)
    socket.on('close',done)
  })
}
const failed=told=>Object.assign(Error(told.message||JSON.stringify(told)),{details:told})

// A named service retains the project's writer lock. Commands from its own
// Studio must return there, including undo, background builds and drafts.
// Do not retry a refused call in another process or expose the token to a page.
function projectService(service,actor,session){
  let sequence=0
  const unavailable=()=>failed({code:'studio_service_unavailable',message:'The service that opened Studio is unavailable'})
  const send=async request=>{
    if(service.socket)return exchange(service.socket,request)
    if(!Number.isInteger(service.port)||service.port<1||service.port>65535||!service.token)throw unavailable()
    const reply=await fetch('http://127.0.0.1:'+service.port+'/api/rpc',{
      method:'POST',redirect:'error',signal:AbortSignal.timeout(PATIENCE),
      headers:{Authorization:'Bearer '+service.token,'Content-Type':'application/json'},
      body:JSON.stringify(request)
    })
    if(!reply.ok)throw unavailable()
    const chunks=[]
    let size=0
    for await(const chunk of reply.body){
      size+=chunk.length
      if(size>LARGEST)throw unavailable()
      chunks.push(chunk)
    }
    return JSON.parse(Buffer.concat(chunks).toString('utf8'))
  }
  return {
    ready:()=>Promise.resolve(),
    async call(op,args){
      const request={api:1,id:++sequence,actor,op,args:{...args,session}}
      const reply=await send(request).catch(()=>null)
      if(!reply||reply.id!==request.id||reply.actor!==actor)throw unavailable()
      if(reply.error)throw failed(reply.error)
      if(reply.result===undefined)throw unavailable()
      return reply.result
    }
  }
}

export function createEngine({bin,actor='local',session,run=start,service}){
  if(service)return projectService(service,actor,session)
  let stays=null,looking=null
  const alone=async argv=>{
    try{
      return JSON.parse((await run(bin,argv,{maxBuffer:8*1024*1024,windowsHide:true})).stdout)
    }catch(e){
      let told=null
      try{told=JSON.parse(e.stdout)}catch{}
      throw told?.message?failed(told):e
    }
  }
  /** Find the process that stays, or start one. Nobody waits for it. */
  const look=()=>looking??=alone(['__stay']).catch(()=>null).then(found=>{stays=found?.address?found:null;looking=null})
  look()
  return {
    ready:()=>looking??Promise.resolve(),
    async call(op,args){
      if(stays){
        const asked=stays
        const answer=await exchange(asked.address,{...asked.request,actor,op,args:{...args,session}})
        if(answer?.result!==undefined)return answer.result
        // A general error may come from what that process can't do and one of ours can.
        if(answer?.error?.message&&answer.error.code!=='invalid_request')throw failed(answer.error)
        if(!answer&&stays===asked){stays=null;look()}
      }
      const out=await alone(['--actor',actor,'--session',session,op,JSON.stringify(args)])
      if(out?.ok===false||out?.error)throw failed(out.error?.message?out.error:out)
      return out
    },
  }
}
