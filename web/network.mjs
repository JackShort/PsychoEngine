// The independent browser replica. This module is included only in network
// games and local developer listeners. Peers submit intent, never state.
import {WebRtcDataChannelClient,BrowserSpatialVoip} from './webrtc_voip.mjs'
export {WebRtcDataChannelClient,BrowserSpatialVoip}

let playerBindings
async function loadPlayerBindings(override=null){
  if(override)return override
  return playerBindings??=await import('./player.js')
}

let timers
function fault({error,...details}){
  return Object.assign(Error(error),details)
}
function route(op,values={}){
  return JSON.parse(networkPlayer.pe_net_query('link',JSON.stringify({...values,op})))
}
function requireRoute(op,values){
  const result=route(op,values)
  if(result?.error)throw fault(result)
  return result
}
function room(op,data={}){
  const result=JSON.parse(networkPlayer.pe_net_query('room',JSON.stringify({...data,op})))
  if(result?.error)throw fault(result)
  return result
}
function transport(key,options,config){
  return config.socket?new WebSocketTransport(key,{url:options.wsUrl,datagram:options.datagram}):new ReliableTransport(key)
}
function roster(target,info,context){
  const changes=room('roster',{info,context,lobby:!context})
  if(Object.hasOwn(changes,'successor'))changes.successor=successorOf(changes.successor)
  Object.assign(target,changes)
  return changes.roster
}
const packet=(kind,values)=>route('packet',{kind,...values})

export class ReliableTransport{
  #key
  counters={transport:'http',requests:0,sent:0,received:0}
  constructor(key=null){
    if(key===null||key==='')this.#key='lobby'
    else this.authorize(key)
  }
  authorize(key){
    this.#key=requireRoute('invitation',{key}).key
  }
  close(){}
  async media(name){
    const {path}=requireRoute('path',{name,media:true})
    const reply=await fetch(new URL(path,import.meta.url),{
      credentials:'omit',mode:'same-origin',redirect:'error',cache:'no-store',signal:AbortSignal.timeout(timers.load),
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
      method:'POST',mode:'same-origin',redirect:'error',credentials:'omit',cache:'no-store',signal:AbortSignal.timeout(timers.connect),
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
      let body
      try{body=JSON.parse(text)}catch{}
      throw fault(route('http',{status:response.status,body}))
    }
    return JSON.parse(text)
  }
}

function wsHref(raw){
  let url
  try{url=new URL(raw,globalThis.location?.href??'http://127.0.0.1/')}catch{}
  const {protocol}=requireRoute('socket',{protocol:url?.protocol,credentials:!!(url?.username||url?.password)})
  url.protocol=protocol
  return url.href
}
function remote(value,handoff){
  try{
    const target=route('target',{...value,handoff})
    return target&&{...target,wsUrl:wsHref(target.wsUrl),datagram:datagramOf(value.datagram)}
  }catch{return null}
}
export function handoffTargetOf(value){return remote(value,true)}
// The transport and game share the public player instance. In a packaged
// game player.js and player_bg.wasm are public build files available before
// the private invitation. A worker or Node host can attach its own loaded
// instance instead of fetching another one.
let networkPlayer, playerModule
export function networkBindings(){return networkPlayer}
export function connectNetwork(bindings,module){
  if(typeof bindings?.NetPredict!=='function'||typeof bindings?.NetReplica!=='function')
    throw Error('The player is missing the network client')
  networkPlayer=bindings
  playerModule=module
  timers=route("timers")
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

function normalizeGameHandle(value){
  if(typeof value==='bigint')return value>0n?value.toString():null
  if(typeof value==='number'&&Number.isSafeInteger(value)&&value>0)return value
  if(typeof value==='string'&&/^[1-9][0-9]*$/.test(value))return value
  return null
}

// Projected prediction, collision displacement, full deterministic world rollback,
// correction and smoothing run inside the engine. A cast uses the Game's read-only
// collision interface; opt-in `fullRollback` attaches `gameHandle` for `WorldRollbackPredictor`.
export class ProjectedPredictor {
  #model
  #collider
  #step
  #fullRollback=false
  #gameHandle=null
  constructor({game,collider,stepFn,fullRollback=false,gameHandle=null,...settings}={}){
    const move=game?.predictMove??game?.predict_move
    this.#collider=typeof collider==='function'?collider
      :typeof collider?.predictMove==='function'?r=>collider.predictMove(r)
      :typeof move==='function'?r=>move.call(game,JSON.stringify(r)):null
    this.#step=typeof stepFn==='function'?stepFn:null
    this.#fullRollback=Boolean(fullRollback)
    this.#gameHandle=normalizeGameHandle(gameHandle??game?.handle??game?._handle)
    const config={
      ...settings,
      fullRollback:this.#fullRollback,
      hasCollider:!!this.#collider,
      custom:!!this.#step
    }
    if(this.#gameHandle!=null)config.gameHandle=this.#gameHandle
    this.#model=new networkPlayer.NetPredict(JSON.stringify(config))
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
  get fullRollback(){return this.#fullRollback}
  get gameHandle(){return this.#gameHandle}
  attachGame(gameOrHandle,entityId=null){
    const h=normalizeGameHandle(gameOrHandle?.handle??gameOrHandle?._handle??gameOrHandle)
    if(h==null)return null
    this.#gameHandle=h
    const payload={gameHandle:h}
    if(entityId)payload.entityId=entityId
    return this.#call('attach',payload)
  }
  get entityId(){return this.#call('entity')}
  set entityId(id){this.#call('assign',id||null)}
  get initialized(){return this.#call('ready')}
  get predictedPose(){return this.#call('pose')}
  get errorOffset(){return this.#call('offset')}
  get pendingBuffer(){return this.#call('pending')}
  get telemetry(){return this.#call('telemetry')}
  pendingFrom(seq){return this.#call('since',{seq})}
  reset(pose,ack=0,{preserveVisualOffset:preserve=false}={}){
    if(this.#fullRollback&&this.#gameHandle!=null)return this.#call('reset',{gameHandle:this.#gameHandle,pose,ack,preserve})
    return this.#call('reset',{pose,ack,preserve})
  }
  recordInput(seq,tick,input,dt){
    const payload={seq,tick,input:input??{},dt}
    if(this.#fullRollback&&this.#gameHandle!=null)payload.gameHandle=this.#gameHandle
    return this.#call('predict',payload)
  }
  rollbackReconcile({tick=0,ackTick,ack=0,ackSeq,digest='',serverDigest,pose=null,poses=null,authoritativePoses=null,remoteCommands=null,serverHandle=null}={}){
    const payload={
      tick:ackTick??tick??0,
      ackTick:ackTick??tick??0,
      ack:ackSeq??ack??0,
      ackSeq:ackSeq??ack??0
    }
    const dig=serverDigest??digest
    if(dig)payload.serverDigest=dig
    if(pose)payload.pose=pose
    if(poses)payload.poses=poses
    if(authoritativePoses)payload.authoritativePoses=authoritativePoses
    if(Array.isArray(remoteCommands)&&remoteCommands.length>0)payload.remoteCommands=remoteCommands
    const srvH=normalizeGameHandle(serverHandle)
    if(srvH!=null)payload.serverHandle=srvH
    if(this.#gameHandle!=null)payload.gameHandle=this.#gameHandle
    return this.#call('reconcile',payload)
  }
  reconcile(pose,ack,{force=false,tick=0,ackTick,digest='',serverDigest,poses=null,authoritativePoses=null,remoteCommands=null,serverHandle=null}={}){
    if(this.#fullRollback){
      return this.rollbackReconcile({tick,ackTick,ack,ackSeq:ack,digest,serverDigest,pose,poses,authoritativePoses,remoteCommands,serverHandle})
    }
    return this.#call('reconcile',{pose,ack,force})
  }
  stepSmoothing(dt){
    const payload={dt}
    if(this.#fullRollback&&this.#gameHandle!=null)payload.gameHandle=this.#gameHandle
    return this.#call('smooth',payload)
  }
  visualPose(){return this.#call('visual')}
  free(){this.#model.free()}
}

// Host migration. A room that has a standby names it in the roster. The
// address comes from the host this client already trusts with the game.
function successorOf(value){return remote(value,false)}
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

// What a page can open: the port of a room, or a WebTransport server that something else provides.
const pageProtocols={'pe-dtls':()=>typeof RTCPeerConnection==='function',webtransport:()=>typeof WebTransport==='function'}
// The port of a room as a WebTransport session looks: an ordinary data channel, without anybody who passes
// messages between the two ends. The offer has all that the browser needs: the address, and the hash of the
// certificate, from which the door makes its name and password.
class RoomPort{
  #peer=new RTCPeerConnection()
  #channel
  constructor(url,pin){
    const {hostname,port}=new URL(url)
    const host=hostname==='localhost'?'127.0.0.1':hostname.replace(/[[\]]/g,'')
    const hex=Array.from(pin,byte=>byte.toString(16).padStart(2,'0'))
    const all=hex.join('')
    this.#channel=this.#peer.createDataChannel('game',{negotiated:true,id:0,ordered:false,maxRetransmits:0})
    this.#channel.binaryType='arraybuffer'
    this.closed=new Promise(resolve=>{
      this.#channel.addEventListener('close',resolve)
      this.#peer.addEventListener('connectionstatechange',()=>{
        if(['failed','closed'].includes(this.#peer.connectionState))resolve()
      })
    })
    this.datagrams={
      readable:new ReadableStream({start:inbox=>{
        this.#channel.addEventListener('message',({data})=>{if(inbox.desiredSize>-512)inbox.enqueue(new Uint8Array(data))})
        this.closed.then(()=>{try{inbox.close()}catch{}})
      }}),
      writable:new WritableStream({write:part=>{
        // What does not get out at once is late
        if(this.#channel.readyState==='open'&&this.#channel.bufferedAmount<65536)this.#channel.send(part)
      }}),
    }
    this.ready=this.#meet(['v=0','o=- 1 1 IN IP4 0.0.0.0','s=-','t=0 0','a=ice-lite','a=group:BUNDLE 0',
      'm=application 9 UDP/DTLS/SCTP webrtc-datachannel','c=IN IP4 0.0.0.0','a=mid:0','a=setup:passive',
      `a=ice-ufrag:${all.slice(0,8)}`,`a=ice-pwd:${all.slice(8,40)}`,`a=fingerprint:sha-256 ${hex.join(':').toUpperCase()}`,
      'a=sctp-port:5000','a=max-message-size:1108',`a=candidate:1 1 udp 2130706431 ${host} ${port} typ host`,
      'a=end-of-candidates',''].join('\r\n'))
  }
  async #meet(answer){
    await this.#peer.setLocalDescription()
    await this.#peer.setRemoteDescription({type:'answer',sdp:answer})
    if(this.#channel.readyState!=='open')await new Promise((resolve,reject)=>{
      this.#channel.addEventListener('open',resolve)
      this.closed.then(()=>reject(Error('closed')))
    })
  }
  close(){this.#peer.close()}
}

function datagramOf(value){
  const protocol=value?.protocol||'webtransport'
  if(!Object.hasOwn(pageProtocols,protocol))return null
  try{
    const pins=value?.hashes?.map?.(h=>({algorithm:h?.algorithm,value:h?.value instanceof Uint8Array?Array.from(h.value):null}))
    const hashes=route('pins',{url:value?.url,pins,certificateHashes:value?.certificateHashes})
    return hashes&&{protocol,url:new URL(value.url).href,maxFrameBytes:value.maxFrameBytes,
      hashes:hashes.map(h=>({algorithm:h.algorithm,value:new Uint8Array(h.value)}))}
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

async function reach(link,next,pinned,timeout,attempt,stopped){
  const home=link.url
  const homeDatagram=link.datagramInfo??null
  const until=performance.now()+timeout
  let failure
  for(let turn=0;;turn++){
    const plan=route('reach',{turn,home,pinned,until,now:performance.now(),stopped:stopped(),
      retryable:failure?failure.retryable===true:true,url:link.url,target:next.wsUrl,
      datagram:link.datagramInfo?.url??null,primary:homeDatagram?.url??null,alternate:next.datagram?.url??null})
    if(plan.stop){
      if(plan.restore)link.redirect(home,homeDatagram)
      throw failure??Error('The host did not come back.')
    }
    try{
      if(plan.redirect)link.redirect(plan.next?next.wsUrl:home,plan.next?next.datagram:homeDatagram)
      return {value:await attempt(),moved:plan.moved}
    }catch(error){failure=error}
    if(failure?.retryable)await new Promise(resolve=>setTimeout(resolve,plan.delay))
  }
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
    this.#url=wsHref(options.url||new URL('./ws',import.meta.url))
    this.#datagram=datagramOf(options.datagram)
    this.counters.datagramUrl=this.#datagram?.url??null
  }
  get url(){return this.#url}
  get datagramInfo(){return this.#datagram}
  // Open the datagram session and bind it to this invitation. The host
  // binds only an invitation it has already accepted on the socket, so
  // this runs after the first reply. Any failure leaves the socket in use.
  async #startDatagrams(){
    if(!route('start',{supported:!!this.#datagram&&pageProtocols[this.#datagram.protocol](),closed:this.#closed,
      offered:!!this.#datagram,authorized:!!this.#key,active:!!(this.#wtStarting||this.#wt),
      now:performance.now(),retry:this.#wtRetryAt}))return
    this.#wtStarting=true
    const epoch=this.#epoch
    let wt
    try{
      const {protocol,url,hashes}=this.#datagram
      wt=protocol==='webtransport'?new WebTransport(url,{serverCertificateHashes:hashes}):new RoomPort(url,hashes[0].value)
      await Promise.race([wt.ready,new Promise((_,fail)=>setTimeout(()=>fail(Error('timeout')),timers.bind))])
      if(this.#closed||epoch!==this.#epoch)throw Error('moved')
      this.#wt=wt
      this.#wtWriter=wt.datagrams.writable.getWriter()
      this.#readDatagrams(wt)
      wt.closed.then(()=>this.#dropDatagrams(wt,false),()=>this.#dropDatagrams(wt,false))
      let bound=false
      for(let attempt=0;attempt<timers.attempts&&!bound&&this.#wt===wt;attempt++){
        const answer=new Promise(resolve=>{this.#wtHello=resolve;setTimeout(()=>resolve(null),timers.hello)})
        this.#sendDatagram(packet('hello',{invitation:this.#key}).wire)
        bound=(await answer)===true
        if(!bound)await new Promise(resolve=>setTimeout(resolve,timers.pause))
      }
      if(!bound||this.#wt!==wt)throw Error('refused')
      this.#wtReady=true
      this.#wtHeard=performance.now()
      this.counters.datagram=true
      // A path that goes dead gives no error. Ping it, and leave it when
      // nothing has come back for a few seconds.
      this.#wtTimer=setInterval(()=>{
        const pulse=packet('heartbeat',{now:performance.now(),heard:this.#wtHeard})
        if(pulse.drop)this.#dropDatagrams(wt,true)
        else this.#sendDatagram(pulse.wire)
      },timers.heartbeat)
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
        const plan=this.#frame(frame,true)
        if(plan?.action==='binary')this.#binary(frame,true)
        else if(plan?.action==='message')this.#message(decoder.decode(frame),true)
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
    this.#wtRetryAt=performance.now()+timers.cooldown
    if(tell&&this.#socket?.readyState===WebSocket.OPEN){
      try{this.#socket.send(packet('disable',{invitation:this.#key}).wire)}catch{}
    }
    try{(had||wt)?.close()}catch{}
  }
  // Point this transport at another host. The invitation stays the same.
  // Requests in flight fail as retryable and the next request reconnects.
  // Optional standby datagram metadata lets browsers seamlessly rebind their
  // datagrams to the promoted host instead of degrading to WS.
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
    const plan=requireRoute('invitation',{key,last:this.#key,ready:this.#wtReady})
    this.#key=plan.key
    if(plan.rebind)this.#sendDatagram(packet('hello',{invitation:key}).wire)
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
      },timers.connect)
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
  #frame(bytes,datagram){
    return route('frame',{datagram,size:bytes.length,prefix:Array.from(bytes.subarray(0,timers.prefix))})
  }
  #binary(bytes,datagram){
    if(datagram){this.counters.received+=bytes.length;this.counters.datagramPushes++}
    this.counters.pushes++
    this.counters.binaryPushes++
    this.counters.binaryBytes+=bytes.length
    this.onbinarypush?.(bytes)
  }
  #release(id){
    const pending=this.#pending.get(id)
    if(pending){
      this.#pending.delete(id)
      clearTimeout(pending.timer)
      clearTimeout(pending.fallback)
    }
    return pending
  }
  #onMessage(data){
    if(typeof data==='string')this.#message(data,false)
    if(!(data instanceof ArrayBuffer))return
    const bytes=new Uint8Array(data)
    this.counters.received+=bytes.length
    const plan=this.#frame(bytes,false)
    if(!plan)return
    if(plan.action==='binary')return this.#binary(bytes,false)
    const pending=this.#release(plan.id)
    if(!pending)return
    if(plan.error)return pending.reject(fault(plan))
    const body=bytes.slice(plan.offset)
    this.counters.mediaBytes+=body.length
    pending.resolve(body)
  }
  #message(data,datagram){
    if(!datagram)this.counters.received+=new TextEncoder().encode(data).length
    let frame
    try{frame=JSON.parse(data)}catch{return}
    const plan=route('reply',{frame,datagram,now:performance.now()})
    if(datagram&&plan.account)this.counters.received+=new TextEncoder().encode(data).length
    if(datagram&&plan.push)this.counters.datagramPushes++
    switch(plan.action){
      case 'hello':this.#wtHello?.(plan.bound);break
      case 'rtt':if(plan.ms!=null)this.counters.datagramRttMs=plan.ms;break
      case 'roster':
        this.counters.rosterPushes++
        this.onroster?.(frame.body)
        break
      case 'push':
        this.counters.pushes++
        this.onpush?.(frame.body)
        break
      case 'pong':{
        const ping=this.#pings.get(plan.token)
        if(!ping)return
        this.#pings.delete(plan.token)
        clearTimeout(ping.timer)
        this.counters.rttMs=route('rtt',{now:performance.now(),start:ping.start})
        ping.resolve(this.counters.rttMs)
        break
      }
      case 'reply':{
        const pending=this.#release(plan.id)
        if(!pending)return
        if(plan.error)return pending.reject(fault(plan))
        this.#startDatagrams()
        pending.resolve(frame.body)
      }
    }
  }
  async exchange(message,opts={}){
    const ws=await this.#open()
    const id=this.#nextId++
    const inv=typeof opts?.invitation==='string'?opts.invitation:this.#key
    const {wire,fallback}=packet('request',{id,invitation:inv,message,ready:this.#wtReady,
      fast:this.counters.datagramRttMs,rtt:this.counters.rttMs})
    this.counters.requests++
    this.counters.sent+=new TextEncoder().encode(wire).length
    return new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>{
        this.#pending.delete(id)
        reject(Object.assign(Error('Host response timed out'),{retryable:true}))
      },timers.connect)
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
      if(fallback!=null&&this.#sendDatagram(wire)){
        entry.fallback=setTimeout(()=>{
          if(!this.#pending.has(id))return
          this.counters.datagramFallbacks++
          reliable()
        },fallback)
      }else reliable()
    })
  }
  async #fetchBinary(path){
    const ws=await this.#open()
    const id=this.#nextId++
    const {wire}=packet('media',{id,invitation:this.#key,path})
    this.counters.sent+=new TextEncoder().encode(wire).length
    return new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>{
        this.#pending.delete(id)
        reject(Object.assign(Error('Media fetch timed out'),{retryable:true}))
      },timers.media)
      this.#pending.set(id,{resolve,reject,timer})
      try{ws.send(wire)}catch(cause){
        clearTimeout(timer)
        this.#pending.delete(id)
        reject(Object.assign(Error('Media fetch interrupted',{cause}),{retryable:true}))
      }
    })
  }
  async media(name){
    return this.#fetchBinary(requireRoute('path',{name,media:true}).path)
  }
  async asset(name,text=false){
    const bytes=await this.#fetchBinary(requireRoute('path',{name,media:false}).path)
    return text?new TextDecoder().decode(bytes):bytes
  }
  async ping(){
    if(this.#closed)return null
    let ws
    try{ws=await this.#open()}catch{return null}
    const token=this.#nextId++
    const start=performance.now()
    const wire=packet('ping',{id:token}).wire
    return new Promise(resolve=>{
      const timer=setTimeout(()=>{this.#pings.delete(token);resolve(null)},timers.ping)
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
    const request=room('lobby',{method:'info',code})
    const clean=request.code
    const link=transport(null,options,room('connect',{url:options?.wsUrl,transport:options?.transport}))
    const lobby=new LobbyClient()
    lobby.#transport=link
    lobby.#code=clean
    try{
      const info=await link.exchange(request)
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
          const action=room('push',{info:msg,context:{network:lobby.network,redirect:typeof link.redirect==='function'}})
          const next=action==='migrate'?successorOf(msg.successor):null
          if(lobby.#closed||!next)return
          lobby.successor=next
          lobby.#ask(request,true).then(info=>{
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
  #applyInfo(info){roster(this,info)}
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
    const {value,moved}=await reach(link,next,pinned,timers.migration,send,()=>this.#closed||this.#transport!==link)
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
    const info=await this.#ask(room('lobby',{method:'info',code:this.#code}))
    this.#applyInfo(info)
    return this.roster
  }
  async claim(options={}){return this.#join('claim',options)}
  async spectate({name,handshake}={}){return this.#join('spectate',{name,handshake})}
  async #join(method,{seat,name,handshake}){
    if(this.#closed||!this.#transport)throw Error('Lobby closed')
    const payload=room('lobby',{method,code:this.#code,seat,name,handshake,current:this.handshake})
    try{
      const res=await this.#ask(payload)
      this.#applyInfo(res)
      this.#transport.authorize(res.invitation)
      return {...res,transport:this.detachTransport()}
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
  const result=await fetch(new URL(name,import.meta.url),{mode:'same-origin',redirect:'error',signal:AbortSignal.timeout(timers.load)})
  if(!result.ok)throw Error('Missing sealed simulation file '+name)
  return text?result.text():new Uint8Array(await result.arrayBuffer())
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
  #pending=[]
  #controllers
  #scene
  #view
  #wanted=new WeakMap()
  #recovered=new Map()
  #migrating=false
  #rebase=false
  #binaryDelta=false
  #binaryState={names:new Map(),baselines:new Map()}
  #projectedTick=0
  #projectedDigest=''
  #projectedEnded=false
  #predictor=null
  #fullRollback=false
  #rtc=null
  #voip=null
  #localSeq=1
  #handoffInFlight=false
  #session=new networkPlayer.NetSession()
  #call(op,value=null){
    return JSON.parse(this.#session.command(op,JSON.stringify(value,
      (_,v)=>v instanceof Float32Array?Array.from(v):v)))
  }
  #context(){
    return {
      client:this.client,seat:this.seat,generation:this.generation,network:this.network,
      tick:this.tick,mode:this.mode,serverTick:this.serverTick
    }
  }
  #counts(){
    return {...this.#context(),ack:this.ack,sequence:this.sequence,rebase:this.#rebase,
      local:this.#localSeq,requested:this.#lastRequested,events:this.events.length,
      pending:this.#pending.map(p=>p.sequence)}
  }
  #publish(update){
    Object.assign(this,update.fields)
    this.#lastRequested=update.requested
    this.#localSeq=update.local
    this.#pending=update.pending.map(i=>this.#pending[i])
  }
  mode='lockstep'
  // The room's standby host, if it has one, and how often this peer moved.
  successor=null
  migrations=0
  lostInputs=0
  onmigrate=null
  migrationTimeout=timers.migration
  // Spatial shard handoff state & telemetry.
  shard=null
  handoffs=0
  onhandoff=null
  // Live room hot-patching callbacks.
  onhotpatch=null
  onhotpatchreject=null
  static async connect(invitation,handshake,options={}){
    const config=room('connect',{url:options?.wsUrl,transport:options?.transport,binary:options?.binaryDelta,
      timeout:options?.migrationTimeoutMs,handshake})
    const link=typeof invitation==='string'?transport(invitation,options,config):invitation
    const peer=new NetworkPeer()
    peer.#transport=link
    peer.onupdate=null
    peer.migrationTimeout=config.timeout
    const initial=await peer.#exchange(config.request)
    const fetchAsset=async(name,text=false)=>{
      if(name==='world.json'&&options?.world!==undefined)return typeof options.world==='string'?options.world:JSON.stringify(options.world)
      if(name==='orders.venom'&&options?.code!==undefined)return options.code
      if(options?.remoteAssets&&typeof link.asset==='function')return link.asset(name,text)
      try{return await load(name,text)}
      catch(e){
        if(typeof link.asset==='function')return link.asset(name,text)
        throw e
      }
    }
    // A sealed pe.Frame game needs an independent guest handle in both the
    // verified replica and the predicted branch. Immutable code can be shared.
    const guestName=options?.manifest?.gameWasm??initial.gameWasm
    if(guestName!=null&&guestName!=='scripts/game.wasm')throw Error('Unsupported sealed game module')
    const assetEntry=guestName?options?.manifest?.files?.[guestName]:null
    if(guestName&&options?.manifest&&!assetEntry)throw Error('Game module is absent from the sealed manifest')
    const [world,code,guest]=await Promise.all([
      fetchAsset('world.json',true), fetchAsset('orders.venom'),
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
    const plan=room('initial',{initial,requested:config.binary,binary:options?.binaryDelta,owner:options?.prediction?.entityId})
    Object.assign(peer,plan.fields)
    peer.#binaryDelta=plan.binary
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
    peer.#localSeq=plan.local
    const fullRollback=Boolean(options?.fullRollback??options?.prediction?.fullRollback)
    peer.#fullRollback=fullRollback
    const gameHandle=normalizeGameHandle(peer.game?.handle??peer.game?._handle)
    if(fullRollback){
      const cfg={fullRollback:true}
      if(gameHandle!=null)cfg.gameHandle=gameHandle
      if(plan.owned)cfg.entityId=plan.owned
      if(options?.prediction?.rollback)cfg.rollback=options.prediction.rollback
      peer.#call('configure',cfg)
    }
    if(plan.predict)peer.#predictor=new ProjectedPredictor({
      game:peer.game,
      fullRollback,
      ...(options?.prediction||{}),
      entityId:plan.owned
    })
    peer.roster=null
    peer.ready=false
    peer.onroster=null
    peer.corrections=[]
    peer.events=[]
    peer.eventGap=0
    try{peer.#apply(initial)}catch(e){peer.close();throw e}
    peer.#call('hold')
    if(typeof link==='object'&&link&&'onpush' in link){
      link.onpush=snapshot=>peer.#onPush(snapshot)
    }
    if(typeof link==='object'&&link&&'onbinarypush' in link){
      link.onbinarypush=bytes=>peer.#onBinaryPush(bytes)
    }
    if(typeof link==='object'&&link&&'onroster' in link){
      link.onroster=msg=>{
        if(peer.#closed)return
        peer.#receiveRoster(msg)
        peer.onupdate?.(msg)
      }
    }
    if(typeof link==='object'&&link&&'ondown' in link){
      // Without requests in flight nothing else would notice a dead host.
      link.ondown=()=>{
        if(!room('down',{closed:peer.#closed,reserved:peer.#disconnected,migrating:peer.#migrating,successor:!!peer.successor}))return
        peer.sync().then(update=>peer.onupdate?.(update)).catch(()=>{})
      }
    }
    if(plan.again){
      // Notify host to push compact 0xB1 binary deltas on subsequent ticks.
      await peer.#exchange(peer.#cursor()).then(u=>peer.#apply(u)).catch(()=>{})
    }
    return peer
  }
  #membership(){
    return {client:this.client,seat:this.seat,generation:this.generation,network:this.network,
      handshake:this.handshake,name:this.name,mode:this.mode,controller:this.#controllers,
      spectator:this.spectator,disconnected:this.#disconnected,redirect:typeof this.#transport.redirect==='function',
      authorize:typeof this.#transport.authorize==='function',handoff:this.#handoffInFlight,
      local:this.#localSeq,requested:this.#lastRequested,sequence:this.sequence,ack:this.ack,serverTick:this.serverTick}
  }
  #receiveRoster(msg){
    const update=roster(this,msg,this.#membership())
    if(update)this.onroster?.(update)
  }
  #updateRoster(update){this.#receiveRoster({roster:update})}
  get pushEnabled(){return Boolean(this.#transport&&'onpush' in this.#transport)}
  ping(){return typeof this.#transport?.ping==='function'?this.#transport.ping():Promise.resolve(null)}
  #onBinaryPush(bytes){
    if(this.#closed||this.#disconnected)return
    let decoded
    try{decoded=decodeBinaryDelta(bytes,this.#binaryState)}catch{return}
    this.#onPush(this.#call('binary',{frame:decoded,context:{
      ...this.#context(),status:this.status,ownership:this.ownership,clock:this.clock
    }}))
  }
  #onPush(snapshot){
    if(this.#closed)return
    const rtcOp=snapshot?.op||snapshot?.type
    if(typeof rtcOp==='string'&&rtcOp.startsWith('rtc.')){
      this.#rtc?.handleSignal(snapshot)?.catch(()=>{})
      return
    }
    const action=room('push',{info:snapshot,context:this.#membership()})
    if(action==='ignore')return
    if(action==='migrate'){
      // This host gave the room to its standby and is closing.
      const next=successorOf(snapshot.successor)
      if(!next)return
      this.successor=next
      this.#queue(()=>this.#recover(null,null,true)).then(()=>this.onupdate?.(snapshot)).catch(()=>{})
      return
    }
    if(action==='handoff'){
      const target=handoffTargetOf(snapshot)
      if(!target)return
      this.#queue(()=>this.#performHandoff(target)).then(report=>{
        if(report)this.onupdate?.({...snapshot,handoffReport:report})
      }).catch(()=>{})
      return
    }
    if(action==='patch'){
      this.#handleHotPatch(snapshot,true)
      this.onupdate?.(snapshot)
      return
    }
    if(action==='rollback'){
      this.#handleHotPatchRollback(snapshot)
      this.onupdate?.(snapshot)
      return
    }
    if(this.#disconnected)return
    this.#queue(async()=>{
      if(this.#closed||this.#disconnected)return
      const plan=this.#call('push',{context:this.#context(),snapshot})
      if(plan.action==='ignore')return
      if(plan.action==='sync'){
        snapshot=await this.#exchange(this.#cursor())
        if(this.#closed||this.#disconnected)return
      }
      if(plan.action==='refresh')Object.assign(this,plan.fields)
      else this.#apply(snapshot)
      this.onupdate?.(snapshot)
    }).catch(()=>{})
  }
  get retries(){return this.#retries}
  get disconnected(){return this.#disconnected}
  get confirmedEnded(){return this.mode==='projected'?this.#projectedEnded:this.#verified.ended()}
  get confirmedHUD(){
    return this.#call('hud',{hud:JSON.parse(this.#verified.hud()),mode:this.mode})
  }
  get projectedState(){return this.#call('state')}
  get projectedEntities(){
    const rows=this.#call('entities')
    for(const row of rows)if(row.pieces)row.pieces=asPieces(row.pieces)
    return rows
  }
  get fullRollback(){return this.#fullRollback}
  get rtc(){return this.#rtc}
  get voip(){return this.#voip}
  connectWebRtc(options={}){
    if(this.#closed)throw Error('Network peer closed')
    if(this.#rtc)return this.#rtc
    // Voice goes over WebRTC. The datagram session of the socket carries input, and a second one has no seat in the room
    this.#rtc=new WebRtcDataChannelClient({
      localSeat:this.seat??0,
      signalingSend:msg=>{this.#transport?.exchange?.(msg)?.catch(()=>{})},
      webTransportUrl:options.webTransportUrl??null,
      webTransportCertHashes:options.webTransportCertHashes??null,
      onChannelMessage:(remoteSeat,label,bytes)=>{
        if(label==='voip-opus')this.#voip?.receiveVoipPacket(bytes)
        options.onChannelMessage?.(remoteSeat,label,bytes)
      },
      onDatagram:bytes=>{
        if(bytes?.byteLength>=16&&bytes[0]===0x56&&bytes[1]===0x4f&&bytes[2]===0x49&&bytes[3]===0x50){
          this.#voip?.receiveVoipPacket(bytes)
        }
        options.onDatagram?.(bytes)
      },
      ...options
    })
    this.#transport?.exchange?.({op:'rtc.ice_servers'})
      ?.then(res=>{if(res&&this.#rtc)return this.#rtc.handleSignal(res)})
      ?.catch(()=>{})
    return this.#rtc
  }
  startVoip(options={}){
    if(this.#closed)throw Error('Network peer closed')
    const rtc=this.#rtc??this.connectWebRtc(options.rtc||{})
    if(!this.#voip){
      this.#voip=new BrowserSpatialVoip({
        localSeat:this.seat??0,
        onEncodedPacket:pkt=>rtc.broadcastVoip(pkt),
        ...options
      })
    }
    return this.#voip
  }
  get prediction(){
    return this.#predictor
      ?this.#predictor.telemetry
      :{pendingInputs:0,lastAckSeq:this.ack??0,reconciliations:0,mispredictions:0,maxErrorM:0,smoothingOffsetM:0}
  }
  get hotpatches(){return this.#call('patches')}
  #handleHotPatch(patch,ack=false){
    const result=this.#call('patch',{patch,ack,tick:this.tick})
    if(result.send)this.#transport?.exchange?.(result.send)?.catch(()=>{})
    if(result.rejection)this.onhotpatchreject?.(result.rejection)
    if(result.notify)this.onhotpatch?.(result.notify)
    return result.accepted
  }
  #handleHotPatchRollback(message){
    const notice=this.#call('rollback',message)
    if(notice)this.onhotpatch?.(notice)
  }
  #activateDueHotPatches(tick){
    for(const patch of this.#call('due',tick))this.onhotpatch?.(patch)
  }
  async #performHandoff(target){
    if(this.#closed||this.#handoffInFlight)return null
    this.#handoffInFlight=true
    const link=this.#transport
    try{
      const attempt=typeof crypto?.randomUUID==='function'?crypto.randomUUID():`ho-${Date.now()}-${this.handoffs+1}`
      const plan=room('handoff',{target,context:this.#membership(),attempt,pending:this.#pending,
        predicted:this.#predictor?.pendingFrom(target.nextSeq)})
      link.redirect(target.wsUrl,target.datagram??null)
      const accepted=await link.exchange(plan.request,{invitation:'handoff'})
      if(this.#closed)throw Error('Network peer closed')
      const move=room('moved',{context:this.#membership(),target,accepted})
      link.authorize?.(move.invitation)
      Object.assign(this,move.fields)
      releaseReplica(this.#binaryState)
      this.#binaryState={names:new Map(),baselines:new Map()}
      this.#lastRequested=0
      this.#localSeq=move.local
      const baseline=await link.exchange(this.#cursor(true))
      if(this.#closed)throw Error('Network peer closed')
      this.#apply(baseline,{preserveVisualSmoothness:true})
      let replayed=0
      for(const order of plan.replay){
        const sequence=this.sequence
        try{
          const accepted=await link.exchange({...order,sequence})
          const next=room('resent',{context:this.#membership(),sequence,accepted})
          this.sequence=next.sequence
          this.#localSeq=next.local
          this.#lastRequested=next.requested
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
    const {game,scene}=this.#scene
    const fields=room('description',{game,entities:scene.entities,ids:game.play?.levels?JSON.parse(this.game.levelHeader()).ids:null})
    return {...fields,cameras:Object.fromEntries(fields.cameras)}
  }
  async #exchange(message){
    const frozen=structuredClone(message)
    for(let turn=0;;turn++){
      try{return await this.#transport.exchange(structuredClone(frozen))}
      catch(error){
        const action=room('retry',{turn,closed:this.#closed,retryable:error?.retryable,successor:!!this.successor,
          redirect:typeof this.#transport.redirect==='function',migrating:this.#migrating})
        if(action==='fail')throw error
        if(action==='migrate')return this.#recover(message,frozen,false)
        this.#retries++
      }
    }
  }
  #cursor(full=false){
    return room('cursor',{full,tick:this.tick,digest:this.digest,handshake:this.handshake,binary:this.#binaryDelta})
  }
  async #recover(message,frozen,pinned){
    const link=this.#transport
    const next=this.successor
    this.#migrating=true
    try{
      // A reserved seat cannot sync. Its own request is the probe.
      const plan=room('migrated',{context:this.#membership(),message:frozen})
      const probe=plan.retry
        ?()=>link.exchange(structuredClone(frozen))
        :()=>link.exchange(this.#cursor())
      const {value,moved}=await reach(link,next,pinned,this.migrationTimeout,probe,()=>this.#closed)
      if(this.#closed)throw Error('Network peer closed')
      if(moved){
        this.successor=null
        this.migrations++
      }
      if(plan.action==='reserved'){
        if(moved)this.onmigrate?.({host:link.url,tick:this.tick,rewound:false,resent:0,lost:0})
        return frozen?value:undefined
      }
      const report=await this.#resume(value)
      if(moved)this.onmigrate?.({host:link.url,...report})
      if(plan.action==='empty')return undefined
      if(plan.action==='sync')return link.exchange(this.#cursor())
      if(plan.action==='resend')return link.exchange(frozen)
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
    const lost=room('pending',{pending:this.#pending,next:packet.next}).map(i=>this.#pending[i])
    this.#lastRequested=0
    this.#recovered.clear()
    this.#adopt(packet)
    let resent=0,dropped=0
    for(const proposal of lost){
      proposal.sequence=this.sequence
      const again=room('resend',{context:this.#membership(),proposal,tick:this.#wanted.get(proposal)})
      try{
        let accepted
        for(let turn=0;;turn++){
          try{accepted=await this.#transport.exchange(structuredClone(again));break}
          catch(error){if(room('retry',{turn,retryable:error?.retryable})==='fail')throw error}
        }
        const next=room('resent',{context:this.#membership(),strict:true,accepted,sequence:proposal.sequence})
        proposal.tick=accepted.requestedTick
        this.sequence=next.sequence
        this.#lastRequested=next.requested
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
  get replicated(){return this.#call('replicated')}
  get reconciliation(){return {...this.#work}}
  get traffic(){return this.#transport.counters?{...this.#transport.counters}:null}
  // Both handles are engine-owned. Keep their identities stable for the renderer.
  // Only the compiled client can request replay, ledger reads, or a seek.
  #perform(task){
    const game=this.game, verified=this.#verified
    switch(task.io){
      case 'load':
        verified.restore(task.text)
        return {tick:verified.tick(),digest:verified.digest(),events:JSON.parse(verified.status()).events}
      case 'copy':
        game.restore(verified.save())
        return {fallbacks:task.fallbacks}
      case 'seek':
        return {tick:task.seek?game.seek(task.at):game.tick(),digest:game.digest(),ended:game.ended(),
          horizon:game.horizon(),controls:JSON.parse(game.ledger()).play.controls}
      case 'trim':
        return {tick:game.controls(JSON.stringify(task.held)),digest:game.digest(),horizon:game.horizon()}
      case 'prepare':
        return {pending:task.level?JSON.parse(game.levelStatus()).pending?.at:null,
          controls:task.controls?JSON.parse(game.ledger()).play.controls:null}
      case 'verify':
      case 'forward':
      case 'replay':
      case 'predict':{
        const target=task.io==='verify'?verified:game
        for(const cmd of task.commands)target.command(cmd)
        target.advance(1)
        return {tick:target.tick(),digest:target.digest(),ended:target.ended()}
      }
      default:throw Error('Unknown network player request')
    }
  }
  #drive(op,args){
    let plan=this.#call(op,args)
    for(;;){
      if(plan.emit)this.#events(plan.emit.ids,plan.emit.start??this.#eventCount,plan.emit.recovered)
      if(!plan.io)break
      let reply
      try{reply=this.#perform(plan)}
      catch(error){
        if(!plan.optional)throw error
        reply={failed:true}
      }
      plan=this.#call('resume',reply)
    }
    for(const [name,delta] of Object.entries(plan.work??{}))this.#work[name]+=delta
    return plan
  }
  #restore(previous=false){
    this.#drive('repair',{mode:this.mode,previous,controller:this.#controllers,
      tick:this.tick,digest:this.digest,head:this.game.tick()})
    this.#revision++
  }
  #events(ids,start,recovered=false){
    const events=JSON.parse(this.#verified.events(start))
    const result=this.#call('events',{ids,start,recovered,events})
    this.#eventCount=result.next
    for(const row of result.rows)this.events.push(row)
  }
  #applyProjected(snapshot,opts){
    const predictor=this.#predictor
    const update=this.#call('project',{snapshot,context:this.#counts(),
      predictor:predictor?{id:predictor.entityId??this.slot?.entities?.[0]??null,ready:predictor.initialized,
        preserve:!!opts.preserveVisualSmoothness}:null})
    if(!update)return
    this.#projectedTick=update.tick
    this.#projectedDigest=update.digest
    this.#projectedEnded=update.ended
    this.#publish(update)
    if(snapshot.roster)this.#updateRoster(snapshot.roster)
    this.#work[update.work]++
    for(const row of update.events)this.events.push(row)
    for(const patch of snapshot.hotpatches??[])this.#handleHotPatch(patch)
    this.#activateDueHotPatches(update.tick)
    if(update.owned&&predictor&&!predictor.entityId)predictor.entityId=update.owned
    const motion=update.motion
    if(predictor?.fullRollback){
      predictor.rollbackReconcile({
        ackTick:update.tick,
        ackSeq:update.ack,
        serverDigest:update.digest,
        pose:motion?.actor??null,
        poses:snapshot.poses??null,
        remoteCommands:snapshot.remoteCommands??null
      })
    }else if(motion){
      if(motion.reset)predictor.reset(motion.actor,update.ack,{preserveVisualOffset:motion.preserve})
      else predictor.reconcile(motion.actor,update.ack,{force:motion.force})
    }else if(this.#fullRollback){
      const gh=normalizeGameHandle(this.game?.handle??this.game?._handle)
      if(gh!=null){
        this.#call('rollback_reconcile',{
          gameHandle:gh,
          ackTick:update.tick,
          ackSeq:update.ack,
          serverDigest:update.digest,
          ...(snapshot.poses?{poses:snapshot.poses}:{}),
          ...(snapshot.remoteCommands?{remoteCommands:snapshot.remoteCommands}:{})
        })
      }
    }
    this.#revision++
  }
  #apply(snapshot,opts={}){
    if(this.#call('gate',{context:this.#context(),snapshot})==='project'){
      this.#applyProjected(snapshot,opts)
      return
    }
    const plan=this.#drive('apply',{context:this.#context(),snapshot,head:this.game.tick(),
      digest:this.game.digest(),baseline:this.digest,controller:this.#controllers})
    if(plan.action==='ignore')return
    if(plan.action==='refresh'){
      Object.assign(this,plan.fields)
      if(snapshot.roster)this.#updateRoster(snapshot.roster)
      return
    }
    if(plan.origin!==undefined)this.eventOrigin=this.#eventCount=plan.origin
    if(plan.gap!==undefined)this.eventGap+=plan.gap
    this.#publish(this.#call('commit',{context:this.#counts(),snapshot}))
    if(snapshot.roster)this.#updateRoster(snapshot.roster)
    for(const patch of snapshot.hotpatches??[])this.#handleHotPatch(patch)
    this.#activateDueHotPatches(this.tick)
    if(plan.repair){
      this.#restore(true)
      if(plan.correction)this.corrections.push({...plan.correction,ack:this.ack})
      this.predict(plan.head)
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
      const info=await this.#exchange(room('intent',{context:this.#membership(),method:'disconnect'}))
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
      const request=room('intent',{context:this.#membership(),method:'rejoin'})
      if(!this.#resumeAttempt?.rotated){
        const attempt=this.#resumeAttempt??={id:crypto.randomUUID()}
        const info=await this.#exchange({...request,attempt:attempt.id})
        const next=room('renew',{context:this.#membership(),info})
        this.#transport.authorize(next.invitation)
        this.generation=next.generation
        attempt.rotated=true
      }
      const packet=await this.#exchange(this.#cursor())
      if(this.#closed)throw Error('Network peer closed')
      this.#lastRequested=0
      this.#disconnected=false
      try{this.#adopt(packet)}catch(error){this.#disconnected=true;throw error}
      this.#call('hold')
      this.#resumeAttempt=null
      return {client:this.client,seat:this.seat,generation:this.generation,tick:this.tick,ack:this.ack}
    })
  }
  #seatRequest(method,params={}){
    return this.#queue(async()=>{
      const res=await this.#exchange(room('intent',{context:this.#membership(),method,...params}))
      if(this.#closed)throw Error('Network peer closed')
      if(method==='ready')this.ready=!!res.ready
      this.#receiveRoster(res)
      return method==='roster'?this.roster:res
    })
  }
  setReady(ready){return this.#seatRequest('ready',{ready:ready===undefined?undefined:!!ready})}
  fetchRoster(){return this.#seatRequest('roster')}
  leaveSpectator(){return this.#seatRequest('leave_spectator')}
  claimSeat({seat,name}={}){
    return this.#queue(async()=>{
      const payload=room('intent',{context:this.#membership(),method:'lobby_claim',seat,name})
      const res=await this.#exchange(payload)
      if(this.#closed)throw Error('Network peer closed')
      this.#transport.authorize(res.invitation)
      Object.assign(this,room('claim',{info:res}))
      const packet=await this.#exchange(this.#cursor())
      if(this.#closed)throw Error('Network peer closed')
      Object.assign(this,room('seat',{info:packet}))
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
  #input(op,data={}){
    return this.#call(op,{context:{...this.#context(),head:this.game.tick(),pending:this.pending,
      predictor:!!this.#predictor,spectator:this.spectator,controller:this.#controllers,
      disconnected:this.#disconnected,local:this.#localSeq,requested:this.#lastRequested,sequence:this.sequence},...data})
  }
  #resimulate(head){
    if(head==null)return
    this.#restore()
    this.predict(head)
  }
  async send(action,tick,condition){
    if(this.#closed)throw Error('Network peer closed')
    const {proposal,local,at}=this.#input('propose',{action,tick,condition})
    if(tick!==undefined)this.#wanted.set(proposal,tick)
    if(local!==undefined){
      this.#localSeq=local
      this.#predictor.recordInput(proposal.sequence,at,action)
    }
    this.#pending.push(proposal)
    return this.#queue(async()=>{
      try{
        proposal.sequence=this.#input('dispatch',{sequence:proposal.sequence})
        const accepted=await this.#exchange(proposal)
        if(this.#closed)throw Error('Network peer closed')
        const plan=this.#input('receipt',{accepted,tick,sequence:proposal.sequence})
        proposal.tick=plan.tick
        this.sequence=plan.sequence
        this.#localSeq=plan.local
        this.#lastRequested=plan.requested
        this.serverTick=plan.serverTick
        this.#resimulate(plan.repair)
        return accepted
      }catch(error){
        if(!this.#closed){
          this.#pending=this.#pending.filter(p=>p!==proposal)
          this.#resimulate(this.#input('reject'))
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
    const plan=this.#drive('predict',{to,closed:this.#closed,spectator:this.spectator,
      disconnected:this.#disconnected,mode:this.mode,tick:this.tick,head:this.game.tick(),
      ended:this.game.ended(),serverTick:this.serverTick,max:this.maxPrediction,pending:this.#pending,
      controller:this.#controllers,seat:this.seat,axes:this.slot?.axes,levels:!!this.#scene.game?.play?.levels})
    if(plan.smooth)this.#predictor?.stepSmoothing(1/60)
    return plan.value
  }
  // Stop at the committed tick when the host is idle. A visible rewind
  // invalidates temporal history without publishing another gameplay event.
  align(){
    if(this.#closed)throw Error('Network peer closed')
    if(this.#input('align'))this.#restore()
    return this.game.tick()
  }
  actor(id,alpha=1){
    const pose=this.#call('actor',{id,alpha,owned:this.#predictor?.entityId,initialized:this.#predictor?.initialized})
    if(!pose?.predict)return pose
    const visual=this.#predictor.visualPose()
    return {translation:visual.at,rotation:visual.rotation}
  }
  close(){
    if(this.#closed)return
    this.#closed=true
    this.onupdate=null
    this.onroster=null
    this.#voip?.stop()
    this.#voip=null
    this.#rtc?.close()
    this.#rtc=null
    this.#transport?.close?.()
    this.#view?.close()
    this.#predictor?.free()
    releaseReplica(this.#binaryState)
    this.game.free()
    this.#verified.free()
    this.#pending.length=0
    this.#session.free()
    this.#recovered.clear()
  }
}
