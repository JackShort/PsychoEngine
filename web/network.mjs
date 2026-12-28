// The independent browser replica. This module is included only in network
// games and local developer listeners. Peers submit intent, never state.
let playerBindings
async function loadPlayerBindings(override=null){
  if(override)return override
  return playerBindings??=await import('./player.js')
}

const MEDIA_PATTERN=/^(interface\.pui|levels\.json|(levels\/[0-9a-f]{20}\/)?(world\.sky|background\.sky|scenery\.json|(scenery|materials|actors)\/[a-zA-Z0-9_.-]+\.(mesh|mat|act)))$/
const ASSET_PATTERN=/^(world\.json|orders\.(?:venom|psbc)|scripts\/game\.wasm|navigation\.tiles|player_bg\.wasm)$/
const INVITATION_PATTERN=/^(?:peer|spec)_[a-f0-9]{32}$/

export class ReliableTransport{
  #key
  counters={transport:'http',requests:0,sent:0,received:0}
  constructor(key=null){
    if(key===null||key==='')this.#key='lobby'
    else this.authorize(key)
  }
  authorize(key){
    if(typeof key!=='string'||!INVITATION_PATTERN.test(key))throw Error('Enter the private invitation from your host.')
    this.#key=key
  }
  close(){}
  async media(name){
    if(!MEDIA_PATTERN.test(name))
      throw Error('Unknown renderer asset')
    const reply=await fetch(new URL('media/'+name,import.meta.url),{
      credentials:'omit',mode:'same-origin',redirect:'error',cache:'no-store',signal:AbortSignal.timeout(20000),
      headers:{Authorization:'Bearer '+this.#key}
    })
    if(!reply.ok)throw Error('Local presentation unavailable for this invitation')
    const bytes=new Uint8Array(await reply.arrayBuffer())
    this.counters.mediaBytes=(this.counters.mediaBytes||0)+bytes.length
    return bytes
  }
  async exchange(message){
    const body=JSON.stringify(message)
    this.counters.requests++
    this.counters.sent+=new TextEncoder().encode(body).length
    const request=new Request(new URL('./messages',import.meta.url),{
      method:'POST',mode:'same-origin',redirect:'error',credentials:'omit',cache:'no-store',signal:AbortSignal.timeout(10000),
      headers:{'Content-Type':'application/json',Authorization:'Bearer '+this.#key},
      body
    })
    let response,payload
    try{
      response=await fetch(request)
      payload=await response.arrayBuffer()
    }catch(cause){
      throw Object.assign(Error('Local response interrupted',{cause}),{retryable:true})
    }
    this.counters.received+=payload.byteLength
    const text=new TextDecoder().decode(payload)
    if(!response.ok){
      if(response.status===503)throw Object.assign(Error('Local reply queue busy'),{retryable:true})
      let reason
      try{reason=JSON.parse(text)}catch{}
      const err=Error(reason?.message||'Peer disconnected or invitation expired')
      err.status=response.status
      if(reason?.roster)err.roster=reason.roster
      throw err
    }
    return JSON.parse(text)
  }
}

function defaultWsUrl(){
  const u=new URL('./ws',import.meta.url)
  u.protocol=u.protocol==='https:'?'wss:':'ws:'
  return u.href
}
function wsHref(raw){
  let parsed
  const base=globalThis.location?.href??'http://127.0.0.1/'
  try{parsed=new URL(raw,base)}catch{throw Error('Enter a valid ws:// or wss:// host URL.')}
  if(parsed.protocol==='http:')parsed.protocol='ws:'
  else if(parsed.protocol==='https:')parsed.protocol='wss:'
  if(!['ws:','wss:'].includes(parsed.protocol)||parsed.username||parsed.password)
    throw Error('Enter a valid ws:// or wss:// host URL.')
  return parsed.href
}
// Cross-shard handoff target validated from the authoritative shard's push.
export function handoffTargetOf(value){
  if(!value||typeof value.shard!=='string'||!value.shard||typeof value.wsUrl!=='string'||value.wsUrl.length>512)return null
  if(typeof value.handoffToken!=='string'||!value.handoffToken.startsWith('shd1_'))return null
  try{
    return {
      shard:value.shard,
      sourceShard:typeof value.sourceShard==='string'?value.sourceShard:null,
      url:typeof value.url==='string'?value.url:'',
      wsUrl:wsHref(value.wsUrl),
      datagram:datagramOf(value.datagram),
      handoffToken:value.handoffToken,
      handoffTick:Number.isSafeInteger(value.handoffTick)?value.handoffTick:0,
      nextSeq:Number.isSafeInteger(value.nextSeq)&&value.nextSeq>=1?value.nextSeq:1,
      ackSeq:Number.isSafeInteger(value.ackSeq)&&value.ackSeq>=0?value.ackSeq:0,
      entity:typeof value.entity==='string'?value.entity:null,
      digest:typeof value.digest==='string'?value.digest:''
    }
  }catch{return null}
}
// The transport and game share the public player instance. In a packaged
// game player.js and player_bg.wasm are public build files available before
// the private invitation. A worker or Node host can attach its own loaded
// instance instead of fetching another one.
let networkPlayer, playerModule
export function connectNetwork(bindings,module){
  if(typeof bindings?.NetPredict!=='function'||typeof bindings?.NetReplica!=='function')
    throw Error('The player is missing the network client')
  networkPlayer=bindings
  playerModule=module
}
export async function prepareNetwork(){
  if(networkPlayer)return
  const bindings=await loadPlayerBindings()
  const module=await compilePlayer(null)
  await bindings.default({module})
  connectNetwork(bindings,module)
}
if(/^https?:/.test(import.meta.url))await prepareNetwork()

const query=(op,value)=>networkPlayer.pe_net_query(op,JSON.stringify(value??null))
export function sha256Hex(value){
  const bytes=typeof value==='string'?new TextEncoder().encode(value):new Uint8Array(value)
  return networkPlayer.pe_net_sha256(bytes)
}
export const canonicalJson=value=>query('canonical',value)
export const computeHotPatchDigest=patch=>query('digest',patch)
export const verifyHotPatchDigest=patch=>JSON.parse(query('verify',patch))

// Projected prediction, collision displacement, correction and smoothing run
// inside the engine. A cast uses the Game's read-only collision interface.
export class ProjectedPredictor {
  #model
  #collider
  #step
  constructor({game,collider,stepFn,...settings}={}){
    const move=game?.predictMove??game?.predict_move
    this.#collider=typeof collider==='function'?collider
      :typeof collider?.predictMove==='function'?r=>collider.predictMove(r)
      :typeof move==='function'?r=>move.call(game,JSON.stringify(r)):null
    this.#step=typeof stepFn==='function'?stepFn:null
    this.#model=new networkPlayer.NetPredict(JSON.stringify({
      ...settings,hasCollider:!!this.#collider,custom:!!this.#step
    }))
  }
  #call(op,data=null){
    let out=JSON.parse(this.#model.command(op,JSON.stringify(data)))
    while(out?.cast||out?.step){
      let result
      if(out.cast){
        try{
          result=this.#collider(out.cast)
          if(typeof result==='string')result=JSON.parse(result)
        }catch{result=null}
      }else{
        const {pose,input,dt,config}=out.step
        result=this.#step(pose,input,dt,config)
      }
      out=JSON.parse(this.#model.command('reply',JSON.stringify(result??null)))
    }
    return out
  }
  get entityId(){return this.#call('entity')}
  set entityId(id){this.#call('assign',id||null)}
  get initialized(){return this.#call('ready')}
  get predictedPose(){return this.#call('pose')}
  get errorOffset(){return this.#call('offset')}
  get pendingBuffer(){return this.#call('pending')}
  get telemetry(){return this.#call('telemetry')}
  pendingFrom(seq){return this.#call('since',{seq})}
  reset(pose,ack=0,{preserveVisualOffset:preserve=false}={}){return this.#call('reset',{pose,ack,preserve})}
  recordInput(seq,tick,input,dt){return this.#call('predict',{seq,tick,input:input??{},dt})}
  reconcile(pose,ack,{force=false}={}){return this.#call('reconcile',{pose,ack,force})}
  stepSmoothing(dt){return this.#call('smooth',{dt})}
  visualPose(){return this.#call('visual')}
  free(){this.#model.free()}
}

// Host migration. A room that has a standby names it in the roster. The
// address comes from the host this client already trusts with the game.
function successorOf(value){
  if(!value||typeof value.wsUrl!=='string'||value.wsUrl.length>512)return null
  try{
    return {
      url:typeof value.url==='string'?value.url:'',
      wsUrl:wsHref(value.wsUrl),
      datagram:datagramOf(value.datagram)
    }
  }catch{return null}
}
// Raw datagram slices and diagnostic maps are JS platform values. The
// compiled codec owns the frame size, byte layout and atomic baseline.
let outgoing
export function splitFrame(id,bytes){
  outgoing??=new networkPlayer.NetFrames()
  const count=outgoing.split(id,bytes)
  return count?Array.from({length:count},(_,i)=>outgoing.part(i)):null
}
export class Reassembly{
  #inbox=new networkPlayer.NetFrames()
  accept(datagram){
    const complete=this.#inbox.accept(datagram)
    return complete.length?complete:null
  }
  free(){this.#inbox.free()}
}

function datagramOf(value){
  if(!value||typeof value.url!=='string'||!value.url.startsWith('https://')||value.url.length>512)return null
  if(Array.isArray(value.hashes)&&value.hashes.length&&value.hashes.length<=4&&
     value.hashes.every(h=>h?.algorithm==='sha-256'&&h.value instanceof Uint8Array&&h.value.length===32)){
    return {url:new URL(value.url).href,hashes:value.hashes,maxFrameBytes:value.maxFrameBytes}
  }
  if(!Array.isArray(value.certificateHashes)||!value.certificateHashes.length||value.certificateHashes.length>4)return null
  try{
    const hashes=value.certificateHashes.map(text=>{
      const bytes=Uint8Array.from(atob(text),c=>c.charCodeAt(0))
      if(bytes.length!==32)throw Error('hash')
      return {algorithm:'sha-256',value:bytes}
    })
    return {url:new URL(value.url).href,hashes,maxFrameBytes:value.maxFrameBytes}
  }catch{return null}
}
const replicas=new WeakMap()
function releaseReplica(state){
  replicas.get(state)?.free()
  replicas.delete(state)
}
const asPieces=row=>row?{...row,joints:new Float32Array(row.joints)}:null
export function decodeProjectedPieces(raw){return asPieces(JSON.parse(query('pieces',raw)))}
export function decodeBinaryDelta(input,state){
  let native=state&&replicas.get(state)
  if(!native){
    native=new networkPlayer.NetReplica(
      JSON.stringify([...(state?.names??[])]),JSON.stringify([...(state?.baselines??[])]))
    if(state)replicas.set(state,native)
  }
  try{
    const bytes=input instanceof Uint8Array?input:new Uint8Array(input)
    const {frame,names,changed,removed}=JSON.parse(native.decode(bytes))
    for(const entity of frame.entities)if(entity.pieces)entity.pieces=asPieces(entity.pieces)
    if(state?.names)for(const [key,value] of names)state.names.set(key,value)
    if(state?.baselines){
      if(frame.baseline)state.baselines.clear()
      for(const [key,value] of changed)state.baselines.set(key,value)
      for(const key of removed)state.baselines.delete(key)
    }
    return frame
  }finally{if(!state)native.free()}
}

const MIGRATION_TIMEOUT_MS=150000
// Try the standby and the host in turn until one answers as the authority.
// A standby that has not taken over replies 503, which is retryable. With
// pinned set the host itself sent this client away, so only `next` is tried.
async function reach(link,next,pinned,timeout,attempt,stopped){
  const home=link.url
  const homeDatagram=link.datagramInfo??null
  const until=performance.now()+timeout
  let failure
  for(let turn=0;!stopped()&&performance.now()<until;turn++){
    const useNext=pinned||turn%2===0
    const url=useNext?next.wsUrl:home
    const dg=useNext?(next.datagram??null):homeDatagram
    try{
      if(link.url!==url||(link.datagramInfo?.url??null)!==(dg?.url??null))link.redirect(url,dg)
      return {value:await attempt(),moved:url!==home}
    }catch(error){
      failure=error
      if(error?.retryable!==true)break
    }
    await new Promise(resolve=>setTimeout(resolve,400))
  }
  if(!pinned&&!stopped()&&link.url!==home)link.redirect(home,homeDatagram)
  throw failure??Error('The host did not come back.')
}

export class WebSocketTransport{
  #key=''
  #url
  #socket=null
  #opening=null
  #nextId=1
  #pending=new Map()
  #pings=new Map()
  #closed=false
  #epoch=0
  // The datagram session next to this socket, when the host offers one.
  #datagram=null
  #wt=null
  #wtWriter=null
  #wtReady=false
  #wtStarting=false
  #wtNext=1
  #wtHeard=0
  #wtTimer=null
  #wtRetryAt=0
  #wtHello=null
  onpush=null
  onbinarypush=null
  onroster=null
  // Called when an open connection is lost, not when this side closes it.
  ondown=null
  counters={transport:'ws',requests:0,sent:0,received:0,pushes:0,binaryPushes:0,binaryBytes:0,rosterPushes:0,mediaBytes:0,rttMs:null,redirects:0,
    datagram:false,datagramUrl:null,datagramRebinds:0,datagramsSent:0,datagramsReceived:0,datagramPushes:0,datagramFallbacks:0,datagramRttMs:null}
  constructor(key=null,options={}){
    if(key!==null&&key!=='')this.authorize(key)
    this.#url=wsHref(options.url||defaultWsUrl())
    this.#datagram=datagramOf(options.datagram)
    this.counters.datagramUrl=this.#datagram?.url??null
  }
  get url(){return this.#url}
  get datagramInfo(){return this.#datagram}
  // Open the datagram session and bind it to this invitation. The host
  // binds only an invitation it has already accepted on the socket, so
  // this runs after the first reply. Any failure leaves the socket in use.
  async #startDatagrams(){
    if(typeof WebTransport!=='function'||this.#closed||!this.#datagram||!this.#key||this.#wtStarting||this.#wt||performance.now()<this.#wtRetryAt)return
    this.#wtStarting=true
    const epoch=this.#epoch
    let wt
    try{
      wt=new WebTransport(this.#datagram.url,{serverCertificateHashes:this.#datagram.hashes})
      await Promise.race([wt.ready,new Promise((_,fail)=>setTimeout(()=>fail(Error('timeout')),5000))])
      if(this.#closed||epoch!==this.#epoch)throw Error('moved')
      this.#wt=wt
      this.#wtWriter=wt.datagrams.writable.getWriter()
      this.#readDatagrams(wt)
      wt.closed.then(()=>this.#dropDatagrams(wt,false),()=>this.#dropDatagrams(wt,false))
      let bound=false
      for(let attempt=0;attempt<6&&!bound&&this.#wt===wt;attempt++){
        const answer=new Promise(resolve=>{this.#wtHello=resolve;setTimeout(()=>resolve(null),300)})
        this.#sendDatagram(JSON.stringify({type:'hello',invitation:this.#key}))
        bound=(await answer)===true
        if(!bound)await new Promise(resolve=>setTimeout(resolve,150))
      }
      if(!bound||this.#wt!==wt)throw Error('refused')
      this.#wtReady=true
      this.#wtHeard=performance.now()
      this.counters.datagram=true
      // A path that goes dead gives no error. Ping it, and leave it when
      // nothing has come back for a few seconds.
      this.#wtTimer=setInterval(()=>{
        if(performance.now()-this.#wtHeard>3500){this.#dropDatagrams(wt,true);return}
        this.#sendDatagram(JSON.stringify({type:'ping',t:Math.round(performance.now()*10)/10}))
      },1000)
    }catch{
      this.#dropDatagrams(wt,false)
    }finally{
      this.#wtStarting=false
    }
  }
  async #readDatagrams(wt){
    const inbox=new Reassembly()
    const decoder=new TextDecoder()
    try{
      const reader=wt.datagrams.readable.getReader()
      for(;;){
        const {value,done}=await reader.read()
        if(done||this.#wt!==wt)break
        const frame=inbox.accept(value)
        if(!frame)continue
        this.#wtHeard=performance.now()
        this.counters.datagramsReceived++
        if(networkPlayer.pe_net_binary(frame[0]??0,frame.length)){
          this.counters.received+=frame.byteLength
          this.counters.pushes++
          this.counters.datagramPushes++
          this.counters.binaryPushes++
          this.counters.binaryBytes+=frame.byteLength
          this.onbinarypush?.(frame)
          continue
        }
        const text=decoder.decode(frame)
        let head
        try{head=JSON.parse(text)}catch{continue}
        if(head.type==='hello'){this.#wtHello?.(head.ok===true);continue}
        if(head.type==='pong'){
          if(typeof head.t==='number')this.counters.datagramRttMs=Math.max(0,Math.round((performance.now()-head.t)*10)/10)
          continue
        }
        if(head.type==='push')this.counters.datagramPushes++
        if(head.type==='push'||head.type==='res')this.#onMessage(text)
      }
    }catch{}finally{inbox.free()}
  }
  #sendDatagram(text){
    const parts=this.#wtWriter&&splitFrame(this.#wtNext++>>>0,new TextEncoder().encode(text))
    if(!parts)return false
    for(const part of parts)this.#wtWriter.write(part).catch(()=>{})
    this.counters.datagramsSent++
    return true
  }
  // Leave the datagram path. With `tell` the host hears it on the socket
  // and stops sending tick deltas into a path that no longer delivers.
  #dropDatagrams(wt,tell){
    if(wt&&this.#wt&&this.#wt!==wt)return
    const had=this.#wt
    clearInterval(this.#wtTimer)
    this.#wtTimer=null
    this.#wtReady=false
    this.#wt=null
    this.#wtWriter=null
    this.counters.datagram=false
    this.#wtRetryAt=performance.now()+15000
    if(tell&&this.#socket?.readyState===WebSocket.OPEN){
      try{this.#socket.send(JSON.stringify({type:'datagrams',on:false,invitation:this.#key}))}catch{}
    }
    try{(had||wt)?.close()}catch{}
  }
  // Point this transport at another host. The invitation stays the same.
  // Requests in flight fail as retryable and the next request reconnects.
  // Optional standby datagram metadata lets browsers seamlessly rebind UDP
  // WebTransport datagrams to the promoted host instead of degrading to WS.
  redirect(url,datagram=null){
    if(this.#closed)throw Error('WebSocket transport closed')
    this.#url=wsHref(url)
    this.#epoch++
    this.counters.redirects++
    const nextDg=datagramOf(datagram)
    this.#dropDatagrams(null,false)
    this.#wtRetryAt=0
    this.#datagram=nextDg
    this.counters.datagramUrl=nextDg?.url??null
    if(nextDg)this.counters.datagramRebinds++
    const old=this.#socket
    this.#socket=null
    this.#opening=null
    this.#failPending('Host connection moved')
    if(old){try{old.close(1000)}catch{}}
  }
  authorize(key){
    if(typeof key!=='string'||!INVITATION_PATTERN.test(key))throw Error('Enter the private invitation from your host.')
    const changed=this.#key&&this.#key!==key
    this.#key=key
    // A renewed seat has a new invitation. Bind the session to it.
    if(changed&&this.#wtReady)this.#sendDatagram(JSON.stringify({type:'hello',invitation:key}))
  }
  #failPending(reason,retryable=true){
    const err=Object.assign(Error(reason),{retryable})
    for(const entry of this.#pending.values()){
      clearTimeout(entry.timer)
      clearTimeout(entry.fallback)
      entry.reject(err)
    }
    this.#pending.clear()
    for(const entry of this.#pings.values()){
      clearTimeout(entry.timer)
      entry.resolve(null)
    }
    this.#pings.clear()
  }
  #open(){
    if(this.#closed)return Promise.reject(Error('WebSocket transport closed'))
    if(this.#socket&&this.#socket.readyState===WebSocket.OPEN)return Promise.resolve(this.#socket)
    if(this.#opening)return this.#opening
    const epoch=this.#epoch
    const opening=new Promise((resolve,reject)=>{
      let settled=false
      const ws=new WebSocket(this.#url)
      ws.binaryType='arraybuffer'
      const timer=setTimeout(()=>{
        if(settled)return
        settled=true
        done()
        try{ws.close()}catch{}
        reject(Object.assign(Error('Timed out connecting to multiplayer host'),{retryable:true}))
      },10000)
      // A redirect starts a new attempt. An older one must not clear it.
      const done=()=>{if(this.#opening===opening)this.#opening=null}
      ws.addEventListener('open',()=>{
        if(settled)return
        settled=true
        clearTimeout(timer)
        done()
        if(epoch!==this.#epoch){
          try{ws.close()}catch{}
          reject(Object.assign(Error('Host connection moved'),{retryable:true}))
          return
        }
        this.#socket=ws
        resolve(ws)
      })
      ws.addEventListener('error',()=>{
        if(!settled){
          settled=true
          clearTimeout(timer)
          done()
          reject(Object.assign(Error('Could not connect to multiplayer host'),{retryable:true}))
        }
      })
      ws.addEventListener('close',()=>{
        const current=this.#socket===ws
        if(current)this.#socket=null
        if(!settled){
          settled=true
          clearTimeout(timer)
          done()
          reject(Object.assign(Error('Host connection closed'),{retryable:true}))
        }
        // A socket this transport already left owns no pending request.
        if(epoch!==this.#epoch)return
        this.#failPending('Host connection interrupted',!this.#closed)
        if(current&&!this.#closed)this.ondown?.()
      })
      ws.addEventListener('message',event=>{if(epoch===this.#epoch)this.#onMessage(event.data)})
    })
    this.#opening=opening
    return opening
  }
  #onMessage(data){
    if(data instanceof ArrayBuffer){
      this.counters.received+=data.byteLength
      if(networkPlayer.pe_net_binary(new Uint8Array(data)[0]??0,data.byteLength)){
        this.counters.pushes++
        this.counters.binaryPushes++
        this.counters.binaryBytes+=data.byteLength
        this.onbinarypush?.(new Uint8Array(data))
        return
      }
      if(data.byteLength<8)return
      const view=new DataView(data)
      const id=view.getUint32(0,false)
      const status=view.getUint16(4,false)
      const mimeLen=view.getUint16(6,false)
      if(data.byteLength<8+mimeLen)return
      const bytes=new Uint8Array(data,8+mimeLen)
      const pending=this.#pending.get(id)
      if(!pending)return
      this.#pending.delete(id)
      clearTimeout(pending.timer)
      if(status!==200){
        const err=status===503?Object.assign(Error('Host media queue busy'),{retryable:true}):Error('Presentation unavailable for this invitation')
        pending.reject(err)
      }else{
        this.counters.mediaBytes+=bytes.byteLength
        pending.resolve(new Uint8Array(bytes))
      }
      return
    }
    if(typeof data!=='string')return
    this.counters.received+=new TextEncoder().encode(data).length
    let frame
    try{frame=JSON.parse(data)}catch{return}
    if(frame.type==='push'&&frame.body){
      if(frame.body.kind==='roster'){
        this.counters.rosterPushes++
        this.onroster?.(frame.body)
        return
      }
      this.counters.pushes++
      this.onpush?.(frame.body)
      return
    }
    if(frame.type==='pong'){
      const p=this.#pings.get(frame.t)
      if(p){
        this.#pings.delete(frame.t)
        clearTimeout(p.timer)
        const rtt=Math.max(0,Math.round((performance.now()-p.start)*10)/10)
        this.counters.rttMs=rtt
        p.resolve(rtt)
      }
      return
    }
    if(frame.type==='res'){
      const pending=this.#pending.get(frame.id)
      if(!pending)return
      this.#pending.delete(frame.id)
      clearTimeout(pending.timer)
      clearTimeout(pending.fallback)
      if(frame.status>=200&&frame.status<300){
        if(this.#key&&this.#datagram&&!this.#wt)this.#startDatagrams()
        pending.resolve(frame.body)
      }else if(frame.status===503){
        pending.reject(Object.assign(Error('Host reply queue busy'),{retryable:true}))
      }else{
        const err=Error(frame.body?.message||'Peer disconnected or invitation expired')
        err.status=frame.status
        if(frame.body?.roster)err.roster=frame.body.roster
        pending.reject(err)
      }
    }
  }
  async exchange(message,opts={}){
    const ws=await this.#open()
    const id=this.#nextId++
    const inv=typeof opts?.invitation==='string'?opts.invitation:this.#key
    const wire=JSON.stringify({type:'req',id,invitation:inv,message})
    this.counters.requests++
    this.counters.sent+=new TextEncoder().encode(wire).length
    return new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>{
        this.#pending.delete(id)
        reject(Object.assign(Error('Host response timed out'),{retryable:true}))
      },10000)
      const entry={resolve,reject,timer}
      this.#pending.set(id,entry)
      const reliable=()=>{
        try{ws.send(wire)}catch(cause){
          clearTimeout(timer)
          this.#pending.delete(id)
          reject(Object.assign(Error('Host connection interrupted',{cause}),{retryable:true}))
        }
      }
      // Input goes out as a datagram first. It names its sequence number,
      // so the host answers a second copy with the receipt of the first.
      // With no receipt in a few round trips the same request goes out on
      // the socket, and whichever reply comes first settles it.
      if(this.#wtReady&&message?.op==='input'&&this.#sendDatagram(wire)){
        const rtt=this.counters.datagramRttMs??this.counters.rttMs??40
        entry.fallback=setTimeout(()=>{
          if(!this.#pending.has(id))return
          this.counters.datagramFallbacks++
          reliable()
        },Math.min(400,Math.max(80,rtt*3)))
      }else reliable()
    })
  }
  async #fetchBinary(path){
    const ws=await this.#open()
    const id=this.#nextId++
    const wire=JSON.stringify({type:'media',id,invitation:this.#key,path})
    this.counters.sent+=new TextEncoder().encode(wire).length
    return new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>{
        this.#pending.delete(id)
        reject(Object.assign(Error('Media fetch timed out'),{retryable:true}))
      },25000)
      this.#pending.set(id,{resolve,reject,timer})
      try{ws.send(wire)}catch(cause){
        clearTimeout(timer)
        this.#pending.delete(id)
        reject(Object.assign(Error('Media fetch interrupted',{cause}),{retryable:true}))
      }
    })
  }
  async media(name){
    if(!MEDIA_PATTERN.test(name))throw Error('Unknown renderer asset')
    return this.#fetchBinary('media/'+name)
  }
  async asset(name,text=false){
    if(!ASSET_PATTERN.test(name))throw Error('Unknown sealed simulation file '+name)
    const bytes=await this.#fetchBinary(name)
    return text?new TextDecoder().decode(bytes):bytes
  }
  async ping(){
    if(this.#closed)return null
    let ws
    try{ws=await this.#open()}catch{return null}
    const token=this.#nextId++
    const start=performance.now()
    const wire=JSON.stringify({type:'ping',t:token})
    return new Promise(resolve=>{
      const timer=setTimeout(()=>{this.#pings.delete(token);resolve(null)},5000)
      this.#pings.set(token,{start,resolve,timer})
      try{ws.send(wire)}catch{clearTimeout(timer);this.#pings.delete(token);resolve(null)}
    })
  }
  close(){
    this.#closed=true
    this.onpush=null
    this.onbinarypush=null
    this.onroster=null
    this.ondown=null
    this.#datagram=null
    this.counters.datagramUrl=null
    this.#dropDatagrams(null,false)
    this.#failPending('WebSocket transport closed',false)
    if(this.#socket){
      try{this.#socket.close(1000)}catch{}
      this.#socket=null
    }
  }
}

export class LobbyClient{
  #transport
  #code
  #closed=false
  onroster=null
  static async open(code,options={}){
    const clean=typeof code==='string'?code.trim():''
    if(!clean)throw Error('Enter the room join code from your host.')
    const link=options?.transport==='ws'||options?.wsUrl
      ?new WebSocketTransport(null,{url:options.wsUrl,datagram:options.datagram})
      :new ReliableTransport(null)
    const lobby=new LobbyClient()
    lobby.#transport=link
    lobby.#code=clean
    try{
      const info=await link.exchange({op:'lobby_info',code:clean})
      lobby.#applyInfo(info)
      if('onroster' in link){
        link.onroster=msg=>{
          if(lobby.#closed)return
          lobby.#applyInfo(msg)
          lobby.onroster?.(msg)
        }
      }
      if('onpush' in link){
        // The host handed the room to its standby and is about to close.
        link.onpush=msg=>{
          const next=msg?.kind==='migrate'&&msg.network===lobby.network?successorOf(msg.successor):null
          if(lobby.#closed||!next)return
          lobby.successor=next
          lobby.#ask({op:'lobby_info',code:clean},true).then(info=>{
            if(lobby.#closed)return
            lobby.#applyInfo(info)
            lobby.onroster?.(info)
          }).catch(()=>{})
        }
      }
      return lobby
    }catch(error){
      link.close?.()
      throw error
    }
  }
  #applyInfo(info){
    if(info.network)this.network=info.network
    if(info.handshake)this.handshake=info.handshake
    if(info.clock!==undefined)this.clock=info.clock
    if(typeof info.tick==='number')this.tick=info.tick
    if(typeof info.ended==='boolean')this.ended=info.ended
    if(info.roster){
      this.roster=info.roster
      if('successor' in info.roster)this.successor=successorOf(info.roster.successor)
    }
  }
  // A request that cannot reach the host goes to the standby the roster
  // named, once that standby has taken the room over.
  async #ask(payload,pinned=false){
    const link=this.#transport
    const send=()=>link.exchange(structuredClone(payload))
    const next=this.successor
    const able=next&&typeof link.redirect==='function'
    if(!pinned){
      try{return await send()}
      catch(error){if(!able||this.#closed||error?.retryable!==true)throw error}
    }else if(!able)return send()
    const {value,moved}=await reach(link,next,pinned,MIGRATION_TIMEOUT_MS,send,()=>this.#closed||this.#transport!==link)
    if(moved){
      this.successor=null
      this.migrations++
    }
    return value
  }
  successor=null
  migrations=0
  get code(){return this.#code}
  get pushEnabled(){return Boolean(this.#transport&&'onroster' in this.#transport)}
  get traffic(){return this.#transport?.counters?{...this.#transport.counters}:null}
  async refresh(){
    if(this.#closed||!this.#transport)throw Error('Lobby closed')
    const info=await this.#ask({op:'lobby_info',code:this.#code})
    this.#applyInfo(info)
    return this.roster
  }
  async claim({seat,name,handshake}={}){
    if(this.#closed||!this.#transport)throw Error('Lobby closed')
    const payload={op:'lobby_claim',code:this.#code,handshake:handshake??this.handshake}
    if(seat!==undefined&&seat!==null)payload.seat=seat
    if(name)payload.name=name
    try{
      const res=await this.#ask(payload)
      this.#applyInfo(res)
      this.#transport.authorize(res.invitation)
      const transport=this.detachTransport()
      return {...res,transport}
    }catch(error){
      if(error?.roster)this.roster=error.roster
      throw error
    }
  }
  async spectate({name,handshake}={}){
    if(this.#closed||!this.#transport)throw Error('Lobby closed')
    const payload={op:'lobby_spectate',code:this.#code,handshake:handshake??this.handshake}
    if(name)payload.name=name
    try{
      const res=await this.#ask(payload)
      this.#applyInfo(res)
      this.#transport.authorize(res.invitation)
      const transport=this.detachTransport()
      return {...res,transport}
    }catch(error){
      if(error?.roster)this.roster=error.roster
      throw error
    }
  }
  detachTransport(){
    const link=this.#transport
    if(link&&'onroster' in link)link.onroster=null
    if(link&&'onpush' in link)link.onpush=null
    this.#transport=null
    this.#closed=true
    return link
  }
  close(){
    if(this.#closed)return
    this.#closed=true
    this.onroster=null
    this.#transport?.close?.()
    this.#transport=null
  }
}

async function compilePlayer(link){
  if(link)return WebAssembly.compile(await link.asset('player_bg.wasm'))
  const reply=await fetch(new URL('player_bg.wasm',import.meta.url),{mode:'same-origin',redirect:'error',signal:AbortSignal.timeout(30000)})
  if(!reply.ok)throw Error('Missing sealed simulation file player_bg.wasm')
  return reply.headers.get('Content-Type')==='application/wasm'?WebAssembly.compileStreaming(reply):WebAssembly.compile(await reply.arrayBuffer())
}
async function load(name,text=false){
  const result=await fetch(new URL(name,import.meta.url),{mode:'same-origin',redirect:'error',signal:AbortSignal.timeout(20000)})
  if(!result.ok)throw Error('Missing sealed simulation file '+name)
  return text?result.text():new Uint8Array(await result.arrayBuffer())
}
const interpolate=(a,b,t)=>a.map((v,i)=>v+(b[i]-v)*t)
function rotate(a,b,t){
  const sign=a.reduce((n,x,i)=>n+x*b[i],0)<0?-1:1
  const q=interpolate(a,b.map(x=>x*sign),t)
  const length=Math.hypot(...q)||1
  return q.map(x=>x/length)
}

export class NetworkPeer{
  #transport
  #outgoing=Promise.resolve()
  #closed=false
  #lastRequested=0
  #retries=0
  #revision=0
  #disconnected=false
  #resumeAttempt=null
  #verified
  #eventCount=0
  #work={commits:0,forwardTicks:0,restoreTicks:0,restores:0,baselines:0,branches:0,rewindTicks:0,correctionTicks:0,branchFallbacks:0}
  #forecast=new Map()
  #pending=[]
  #seen=new Set()
  #controllers
  #scene
  #view
  #previous={}
  #actors={}
  #wanted=new WeakMap()
  #recovered=new Map()
  #migrating=false
  #rebase=false
  #binaryDelta=false
  #binaryState={names:new Map(),baselines:new Map()}
  #projectedTick=0
  #projectedDigest=''
  #projectedEntities=new Map()
  #projectedState=null
  #projectedEnded=false
  #predictor=null
  #localSeq=1
  #handoffInFlight=false
  #appliedHotpatches=[]
  #pendingHotpatches=[]
  #hotpatchRejected=0
  #hotpatchRejections=[]
  #hotpatchRollbacks=0
  #activeTuning={}
  #activeTables={}
  mode='lockstep'
  // The room's standby host, if it has one, and how often this peer moved.
  successor=null
  migrations=0
  lostInputs=0
  onmigrate=null
  migrationTimeout=MIGRATION_TIMEOUT_MS
  // Spatial shard handoff state & telemetry.
  shard=null
  handoffs=0
  onhandoff=null
  // Live room hot-patching callbacks.
  onhotpatch=null
  onhotpatchreject=null
  static async connect(invitation,handshake,options={}){
    const link=typeof invitation==='string'
      ?(options?.transport==='ws'||options?.wsUrl?new WebSocketTransport(invitation,{url:options.wsUrl,datagram:options.datagram}):new ReliableTransport(invitation))
      :invitation
    // Resolve the lightweight handshake before loading the player binary.
    const peer=new NetworkPeer()
    peer.#transport=link
    peer.onupdate=null
    if(Number.isFinite(options?.migrationTimeoutMs)&&options.migrationTimeoutMs>0)
      peer.migrationTimeout=Math.min(options.migrationTimeoutMs,600000)
    const wantBinary=options?.binaryDelta===true||handshake?.mode==='projected'
    const initial=await peer.#exchange({op:'sync',handshake,...(wantBinary?{binaryDelta:true}:{})})
    const fetchAsset=async(name,text=false)=>{
      if(name==='world.json'&&options?.world!==undefined)return typeof options.world==='string'?options.world:JSON.stringify(options.world)
      if((name==='orders.venom'||name==='orders.psbc')&&options?.code!==undefined)return options.code
      if(options?.remoteAssets&&typeof link.asset==='function')return link.asset(name,text)
      try{return await load(name,text)}
      catch(e){
        if(typeof link.asset==='function')return link.asset(name,text)
        throw e
      }
    }
    const fetchCode=async()=>{
      try{return await fetchAsset('orders.venom')}
      catch{return await fetchAsset('orders.psbc')}
    }
    // A sealed pe.Frame game needs an independent guest handle in both the
    // verified replica and the predicted branch. Immutable code can be shared.
    const guestName=options?.manifest?.gameWasm??initial.gameWasm
    if(guestName!=null&&guestName!=='scripts/game.wasm')throw Error('Unsupported sealed game module')
    const assetEntry=guestName?options?.manifest?.files?.[guestName]:null
    if(guestName&&options?.manifest&&!assetEntry)throw Error('Game module is absent from the sealed manifest')
    const [world,code,guest]=await Promise.all([
      fetchAsset('world.json',true), fetchCode(),
      options?.gameWasm??(guestName?fetchAsset(guestName):null)
    ])
    if(guest&&assetEntry){
      if(guest.byteLength!==assetEntry.bytes)throw Error('Game module length does not match the sealed manifest')
      const digest=sha256Hex(guest)
      if(digest!==assetEntry.sha256)throw Error('Game module digest does not match the sealed manifest')
    }
    const scene=JSON.parse(world)
    // The finished path tiles of a streamed world. Without them it bakes its own, which only
    // takes longer, so a build that has none is as good.
    const tiles=scene.game?.play?.levels?.cells?.stream?.budget?.navigationCacheKib>0
      ?fetchAsset('navigation.tiles').catch(()=>null):null
    const bindings=await loadPlayerBindings(options?.player??null)
    const init=bindings.default
    const Game=bindings.Game
    // Compile the player once. The sound bank's audio worklet runs the same
    // module, so graph sounds play in 3D as in single-player.
    if(!options?.player){
      await prepareNetwork()
      peer.module=playerModule
    }else if(typeof init==='function'){
      await init()
    }
    if(initial.protocol!=='engine-local-v1'||initial.handshake.tickRate!==60)throw Error('Unsupported peer protocol')
    const isProjected=initial.mode==='projected'||initial.handshake?.mode==='projected'
    peer.mode=isProjected?'projected':'lockstep'
    peer.#binaryDelta=options?.binaryDelta!==undefined?Boolean(options.binaryDelta):isProjected
    const walk=await tiles
    if(guest&&typeof bindings.instantiateGameWasm!=='function')throw Error('This player cannot load the game module')
    const compiled=guest?await bindings.instantiateGameWasm(guest):null
    const open=()=>{
      const g=walk?Game.with_navigation(world,code,walk):new Game(world,code)
      try{if(compiled)g.attachGameWasm(compiled)}
      catch(e){g.free();throw e}
      return g
    }
    peer.#verified=open()
    try{peer.game=open()}catch(e){peer.#verified.free();throw e}
    peer.#scene=scene
    peer.#controllers=Boolean(peer.#scene.game?.play)
    peer.handshake=initial.handshake
    peer.role=initial.role||(initial.seat==null?'spectator':'player')
    peer.spectator=peer.role==='spectator'
    peer.client=initial.client
    peer.name=initial.name||initial.client
    peer.seat=initial.seat??null
    peer.slot=initial.slot
    peer.generation=initial.generation
    peer.network=initial.network
    peer.sequence=initial.next
    peer.#localSeq=initial.next??1
    peer.maxPrediction=initial.maxPrediction
    peer.shard=initial.shard??null
    if(isProjected&&!peer.spectator){
      peer.#predictor=new ProjectedPredictor({
        game:peer.game,
        ...(options?.prediction||{}),
        entityId:options?.prediction?.entityId??peer.slot?.entities?.[0]??null
      })
    }
    peer.roster=null
    peer.ready=false
    peer.onroster=null
    peer.corrections=[]
    peer.events=[]
    peer.eventGap=0
    try{peer.#apply(initial)}catch(e){peer.close();throw e}
    peer.#previous={...peer.#actors}
    if(typeof link==='object'&&link&&'onpush' in link){
      link.onpush=snapshot=>peer.#onPush(snapshot)
    }
    if(typeof link==='object'&&link&&'onbinarypush' in link){
      link.onbinarypush=bytes=>peer.#onBinaryPush(bytes)
    }
    if(typeof link==='object'&&link&&'onroster' in link){
      link.onroster=msg=>{
        if(peer.#closed)return
        if(msg.clock!==undefined)peer.clock=msg.clock
        if(typeof msg.tick==='number')peer.serverTick=Math.max(peer.serverTick??0,msg.tick)
        if(msg.roster)peer.#updateRoster(msg.roster)
        peer.onupdate?.(msg)
      }
    }
    if(typeof link==='object'&&link&&'ondown' in link){
      // Without requests in flight nothing else would notice a dead host.
      link.ondown=()=>{
        if(peer.#closed||peer.#disconnected||peer.#migrating||!peer.successor)return
        peer.sync().then(update=>peer.onupdate?.(update)).catch(()=>{})
      }
    }
    if(peer.#binaryDelta&&!wantBinary){
      // Notify host to push compact 0xB1 binary deltas on subsequent ticks.
      await peer.#exchange(peer.#cursor()).then(u=>peer.#apply(u)).catch(()=>{})
    }
    return peer
  }
  #updateRoster(roster){
    if(!roster)return
    this.roster=roster
    if('successor' in roster)this.successor=successorOf(roster.successor)
    if(!this.spectator&&Array.isArray(roster.seats)){
      const mine=roster.seats.find(s=>s.client===this.client)
      if(mine)this.ready=Boolean(mine.ready)
    }else{
      this.ready=false
    }
    this.onroster?.(roster)
  }
  get pushEnabled(){return Boolean(this.#transport&&'onpush' in this.#transport)}
  ping(){return typeof this.#transport?.ping==='function'?this.#transport.ping():Promise.resolve(null)}
  #onBinaryPush(bytes){
    if(this.#closed||this.#disconnected)return
    let decoded
    try{decoded=decodeBinaryDelta(bytes,this.#binaryState)}catch{return}
    if(decoded.projected){
      this.#onPush({...decoded,client:this.client,network:this.network,status:this.status,ownership:this.ownership})
      return
    }
    const changed={}
    for(const ent of decoded.entities||[])changed[ent.id]={at:ent.at,rotation:ent.rotation}
    this.#onPush({
      client:this.client,seat:decoded.seat,generation:decoded.generation,network:this.network,
      from:decoded.from,to:decoded.to,serverTick:decoded.serverTick,ack:decoded.ack,next:decoded.next,
      digest:decoded.digest,commits:decoded.commits||[],changed,removed:decoded.removed||[],
      clock:decoded.clock??this.clock,status:this.status,ownership:this.ownership
    })
  }
  #onPush(snapshot){
    if(this.#closed)return
    if(snapshot?.kind==='migrate'){
      // This host gave the room to its standby and is closing.
      const next=snapshot.network===this.network?successorOf(snapshot.successor):null
      if(!next||typeof this.#transport.redirect!=='function')return
      this.successor=next
      this.#queue(()=>this.#recover(null,null,true)).then(()=>this.onupdate?.(snapshot)).catch(()=>{})
      return
    }
    if(snapshot?.kind==='handoff'){
      const target=handoffTargetOf(snapshot)
      if(!target||this.#handoffInFlight||typeof this.#transport.redirect!=='function')return
      this.#queue(()=>this.#performHandoff(target)).then(report=>{
        if(report)this.onupdate?.({...snapshot,handoffReport:report})
      }).catch(()=>{})
      return
    }
    if(snapshot?.kind==='hotpatch'){
      this.#handleHotPatch(snapshot,true)
      this.onupdate?.(snapshot)
      return
    }
    if(snapshot?.kind==='hotpatch_rollback'){
      this.#handleHotPatchRollback(snapshot)
      this.onupdate?.(snapshot)
      return
    }
    if(this.#disconnected)return
    this.#queue(async()=>{
      if(this.#closed||this.#disconnected)return
      if((snapshot.client!=null&&snapshot.client!==this.client)||(snapshot.seat??null)!==this.seat||
         snapshot.generation!==this.generation||(snapshot.network!=null&&snapshot.network!==this.network))return
      if(this.mode==='projected'||snapshot.mode==='projected'||snapshot.projected){
        if(!snapshot.baseline&&snapshot.to<this.tick)return
        if(!snapshot.baseline&&snapshot.to===this.tick){
          this.serverTick=Math.max(this.serverTick??0,snapshot.serverTick??this.serverTick??0)
          if(snapshot.clock!==undefined)this.clock=snapshot.clock
          if(snapshot.status!==undefined)this.status=snapshot.status
          this.onupdate?.(snapshot)
          return
        }
        this.#apply(snapshot)
        this.onupdate?.(snapshot)
        return
      }
      if(!snapshot.recording&&snapshot.to<=this.tick){
        this.serverTick=Math.max(this.serverTick,snapshot.serverTick??this.serverTick)
        this.clock=snapshot.clock??this.clock
        this.status=snapshot.status??this.status
        this.onupdate?.(snapshot)
        return
      }
      if(!snapshot.recording&&snapshot.from>this.tick){
        // Dropped push under backpressure: fall back cleanly to an ordered sync.
        const fresh=await this.#exchange(this.#cursor())
        if(!this.#closed&&!this.#disconnected){
          this.#apply(fresh)
          this.onupdate?.(fresh)
        }
        return
      }
      this.#apply(snapshot)
      this.onupdate?.(snapshot)
    }).catch(()=>{})
  }
  get retries(){return this.#retries}
  get disconnected(){return this.#disconnected}
  get confirmedEnded(){return this.mode==='projected'?this.#projectedEnded:this.#verified.ended()}
  get confirmedHUD(){
    const base=JSON.parse(this.#verified.hud())
    if(this.mode!=='projected')return base
    if(!this.#projectedState)return base
    const projPlay=this.#projectedState.play&&typeof this.#projectedState.play==='object'?this.#projectedState.play:this.#projectedState
    return {...base,play:{...(base.play||{}),...projPlay,camera:this.#projectedState.camera??projPlay.camera??base.play?.camera}}
  }
  get projectedState(){return this.#projectedState}
  get projectedEntities(){return Array.from(this.#projectedEntities.values())}
  get prediction(){
    return this.#predictor
      ?this.#predictor.telemetry
      :{pendingInputs:0,lastAckSeq:this.ack??0,reconciliations:0,mispredictions:0,maxErrorM:0,smoothingOffsetM:0}
  }
  get hotpatches(){
    return {
      applied:structuredClone(this.#appliedHotpatches),
      pending:structuredClone(this.#pendingHotpatches),
      rejected:this.#hotpatchRejected,
      rejections:structuredClone(this.#hotpatchRejections),
      rollbacks:this.#hotpatchRollbacks,
      activeTuning:structuredClone(this.#activeTuning),
      activeTables:structuredClone(this.#activeTables)
    }
  }
  #mergeHotPatchState(patch){
    if(patch.tuning&&typeof patch.tuning==='object'){
      Object.assign(this.#activeTuning,structuredClone(patch.tuning))
    }
    if(patch.tables&&typeof patch.tables==='object'){
      for(const [k,v] of Object.entries(patch.tables)){
        if(v&&typeof v==='object'&&!Array.isArray(v)&&this.#activeTables[k]&&typeof this.#activeTables[k]==='object'){
          this.#activeTables[k]={...this.#activeTables[k],...structuredClone(v)}
        }else{
          this.#activeTables[k]=structuredClone(v)
        }
      }
    }
  }
  #handleHotPatch(patch,reportAck=false){
    const check=verifyHotPatchDigest(patch)
    if(!check.ok){
      this.#hotpatchRejected++
      const rejection={patchId:patch?.patchId??'',version:patch?.version??0,digest:check.actual,expected:check.expected,reason:check.reason,tick:this.tick}
      this.#hotpatchRejections.push(rejection)
      if(reportAck&&typeof this.#transport?.exchange==='function'){
        this.#transport.exchange({op:'hotpatch_ack',patchId:rejection.patchId,version:rejection.version,digest:rejection.digest,ok:false,reason:rejection.reason}).catch(()=>{})
      }
      this.onhotpatchreject?.(rejection)
      return false
    }
    const alreadyApplied=this.#appliedHotpatches.some(p=>p.patchId===patch.patchId&&p.version===patch.version)
    if(alreadyApplied)return true
    const clean={
      patchId:patch.patchId,version:patch.version,applyTick:patch.applyTick,digest:patch.digest,
      status:patch.status||'scheduled',hasScript:Boolean(patch.hasScript),scriptSha256:patch.scriptSha256??null,
      tuning:structuredClone(patch.tuning||{}),tables:structuredClone(patch.tables||{}),
      ...(patch.description?{description:patch.description}:{})
    }
    if(clean.status==='applied'||this.tick>=clean.applyTick){
      clean.status='applied'
      this.#pendingHotpatches=this.#pendingHotpatches.filter(p=>p.patchId!==clean.patchId)
      this.#appliedHotpatches.push(clean)
      this.#mergeHotPatchState(clean)
    }else if(!this.#pendingHotpatches.some(p=>p.patchId===clean.patchId)){
      this.#pendingHotpatches.push(clean)
      this.#pendingHotpatches.sort((a,b)=>a.applyTick-b.applyTick||a.version-b.version)
    }
    if(reportAck&&typeof this.#transport?.exchange==='function'){
      this.#transport.exchange({op:'hotpatch_ack',patchId:clean.patchId,version:clean.version,digest:clean.digest,ok:true}).catch(()=>{})
    }
    this.onhotpatch?.(clean)
    return true
  }
  #handleHotPatchRollback(msg){
    const id=msg?.patchId
    if(!id)return
    const before=this.#pendingHotpatches.length
    this.#pendingHotpatches=this.#pendingHotpatches.filter(p=>p.patchId!==id)
    if(this.#pendingHotpatches.length<before||msg.kind==='hotpatch_rollback'){
      this.#hotpatchRollbacks++
      this.onhotpatch?.({...msg,status:'rolled_back'})
    }
  }
  #activateDueHotPatches(currentTick){
    if(!this.#pendingHotpatches.length)return
    const remain=[]
    for(const p of this.#pendingHotpatches){
      if(currentTick>=p.applyTick){
        p.status='applied'
        this.#appliedHotpatches.push(p)
        this.#mergeHotPatchState(p)
        this.onhotpatch?.(p)
      }else{
        remain.push(p)
      }
    }
    this.#pendingHotpatches=remain
  }
  // Seamless cross-shard transition driven by an authoritative `{kind: "handoff", ...}` push.
  async #performHandoff(target){
    if(this.#closed||this.#handoffInFlight)return null
    this.#handoffInFlight=true
    const link=this.#transport
    try{
      // Snapshot unacknowledged local inputs from `target.nextSeq` BEFORE rebinding.
      const unacked=this.#pending.filter(p=>p.sequence!=null&&p.sequence>=target.nextSeq)
      const predictorUnacked=this.#predictor?this.#predictor.pendingFrom(target.nextSeq):[]
      const attempt=typeof crypto?.randomUUID==='function'?crypto.randomUUID():`ho-${Date.now()}-${this.handoffs+1}`
      // Rebind WebSocket + WebTransport datagrams (if advertised) to destination shard.
      link.redirect(target.wsUrl,target.datagram??null)
      const acceptReq={op:'handoff_accept',handoffToken:target.handoffToken,handshake:this.handshake,attempt}
      const accepted=await link.exchange(acceptReq,{invitation:'handoff'})
      if(this.#closed)throw Error('Network peer closed')
      if(!accepted?.accepted||!accepted?.invitation)throw Error('Destination shard rejected handoff')
      if(typeof link.authorize==='function')link.authorize(accepted.invitation)
      if(accepted.network)this.network=accepted.network
      if(accepted.seat!==undefined)this.seat=accepted.seat
      if(accepted.generation!==undefined)this.generation=accepted.generation
      this.shard=accepted.shard??target.shard
      releaseReplica(this.#binaryState)
      this.#binaryState={names:new Map(),baselines:new Map()}
      this.#lastRequested=0
      const baseSeq=Math.max(accepted.nextSeq??target.nextSeq,target.nextSeq)
      this.sequence=baseSeq
      this.#localSeq=Math.max(this.#localSeq,baseSeq)
      if(Number.isSafeInteger(accepted.ackSeq))this.ack=Math.max(this.ack??0,accepted.ackSeq)
      // Fetch baseline on destination shard while preserving local visual smoothness.
      const baseline=await link.exchange({op:'sync',handshake:this.handshake,...(this.#binaryDelta?{binaryDelta:true}:{})})
      if(this.#closed)throw Error('Network peer closed')
      this.#apply(baseline,{preserveVisualSmoothness:true})
      // Replay unacknowledged local inputs >= target.nextSeq onto destination shard!
      let replayed=0
      const toReplay=unacked.length
        ?unacked.map(p=>({seq:p.sequence,input:p.input,command:p.command,condition:p.condition}))
        :predictorUnacked.map(e=>({seq:e.seq,input:e.input}))
      for(const item of toReplay){
        const seq=this.sequence
        const req={op:'input',sequence:seq,
          ...(item.condition!==undefined?{condition:structuredClone(item.condition)}:{}),
          ...(this.#controllers||this.mode==='projected'?{input:structuredClone(item.input??{})}:{command:structuredClone(item.command)})}
        try{
          const rec=await link.exchange(req)
          this.sequence=Math.max(this.sequence,(rec?.sequence??seq)+1)
          this.#localSeq=Math.max(this.#localSeq,this.sequence)
          if(Number.isSafeInteger(rec?.requestedTick))this.#lastRequested=Math.max(this.#lastRequested,rec.requestedTick)
          replayed++
        }catch{
          this.lostInputs++
        }
      }
      this.handoffs++
      const report={
        shard:this.shard,sourceShard:target.sourceShard,wsUrl:target.wsUrl,
        handoffTick:target.handoffTick,nextSeq:target.nextSeq,replayed,
        datagramRebound:Boolean(target.datagram)
      }
      this.onhandoff?.(report)
      return report
    }finally{
      this.#handoffInFlight=false
    }
  }
  get controller(){return this.#controllers}
  get description(){
    const cameras={}
    const visible=this.#scene.game.play?.levels?new Set(JSON.parse(this.game.levelHeader()).ids):null
    for(const {id,components} of this.#scene.scene.entities){
      if(components.Camera&&(!visible||visible.has(id)))cameras[id]={eye:components.Transform.translation,target:components.Camera.target,fov:components.Camera.fov}
    }
    const {name,description,id,play}=this.#scene.game
    return structuredClone({name,description,id,cameras,controls:play?.controls,audio:play?.audio})
  }
  // The server saves the receipt for each (client, generation, sequence).
  // Reissue the original message once if a transport loses its response.
  // Keep the queue blocked until this specific input is acknowledged.
  async #exchange(message){
    const frozen=structuredClone(message)
    try{
      return await this.#transport.exchange(structuredClone(frozen))
    }catch(error){
      if(this.#closed||error?.retryable!==true)throw error
      this.#retries++
      if(!this.#movable)return this.#transport.exchange(frozen)
      try{
        return await this.#transport.exchange(structuredClone(frozen))
      }catch(again){
        if(this.#closed||again?.retryable!==true)throw again
        return this.#recover(message,frozen,false)
      }
    }
  }
  // The confirmed tick and its digest. A host that committed that tick
  // differently, or has not reached it, answers with a baseline.
  #cursor(){return {op:'sync',after:this.tick,digest:this.digest,handshake:this.handshake,...(this.#binaryDelta?{binaryDelta:true}:{})}}
  get #movable(){
    return !this.#migrating&&Boolean(this.successor)&&typeof this.#transport.redirect==='function'
  }
  // Host migration. Runs inside the queue, in place of the request that
  // could not reach the host, and returns that request's reply. It ends on
  // whichever of the two hosts answers as the authority, which is the
  // original host when only the connection failed.
  async #recover(message,frozen,pinned){
    const link=this.#transport
    const next=this.successor
    this.#migrating=true
    try{
      // A reserved seat cannot sync. Its own request is the probe.
      const probe=this.#disconnected&&frozen
        ?()=>link.exchange(structuredClone(frozen))
        :()=>link.exchange(this.#cursor())
      const {value,moved}=await reach(link,next,pinned,this.migrationTimeout,probe,()=>this.#closed)
      if(this.#closed)throw Error('Network peer closed')
      if(moved){
        this.successor=null
        this.migrations++
      }
      if(this.#disconnected){
        if(moved)this.onmigrate?.({host:link.url,tick:this.tick,rewound:false,resent:0,lost:0})
        return frozen?value:undefined
      }
      const report=await this.#resume(value)
      if(moved)this.onmigrate?.({host:link.url,...report})
      if(!frozen)return undefined
      if(frozen.op==='sync')return link.exchange(this.#cursor())
      if(frozen.op!=='input')return link.exchange(frozen)
      const outcome=this.#recovered.get(message)
      this.#recovered.delete(message)
      if(outcome?.error)throw outcome.error
      // With no receipt of its own the authority already holds this input:
      // the previous host journaled it and died before answering.
      return {...(outcome?.accepted??{sequence:message.sequence,requestedTick:this.#lastRequested,tick:this.serverTick}),recovered:true}
    }finally{
      this.#migrating=false
    }
  }
  // Adopt the authority's view, then give it again every input the previous
  // host accepted but never passed on. Sequence numbers continue from the
  // authority's own count, so nothing is applied twice.
  async #resume(packet){
    const from=this.tick
    const lost=this.#pending.filter(p=>p.sequence!=null&&p.sequence>=packet.next)
    this.#lastRequested=0
    this.#recovered.clear()
    this.#adopt(packet)
    let resent=0,dropped=0
    for(const proposal of lost){
      proposal.sequence=this.sequence
      const again={op:'input',sequence:proposal.sequence,condition:structuredClone(proposal.condition),tick:this.#wanted.get(proposal),
        ...(this.#controllers?{input:structuredClone(proposal.input)}:{command:structuredClone(proposal.command)})}
      try{
        let accepted
        try{accepted=await this.#transport.exchange(structuredClone(again))}
        catch(error){
          if(error?.retryable!==true)throw error
          accepted=await this.#transport.exchange(again)
        }
        if(accepted.sequence!==proposal.sequence||!Number.isSafeInteger(accepted.requestedTick))throw Error('Invalid proposal receipt')
        proposal.tick=accepted.requestedTick
        this.sequence=proposal.sequence+1
        this.#lastRequested=Math.max(this.#lastRequested,proposal.tick)
        this.#recovered.set(proposal,{accepted})
        resent++
      }catch(error){
        if(error?.retryable===true)throw error
        // The new authority refused it, for example a tick it has passed.
        this.#pending=this.#pending.filter(p=>p!==proposal)
        this.#recovered.set(proposal,{error})
        this.lostInputs++
        dropped++
      }
    }
    if(lost.length){
      const head=this.game.tick()
      this.#restore()
      this.predict(head)
    }
    return {tick:this.tick,from,rewound:packet.rewound===true,resent,lost:dropped}
  }
  get revision(){return this.#revision}
  get closed(){return this.#closed}
  // Independent fetch requests need not complete in submission order.
  // Assign the sequence and snapshot cursor only after earlier calls finish.
  #queue(task){
    const reply=this.#outgoing.then(()=>{
      if(this.#closed)throw Error('Network peer closed')
      return task()
    })
    this.#outgoing=reply.catch(()=>{})
    return reply
  }
  async attach(canvas,options={}){
    if(this.#closed)throw Error('Network peer closed')
    if(this.#view&&!this.#view.closed)throw Error('Close the previous view before attaching a new canvas')
    if(typeof this.#transport.media!=='function')throw Error('This transport does not offer rendering assets')
    const {NetworkView}=await import('./network-render.mjs')
    this.#view=await NetworkView.create(this,canvas,name=>this.#transport.media(name),this.#scene,options)
    return this.#view
  }
  get tick(){return this.mode==='projected'?this.#projectedTick:this.#verified.tick()}
  get digest(){return this.mode==='projected'?this.#projectedDigest:this.#verified.digest()}
  recordingText(){return this.#verified.save()}
  recording(){return JSON.parse(this.recordingText())}
  get pending(){return this.#pending.length}
  get replicated(){return Object.keys(this.#actors)}
  get reconciliation(){return {...this.#work}}
  get traffic(){return this.#transport.counters?{...this.#transport.counters}:null}
  // The source game is read only to the renderer. Reconciliation reuses
  // the same object so a renderer never holds a discarded WASM handle.
  // Branch at the last confirmed tick using the local replay checkpoints.
  // For a scripted game the held controls are a no-op: after a seek, they
  // discard future commands without appending an input or firing UI events.
  // Confirm the horizon and every digest before showing the repaired world.
  #branch(from,digest,commits){
    const head=this.game.tick()
    if(from>head||!this.#controllers)return false
    if(head!==from&&this.game.seek(from)!==from)return false
    if(this.game.digest()!==digest||this.game.ended())return false
    if(this.game.horizon()>from){
      const held=JSON.parse(this.game.ledger()).play.controls
      const controls=Object.fromEntries(Object.entries(held).map(([name,value])=>[name,value/1000]))
      if(this.game.controls(JSON.stringify(controls))!==from||this.game.horizon()!==from)return false
    }
    for(const commit of commits){
      for(const cmd of commit.commands)this.game.command(typeof cmd==='string'?cmd:JSON.stringify(cmd))
      if(this.game.advance(1)!==commit.tick||this.game.digest()!==commit.digest)return false
    }
    if(this.game.tick()!==this.tick||this.game.digest()!==this.digest)return false
    this.#work.branches++
    this.#work.rewindTicks+=head-from
    this.#work.correctionTicks+=commits.length
    return true
  }
  #restore(update,digest){
    if(this.mode==='projected'){
      this.#forecast.clear()
      this.#revision++
      return
    }
    let corrected=false
    if(this.#controllers&&!update?.recording){
      try{
        corrected=this.#branch(update?.from??this.tick,digest??this.digest,update?.commits??[])
      }catch{
        // Older player builds can have different branching semantics.
        // Fall back to the completely verified recording in that case.
      }
      if(!corrected)this.#work.branchFallbacks++
    }
    if(!corrected){
      this.game.restore(this.#verified.save())
      this.#work.restores++
      this.#work.restoreTicks+=this.tick
    }
    this.#forecast.clear()
    this.#revision++
  }
  #events(ids,start,recovered=false){
    const emitted=JSON.parse(this.#verified.events(start))
    if(emitted.length!==ids.length)throw Error('Committed event count mismatch')
    this.#eventCount=start+emitted.length
    for(const [i,id] of ids.entries()){
      if(this.#seen.has(id))continue
      this.#seen.add(id)
      this.events.push({id,event:emitted[i],recovered})
    }
  }
  #applyProjected(snapshot,opts={}){
    if((snapshot.client!=null&&snapshot.client!==this.client)||(snapshot.seat??null)!==this.seat||
       snapshot.generation!==this.generation||(snapshot.network!=null&&snapshot.network!==this.network))
      throw Error('The host returned a different seat or room.')
    if(!snapshot.baseline&&!snapshot.rewound&&snapshot.to<this.#projectedTick)return
    this.#projectedTick=snapshot.to
    this.#projectedDigest=snapshot.digest||''
    const ackSeq=snapshot.ackSeq??snapshot.lastAckSeq??snapshot.ack??0
    this.ack=this.#rebase?ackSeq:Math.max(this.ack??0,ackSeq)
    this.sequence=this.#rebase?(snapshot.next??1):Math.max(this.sequence??0,snapshot.next??0)
    this.#localSeq=Math.max(this.#localSeq,this.sequence)
    this.#lastRequested=Math.max(this.#lastRequested,snapshot.lastRequested||0)
    this.serverTick=snapshot.serverTick??snapshot.to
    if(snapshot.status!==undefined)this.status=snapshot.status
    if(snapshot.clock!==undefined)this.clock=snapshot.clock
    if(snapshot.ownership!==undefined)this.ownership=snapshot.ownership
    if(snapshot.name)this.name=snapshot.name
    if(snapshot.roster)this.#updateRoster(snapshot.roster)
    this.#previous={...this.#actors}
    if(snapshot.baseline){
      this.#projectedEntities.clear()
      this.#actors={}
      this.#work.baselines++
    }else{
      this.#work.commits++
    }
    for(const ent of snapshot.entities||[]){
      const prev=this.#projectedEntities.get(ent.id)
      const merged=prev?{...prev,...ent,components:ent.components??prev.components}:ent
      this.#projectedEntities.set(ent.id,merged)
      if(Array.isArray(merged.at)&&Array.isArray(merged.rotation)){
        this.#actors[ent.id]={at:merged.at,rotation:merged.rotation}
      }
    }
    for(const id of snapshot.removed||[]){
      this.#projectedEntities.delete(id)
      delete this.#actors[id]
    }
    if(snapshot.state!==undefined&&snapshot.state!==null){
      this.#projectedState=snapshot.state
      if(snapshot.state.ended===true||snapshot.state.result!=null)this.#projectedEnded=true
    }
    for(const ev of snapshot.events||[]){
      const id=ev.id||`${ev.tick}:${ev.kind}:${this.events.length}`
      if(this.#seen.has(id))continue
      this.#seen.add(id)
      this.events.push({id,event:{tick:ev.tick,kind:ev.kind,detail:ev.detail??''},recovered:false})
    }
    if(Array.isArray(snapshot.hotpatches)){
      for(const hp of snapshot.hotpatches)this.#handleHotPatch(hp,false)
    }
    this.#activateDueHotPatches(this.#projectedTick)
    if(this.#predictor){
      const ownedId=this.#predictor.entityId??this.slot?.entities?.[0]??null
      if(ownedId&&!this.#predictor.entityId)this.#predictor.entityId=ownedId
      const authEnt=ownedId?this.#projectedEntities.get(ownedId):null
      if(authEnt&&Array.isArray(authEnt.at)){
        if(snapshot.baseline&&!this.#predictor.initialized){
          this.#predictor.reset(authEnt,ackSeq)
        }else if(snapshot.baseline&&opts.preserveVisualSmoothness){
          this.#predictor.reset(authEnt,ackSeq,{preserveVisualOffset:true})
        }else{
          this.#predictor.reconcile(authEnt,ackSeq,{force:Boolean(this.#rebase||snapshot.rewound)})
        }
      }
    }
    this.#pending=this.#pending.filter(p=>p.sequence==null||p.sequence>this.ack)
    this.#revision++
  }
  #apply(snapshot,opts={}){
    if(this.mode==='projected'||snapshot.mode==='projected'||snapshot.projected){
      this.#applyProjected(snapshot,opts)
      return
    }
    if(snapshot.client!==this.client||(snapshot.seat??null)!==this.seat||
       snapshot.generation!==this.generation||snapshot.network!==this.network)throw Error('The host returned a different seat or room.')
    const head=this.game.tick()
    let mismatch
    const startTick=this.tick
    const baseline=snapshot.recording?null:this.digest
    let appliedCommits=snapshot.commits
    if(snapshot.recording){
      this.#verified.restore(typeof snapshot.recording==='string'?snapshot.recording:JSON.stringify(snapshot.recording))
      this.#work.baselines++
      this.#eventCount=JSON.parse(this.#verified.status()).events
      if(snapshot.eventIds){
        this.#events(snapshot.eventIds,this.#eventCount-snapshot.eventIds.length,true)
        this.eventGap+=snapshot.eventGap||0
      }else{
        // Joining begins with the current state, including any opening
        // events. Do not emit historical cues a second time.
        this.eventOrigin=this.#eventCount
      }
    }else{
      if(snapshot.to<this.tick)return
      if(snapshot.to===this.tick&&snapshot.from<=this.tick){
        this.serverTick=Math.max(this.serverTick,snapshot.serverTick??this.serverTick)
        this.clock=snapshot.clock??this.clock
        this.status=snapshot.status??this.status
        if(snapshot.ownership)this.ownership=snapshot.ownership
        if(snapshot.roster)this.#updateRoster(snapshot.roster)
        return
      }
      if(snapshot.from>this.tick)throw Error('Missing snapshot interval')
      // Full-duplex push + sync can deliver an overlapping prefix; apply only new commits.
      appliedCommits=snapshot.from<this.tick?snapshot.commits.filter(c=>c.tick>this.tick):snapshot.commits
      // A normal host update often overtakes a short prediction by a tick
      // or two. Extend the intact visible simulation with those commands.
      // Replaying from tick zero here stalls long matches and resets GI.
      if(head===this.tick&&this.game.digest()!==baseline)mismatch=head
      for(const commit of appliedCommits){
        if(commit.tick!==this.tick+1)throw Error('Commit sequence gap')
        const commands=commit.commands.map(cmd=>typeof cmd==='string'?cmd:JSON.stringify(cmd))
        for(const cmd of commands)this.#verified.command(cmd)
        this.#verified.advance(1)
        this.#work.commits++
        if(this.digest!==commit.digest)throw Error('Committed mismatch at tick '+commit.tick)
        const history=this.#forecast.get(commit.tick)
        if(mismatch===undefined&&history&&history!==commit.digest)mismatch=commit.tick
        this.#forecast.delete(commit.tick)
        this.#events(commit.events,this.#eventCount)
        if(mismatch===undefined&&commit.tick===head&&this.game.digest()!==commit.digest)mismatch=head
        if(mismatch===undefined&&commit.tick>head&&this.game.tick()===commit.tick-1){
          for(const cmd of commands)this.game.command(cmd)
          this.game.advance(1)
          this.#work.forwardTicks++
          if(this.game.digest()!==commit.digest)mismatch=commit.tick
        }
      }
    }
    if(this.digest!==snapshot.digest||this.tick!==snapshot.to)throw Error('Invalid simulation baseline')
    // With a datagram path next to the socket, a snapshot can arrive after
    // a receipt the host wrote later. Its commits are still facts, but its
    // input counters are older, and taking them would reuse a sequence
    // number. They only move forward, except where a caller starts a new
    // count: a renewed seat or a new authority.
    this.ack=this.#rebase?snapshot.ack:Math.max(this.ack??0,snapshot.ack)
    this.sequence=this.#rebase?snapshot.next:Math.max(this.sequence??0,snapshot.next)
    this.#lastRequested=Math.max(this.#lastRequested,snapshot.lastRequested||0)
    this.serverTick=snapshot.serverTick
    this.status=snapshot.status
    this.clock=snapshot.clock??null
    this.ownership=snapshot.ownership
    if(snapshot.name)this.name=snapshot.name
    if(snapshot.roster)this.#updateRoster(snapshot.roster)
    if(snapshot.actors||snapshot.to!==snapshot.from){
      this.#previous=this.#actors
      this.#actors=snapshot.actors||{...this.#actors,...snapshot.changed}
      for(const id of snapshot.removed||[])delete this.#actors[id]
    }
    this.#pending=this.#pending.filter(p=>p.sequence==null||p.sequence>this.ack)
    if(Array.isArray(snapshot.hotpatches)){
      for(const hp of snapshot.hotpatches)this.#handleHotPatch(hp,false)
    }
    this.#activateDueHotPatches(this.tick)
    if(snapshot.recording||mismatch!==undefined||this.game.tick()<this.tick){
      const repair=snapshot.recording?snapshot:{from:startTick,commits:appliedCommits}
      this.#restore(repair,baseline)
      if(mismatch!==undefined)this.corrections.push({firstTick:mismatch,restoreTick:this.tick,from:head,ack:this.ack})
      this.predict(head)
    }
  }
  // Apply a snapshot whose input counters replace this peer's own.
  #adopt(snapshot){
    this.#rebase=true
    try{this.#apply(snapshot)}finally{this.#rebase=false}
  }
  // Keep the last verified game and its event cursor while the seat is
  // reserved. A new generation receives fresh credentials on return.
  disconnect(){
    return this.#queue(async()=>{
      if(this.spectator)throw Error('Spectators cannot reserve a player seat.')
      if(this.#disconnected)throw Error('The seat is already reserved.')
      const info=await this.#exchange({op:'disconnect'})
      if(this.#closed)throw Error('Network peer closed')
      this.#disconnected=true
      this.ready=false
      this.#pending.length=0
      this.#restore()
      this.status='disconnected'
      return info
    })
  }
  reconnect(){
    return this.#queue(async()=>{
      if(this.spectator)throw Error('Spectators cannot renew a player seat.')
      if(!this.#disconnected)throw Error('The seat is still connected.')
      if(typeof this.#transport.authorize!=='function')throw Error('This transport cannot renew a seat.')
      if(!this.#resumeAttempt?.rotated){
        const attempt=this.#resumeAttempt??={id:crypto.randomUUID()}
        const next=await this.#exchange({op:'rejoin',attempt:attempt.id,handshake:this.handshake})
        if(next.client!==this.client||next.seat!==this.seat||next.generation!==this.generation+1)throw Error('The host did not restore the original seat.')
        this.#transport.authorize(next.invitation)
        this.generation=next.generation
        attempt.rotated=true
      }
      const packet=await this.#exchange(this.#cursor())
      if(this.#closed)throw Error('Network peer closed')
      this.#lastRequested=0
      this.#disconnected=false
      try{this.#adopt(packet)}catch(error){this.#disconnected=true;throw error}
      this.#previous=this.#actors
      this.#resumeAttempt=null
      return {client:this.client,seat:this.seat,generation:this.generation,tick:this.tick,ack:this.ack}
    })
  }
  setReady(ready){
    return this.#queue(async()=>{
      if(this.spectator)throw Error('Spectators cannot mark ready.')
      if(this.#disconnected)throw Error('Reconnect this seat first.')
      const payload=ready===undefined?{op:'ready'}:{op:'ready',ready:Boolean(ready)}
      const res=await this.#exchange(payload)
      if(this.#closed)throw Error('Network peer closed')
      this.ready=Boolean(res.ready)
      if(res.clock!==undefined)this.clock=res.clock
      if(res.roster)this.#updateRoster(res.roster)
      return res
    })
  }
  fetchRoster(){
    return this.#queue(async()=>{
      const res=await this.#exchange({op:'roster'})
      if(this.#closed)throw Error('Network peer closed')
      if(res.clock!==undefined)this.clock=res.clock
      if(res.roster)this.#updateRoster(res.roster)
      return this.roster
    })
  }
  leaveSpectator(){
    return this.#queue(async()=>{
      if(!this.spectator)throw Error('Only spectators can leave spectator mode.')
      const res=await this.#exchange({op:'leave_spectator'})
      if(res.roster)this.#updateRoster(res.roster)
      return res
    })
  }
  claimSeat({seat,name}={}){
    return this.#queue(async()=>{
      if(!this.spectator)throw Error('Already seated as a player.')
      if(typeof this.#transport.authorize!=='function')throw Error('This transport cannot promote a spectator.')
      const payload={op:'lobby_claim',handshake:this.handshake}
      if(seat!==undefined&&seat!==null)payload.seat=seat
      if(name||this.name)payload.name=name||this.name
      const res=await this.#exchange(payload)
      if(this.#closed)throw Error('Network peer closed')
      this.#transport.authorize(res.invitation)
      this.role='player'
      this.spectator=false
      this.client=res.client
      this.name=res.name||res.client
      this.seat=res.seat
      this.generation=res.generation
      this.ready=false
      const packet=await this.#exchange(this.#cursor())
      if(this.#closed)throw Error('Network peer closed')
      this.slot=packet.slot
      this.ownership=packet.ownership
      this.status=packet.status
      this.maxPrediction=packet.maxPrediction
      this.sequence=packet.next
      this.ack=packet.ack
      this.#lastRequested=0
      this.#adopt(packet)
      if(res.roster&&!packet.roster)this.#updateRoster(res.roster)
      return {client:this.client,name:this.name,seat:this.seat,generation:this.generation,slot:this.slot,roster:this.roster}
    })
  }
  sync(){
    return this.#queue(async()=>{
      if(this.#disconnected)throw Error('Reconnect this seat first.')
      const update=await this.#exchange(this.#cursor())
      if(this.#closed)throw Error('Network peer closed')
      this.#apply(update)
      return {client:this.client,tick:this.tick,digest:this.digest,predicted:this.game.digest(),
        predictedTick:this.game.tick(),serverTick:this.serverTick,status:this.status,ack:this.ack,clock:this.clock,
        corrections:this.corrections.length,pending:this.pending,retries:this.retries,events:this.events.length,eventOrigin:this.eventOrigin,eventGap:this.eventGap,traffic:this.traffic,reconciliation:this.reconciliation,
        migrations:this.migrations,lostInputs:this.lostInputs}
    })
  }
  async send(action,tick,condition){
    if(this.#closed)throw Error('Network peer closed')
    if(this.spectator)throw Error('Spectators cannot submit gameplay input.')
    if(this.#disconnected)throw Error('Reconnect this seat first.')
    if(tick!==undefined&&(!Number.isSafeInteger(tick)||tick<1))throw Error('Invalid input tick')
    const proposal={op:'input',tick,condition:structuredClone(condition),
      ...(this.#controllers||this.mode==='projected'?{input:structuredClone(action)}:{command:structuredClone(action)})}
    if(tick!==undefined)this.#wanted.set(proposal,tick)
    if(this.mode==='projected'&&this.#predictor){
      // Zero-latency local prediction: assign provisional sequence and advance local pose immediately.
      const predSeq=this.#localSeq++
      proposal.sequence=predSeq
      this.#predictor.recordInput(predSeq,tick??(this.serverTick??this.tick)+1,action)
    }
    this.#pending.push(proposal)
    return this.#queue(async()=>{
      if(proposal.sequence===undefined)proposal.sequence=this.sequence
      else if(this.mode!=='projected')proposal.sequence=this.sequence
      try{
        if(this.#disconnected)throw Error('Reconnect this seat first.')
        const accepted=await this.#exchange(proposal)
        if(this.#closed)throw Error('Network peer closed')
        // A receipt recovered through host migration was checked there, and
        // the new authority may have scheduled the input on another tick.
        if(accepted.sequence!==proposal.sequence||!Number.isSafeInteger(accepted.requestedTick)||
           !accepted.recovered&&(accepted.requestedTick<=this.#lastRequested||tick!==undefined&&accepted.requestedTick!==tick))
          throw Error('Invalid proposal receipt')
        proposal.tick=accepted.requestedTick
        this.sequence=Math.max(this.sequence,proposal.sequence+1)
        this.#localSeq=Math.max(this.#localSeq,this.sequence)
        this.#lastRequested=Math.max(this.#lastRequested,proposal.tick)
        this.serverTick=Math.max(this.serverTick,accepted.tick)
        // A newly proposed action may fall inside an existing prediction.
        // Rewind only the speculative suffix and immediately replay it.
        if(this.mode!=='projected'&&proposal.tick<=this.game.tick()){
          const head=this.game.tick()
          this.#restore()
          this.predict(head)
        }
        return accepted
      }catch(error){
        if(!this.#closed){
          this.#pending=this.#pending.filter(p=>p!==proposal)
          if(this.mode!=='projected'){
            const head=this.game.tick()
            this.#restore()
            this.predict(head)
          }
        }
        throw error
      }
    })
  }
  stepPrediction(dt=1/60){
    if(this.#closed||this.mode!=='projected'||!this.#predictor)return null
    return this.#predictor.stepSmoothing(dt)
  }
  predict(to){
    if(this.#closed)throw Error('Network peer closed')
    if(!Number.isSafeInteger(to)||to<0)throw Error('Invalid prediction tick')
    if(this.spectator||this.#disconnected)return this.game.tick()
    if(this.mode==='projected'){
      this.#predictor?.stepSmoothing(1/60)
      return this.#projectedTick
    }
    const until=Math.min(to,this.tick+this.maxPrediction)
    const scheduled=new Map()
    let last=this.tick
    for(const proposal of this.#pending){
      last=Math.max(proposal.tick??this.serverTick+1,last+1)
      scheduled.set(last,proposal)
    }
    while(this.game.tick()<until&&!this.game.ended()){
      const tick=this.game.tick()+1
      // Wait for the authoritative transition before changing GPU residency.
      if(this.#scene.game.play?.levels&&JSON.parse(this.game.levelStatus()).pending?.at===tick)break
      const proposal=scheduled.get(tick)
      if(proposal){
        const id='local-'+(proposal.sequence??tick)
        if(this.#controllers){
          const controls=JSON.parse(this.game.ledger()).play.controls
          const input=Object.fromEntries(Object.entries(controls)
            .filter(([name])=>!this.slot.axes.includes(name)).map(([k,v])=>[k,v/1000]))
          for(const [k,v] of Object.entries(proposal.input)){
            if(k==='uiEvents'){
              if(Array.isArray(v)&&v.length){
                input.uiEvents=v.map(e=>e&&typeof e==='object'?{...e,seat:this.seat}:e)
              }
            }else input[k]=v
          }
          this.game.command(JSON.stringify({tick,id:'net-'+tick,action:'input',seat:0,input}))
        }else{
          this.game.command(JSON.stringify({...proposal.command,tick,id,seat:this.seat}))
        }
      }
      if(this.game.advance(1)!==tick)break
      this.#forecast.set(tick,this.game.digest())
    }
    return this.game.tick()
  }
  // Stop at the committed tick when the host is idle. A visible rewind
  // invalidates temporal history without publishing another gameplay event.
  align(){
    if(this.#closed)throw Error('Network peer closed')
    if(!this.pending&&this.game.tick()>this.tick)this.#restore()
    return this.game.tick()
  }
  actor(id,alpha=1){
    if(this.mode==='projected'&&this.#predictor?.initialized&&id&&id===this.#predictor.entityId){
      const vis=this.#predictor.visualPose()
      return {translation:vis.at,rotation:vis.rotation}
    }
    const b=this.#actors[id]
    if(!Object.hasOwn(this.#actors,id))return null
    const a=Object.hasOwn(this.#previous,id)?this.#previous[id]:b
    const t=Math.max(0,Math.min(1,alpha))
    return {translation:interpolate(a.at,b.at,t),rotation:rotate(a.rotation,b.rotation,t)}
  }
  close(){
    if(this.#closed)return
    this.#closed=true
    this.onupdate=null
    this.onroster=null
    this.#transport?.close?.()
    this.#view?.close()
    this.#predictor?.free()
    releaseReplica(this.#binaryState)
    this.game.free()
    this.#verified.free()
    this.#pending.length=0
    this.#forecast.clear()
    this.#seen.clear()
    this.#recovered.clear()
  }
}
