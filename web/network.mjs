// The independent browser replica. This module is included only in network
// games and local developer listeners. Peers submit intent, never state.
import init,{Game} from './player.js'

const MEDIA_PATTERN=/^(interface\.pui|levels\.json|(levels\/[0-9a-f]{20}\/)?(world\.sky|background\.sky|scenery\.json|(scenery|materials|actors)\/[a-zA-Z0-9_.-]+\.(mesh|mat|act)))$/
const ASSET_PATTERN=/^(world\.json|orders\.psbc|player_bg\.wasm)$/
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

export class WebSocketTransport{
  #key=''
  #url
  #socket=null
  #opening=null
  #nextId=1
  #pending=new Map()
  #pings=new Map()
  #closed=false
  onpush=null
  onroster=null
  counters={transport:'ws',requests:0,sent:0,received:0,pushes:0,rosterPushes:0,mediaBytes:0,rttMs:null}
  constructor(key=null,options={}){
    if(key!==null&&key!=='')this.authorize(key)
    const raw=options.url||defaultWsUrl()
    let parsed
    try{parsed=new URL(raw,location.href)}catch{throw Error('Enter a valid ws:// or wss:// host URL.')}
    if(parsed.protocol==='http:')parsed.protocol='ws:'
    else if(parsed.protocol==='https:')parsed.protocol='wss:'
    if(!['ws:','wss:'].includes(parsed.protocol)||parsed.username||parsed.password)
      throw Error('Enter a valid ws:// or wss:// host URL.')
    this.#url=parsed.href
  }
  get url(){return this.#url}
  authorize(key){
    if(typeof key!=='string'||!INVITATION_PATTERN.test(key))throw Error('Enter the private invitation from your host.')
    this.#key=key
  }
  #failPending(reason,retryable=true){
    const err=Object.assign(Error(reason),{retryable})
    for(const entry of this.#pending.values()){
      clearTimeout(entry.timer)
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
    this.#opening=new Promise((resolve,reject)=>{
      let settled=false
      const ws=new WebSocket(this.#url)
      ws.binaryType='arraybuffer'
      const timer=setTimeout(()=>{
        if(settled)return
        settled=true
        this.#opening=null
        try{ws.close()}catch{}
        reject(Object.assign(Error('Timed out connecting to multiplayer host'),{retryable:true}))
      },10000)
      ws.addEventListener('open',()=>{
        if(settled)return
        settled=true
        clearTimeout(timer)
        this.#socket=ws
        this.#opening=null
        resolve(ws)
      })
      ws.addEventListener('error',()=>{
        if(!settled){
          settled=true
          clearTimeout(timer)
          this.#opening=null
          reject(Object.assign(Error('Could not connect to multiplayer host'),{retryable:true}))
        }
      })
      ws.addEventListener('close',()=>{
        if(this.#socket===ws)this.#socket=null
        if(!settled){
          settled=true
          clearTimeout(timer)
          this.#opening=null
          reject(Object.assign(Error('Host connection closed'),{retryable:true}))
        }
        this.#failPending('Host connection interrupted',!this.#closed)
      })
      ws.addEventListener('message',event=>this.#onMessage(event.data))
    })
    return this.#opening
  }
  #onMessage(data){
    if(data instanceof ArrayBuffer){
      this.counters.received+=data.byteLength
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
      if(frame.status>=200&&frame.status<300){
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
  async exchange(message){
    const ws=await this.#open()
    const id=this.#nextId++
    const wire=JSON.stringify({type:'req',id,invitation:this.#key,message})
    this.counters.requests++
    this.counters.sent+=new TextEncoder().encode(wire).length
    return new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>{
        this.#pending.delete(id)
        reject(Object.assign(Error('Host response timed out'),{retryable:true}))
      },10000)
      this.#pending.set(id,{resolve,reject,timer})
      try{ws.send(wire)}catch(cause){
        clearTimeout(timer)
        this.#pending.delete(id)
        reject(Object.assign(Error('Host connection interrupted',{cause}),{retryable:true}))
      }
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
    this.onroster=null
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
      ?new WebSocketTransport(null,{url:options.wsUrl})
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
    if(info.roster)this.roster=info.roster
  }
  get code(){return this.#code}
  get pushEnabled(){return Boolean(this.#transport&&'onroster' in this.#transport)}
  get traffic(){return this.#transport?.counters?{...this.#transport.counters}:null}
  async refresh(){
    if(this.#closed||!this.#transport)throw Error('Lobby closed')
    const info=await this.#transport.exchange({op:'lobby_info',code:this.#code})
    this.#applyInfo(info)
    return this.roster
  }
  async claim({seat,name,handshake}={}){
    if(this.#closed||!this.#transport)throw Error('Lobby closed')
    const payload={op:'lobby_claim',code:this.#code,handshake:handshake??this.handshake}
    if(seat!==undefined&&seat!==null)payload.seat=seat
    if(name)payload.name=name
    try{
      const res=await this.#transport.exchange(payload)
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
      const res=await this.#transport.exchange(payload)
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
  static async connect(invitation,handshake,options={}){
    const link=typeof invitation==='string'
      ?(options?.transport==='ws'||options?.wsUrl?new WebSocketTransport(invitation,{url:options.wsUrl}):new ReliableTransport(invitation))
      :invitation
    // Resolve the lightweight handshake before loading the player binary.
    const peer=new NetworkPeer()
    peer.#transport=link
    peer.onupdate=null
    const initial=await peer.#exchange({op:'sync',handshake})
    const fetchAsset=async(name,text=false)=>{
      if(options?.remoteAssets&&typeof link.asset==='function')return link.asset(name,text)
      try{return await load(name,text)}
      catch(e){
        if(typeof link.asset==='function')return link.asset(name,text)
        throw e
      }
    }
    const [world,code]=await Promise.all([fetchAsset('world.json',true),fetchAsset('orders.psbc')])
    if(options?.remoteAssets&&typeof link.asset==='function'){
      const wasmBytes=await link.asset('player_bg.wasm')
      await init({module_or_path:wasmBytes})
    }else{
      await init({module_or_path:new Request(new URL('player_bg.wasm',import.meta.url),{
        mode:'same-origin',redirect:'error',signal:AbortSignal.timeout(30000)
      })})
    }
    if(initial.protocol!=='engine-local-v1'||initial.handshake.tickRate!==60)throw Error('Unsupported peer protocol')
    peer.#verified=new Game(world,code)
    peer.game=new Game(world,code)
    peer.#scene=JSON.parse(world)
    peer.#controllers=Boolean(peer.#scene.game.play)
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
    peer.maxPrediction=initial.maxPrediction
    peer.roster=null
    peer.ready=false
    peer.onroster=null
    peer.corrections=[]
    peer.events=[]
    peer.eventGap=0
    peer.#apply(initial)
    peer.#previous=peer.#actors
    if(typeof link==='object'&&link&&'onpush' in link){
      link.onpush=snapshot=>peer.#onPush(snapshot)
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
    return peer
  }
  #updateRoster(roster){
    if(!roster)return
    this.roster=roster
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
  #onPush(snapshot){
    if(this.#closed||this.#disconnected)return
    this.#queue(async()=>{
      if(this.#closed||this.#disconnected)return
      if(snapshot.client!==this.client||snapshot.seat!==this.seat||
         snapshot.generation!==this.generation||snapshot.network!==this.network)return
      if(!snapshot.recording&&snapshot.to<=this.tick){
        this.serverTick=Math.max(this.serverTick,snapshot.serverTick??this.serverTick)
        this.clock=snapshot.clock??this.clock
        this.status=snapshot.status??this.status
        this.onupdate?.(snapshot)
        return
      }
      if(!snapshot.recording&&snapshot.from>this.tick){
        // Dropped push under backpressure: fall back cleanly to an ordered sync.
        const fresh=await this.#exchange({op:'sync',after:this.tick,handshake:this.handshake})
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
  get confirmedEnded(){return this.#verified.ended()}
  get confirmedHUD(){return JSON.parse(this.#verified.hud())}
  get controller(){return this.#controllers}
  get description(){
    const cameras={}
    const visible=this.#scene.game.play?.levels?new Set(JSON.parse(this.game.levelHeader()).ids):null
    for(const {id,components} of this.#scene.scene.entities){
      if(components.Camera&&(!visible||visible.has(id)))cameras[id]={eye:components.Transform.translation,target:components.Camera.target,fov:components.Camera.fov}
    }
    const {name,description,id,armies,play}=this.#scene.game
    return structuredClone({name,description,id,armies,cameras,controls:play?.controls,audio:play?.audio,plugins:play?.plugins&&Object.fromEntries(Object.entries(play.plugins).filter(([,p])=>p.manifest?.dsp).map(([id,p])=>[id,{manifest:{dsp:p.manifest.dsp},grants:p.grants}]))})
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
      return this.#transport.exchange(frozen)
    }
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
  get tick(){return this.#verified.tick()}
  get digest(){return this.#verified.digest()}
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
  #apply(snapshot){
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
    this.ack=snapshot.ack
    this.sequence=snapshot.next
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
    if(snapshot.recording||mismatch!==undefined||this.game.tick()<this.tick){
      const repair=snapshot.recording?snapshot:{from:startTick,commits:appliedCommits}
      this.#restore(repair,baseline)
      if(mismatch!==undefined)this.corrections.push({firstTick:mismatch,restoreTick:this.tick,from:head,ack:this.ack})
      this.predict(head)
    }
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
      const packet=await this.#exchange({op:'sync',after:this.tick,handshake:this.handshake})
      if(this.#closed)throw Error('Network peer closed')
      this.#lastRequested=0
      this.#disconnected=false
      try{this.#apply(packet)}catch(error){this.#disconnected=true;throw error}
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
      const packet=await this.#exchange({op:'sync',after:this.tick,handshake:this.handshake})
      if(this.#closed)throw Error('Network peer closed')
      this.slot=packet.slot
      this.ownership=packet.ownership
      this.status=packet.status
      this.maxPrediction=packet.maxPrediction
      this.sequence=packet.next
      this.ack=packet.ack
      this.#lastRequested=0
      this.#apply(packet)
      if(res.roster&&!packet.roster)this.#updateRoster(res.roster)
      return {client:this.client,name:this.name,seat:this.seat,generation:this.generation,slot:this.slot,roster:this.roster}
    })
  }
  sync(){
    return this.#queue(async()=>{
      if(this.#disconnected)throw Error('Reconnect this seat first.')
      const update=await this.#exchange({op:'sync',after:this.tick,handshake:this.handshake})
      if(this.#closed)throw Error('Network peer closed')
      this.#apply(update)
      return {client:this.client,tick:this.tick,digest:this.digest,predicted:this.game.digest(),
        predictedTick:this.game.tick(),serverTick:this.serverTick,status:this.status,ack:this.ack,clock:this.clock,
        corrections:this.corrections.length,pending:this.pending,retries:this.retries,events:this.events.length,eventOrigin:this.eventOrigin,eventGap:this.eventGap,traffic:this.traffic,reconciliation:this.reconciliation}
    })
  }
  async send(action,tick,condition){
    if(this.#closed)throw Error('Network peer closed')
    if(this.spectator)throw Error('Spectators cannot submit gameplay input.')
    if(this.#disconnected)throw Error('Reconnect this seat first.')
    if(tick!==undefined&&(!Number.isSafeInteger(tick)||tick<1))throw Error('Invalid input tick')
    const proposal={op:'input',tick,condition:structuredClone(condition),
      ...(this.#controllers?{input:structuredClone(action)}:{command:structuredClone(action)})}
    this.#pending.push(proposal)
    return this.#queue(async()=>{
      proposal.sequence=this.sequence
      try{
        if(this.#disconnected)throw Error('Reconnect this seat first.')
        const accepted=await this.#exchange(proposal)
        if(this.#closed)throw Error('Network peer closed')
        if(accepted.sequence!==proposal.sequence||!Number.isSafeInteger(accepted.requestedTick)||
           accepted.requestedTick<=this.#lastRequested||proposal.tick!==undefined&&accepted.requestedTick!==proposal.tick)
          throw Error('Invalid proposal receipt')
        proposal.tick=accepted.requestedTick
        this.sequence++
        this.#lastRequested=proposal.tick
        this.serverTick=Math.max(this.serverTick,accepted.tick)
        // A newly proposed action may fall inside an existing prediction.
        // Rewind only the speculative suffix and immediately replay it.
        if(proposal.tick<=this.game.tick()){
          const head=this.game.tick()
          this.#restore()
          this.predict(head)
        }
        return accepted
      }catch(error){
        if(!this.#closed){
          this.#pending=this.#pending.filter(p=>p!==proposal)
          const head=this.game.tick()
          this.#restore()
          this.predict(head)
        }
        throw error
      }
    })
  }
  predict(to){
    if(this.#closed)throw Error('Network peer closed')
    if(!Number.isSafeInteger(to)||to<0)throw Error('Invalid prediction tick')
    if(this.spectator||this.#disconnected)return this.game.tick()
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
    this.game.free()
    this.#verified.free()
    this.#pending.length=0
    this.#forecast.clear()
    this.#seen.clear()
  }
}
