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

export function createEngine({bin,actor='local',session,run=start}){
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
