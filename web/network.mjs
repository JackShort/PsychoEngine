// The independent browser replica. This module is included only in network
// games and local developer listeners. Peers submit intent, never state.
import init,{Game} from './player.js'

export class ReliableTransport{
  #key
  counters={requests:0,sent:0,received:0}
  constructor(key){this.authorize(key)}
  authorize(key){
    if(typeof key!=='string'||!/^peer_[a-f0-9]{32}$/.test(key))throw Error('Enter the private invitation from your host.')
    this.#key=key
  }
  async media(name){
    if(!/^(interface\.pui|levels\.json|(levels\/[0-9a-f]{20}\/)?(world\.sky|background\.sky|scenery\.json|(scenery|materials|actors)\/[a-zA-Z0-9_.-]+\.(mesh|mat|act)))$/.test(name))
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
      throw Error(reason?.message||'Peer disconnected or invitation expired')
    }
    return JSON.parse(text)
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
  static async connect(invitation,handshake){
    const link=typeof invitation==='string'?new ReliableTransport(invitation):invitation
    // Resolve the lightweight handshake before loading the player binary.
    const peer=new NetworkPeer()
    peer.#transport=link
    const initial=await peer.#exchange({op:'sync',handshake})
    const [world,code]=await Promise.all([load('world.json',true),load('orders.psbc')])
    await init({module_or_path:new Request(new URL('player_bg.wasm',import.meta.url),{
      mode:'same-origin',redirect:'error',signal:AbortSignal.timeout(30000)
    })})
    if(initial.protocol!=='engine-local-v1'||initial.handshake.tickRate!==60)throw Error('Unsupported peer protocol')
    peer.#verified=new Game(world,code)
    peer.game=new Game(world,code)
    peer.#scene=JSON.parse(world)
    peer.#controllers=Boolean(peer.#scene.game.play)
    peer.handshake=initial.handshake
    peer.client=initial.client
    peer.seat=initial.seat
    peer.slot=initial.slot
    peer.generation=initial.generation
    peer.network=initial.network
    peer.sequence=initial.next
    peer.maxPrediction=initial.maxPrediction
    peer.corrections=[]
    peer.events=[]
    peer.eventGap=0
    peer.#apply(initial)
    peer.#previous=peer.#actors
    return peer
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
    if(snapshot.client!==this.client||snapshot.seat!==this.seat||
       snapshot.generation!==this.generation||snapshot.network!==this.network)throw Error('The host returned a different seat or room.')
    const head=this.game.tick()
    let mismatch
    const baseline=snapshot.recording?null:this.digest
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
      if(snapshot.from!==this.tick)throw Error('Missing snapshot interval')
      // A normal host update often overtakes a short prediction by a tick
      // or two. Extend the intact visible simulation with those commands.
      // Replaying from tick zero here stalls long matches and resets GI.
      if(head===this.tick&&this.game.digest()!==baseline)mismatch=head
      for(const commit of snapshot.commits){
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
    if(snapshot.actors||snapshot.to!==snapshot.from){
      this.#previous=this.#actors
      this.#actors=snapshot.actors||{...this.#actors,...snapshot.changed}
      for(const id of snapshot.removed||[])delete this.#actors[id]
    }
    this.#pending=this.#pending.filter(p=>p.sequence==null||p.sequence>this.ack)
    if(snapshot.recording||mismatch!==undefined||this.game.tick()<this.tick){
      this.#restore(snapshot,baseline)
      if(mismatch!==undefined)this.corrections.push({firstTick:mismatch,restoreTick:this.tick,from:head,ack:this.ack})
      this.predict(head)
    }
  }
  // Keep the last verified game and its event cursor while the seat is
  // reserved. A new generation receives fresh credentials on return.
  disconnect(){
    return this.#queue(async()=>{
      if(this.#disconnected)throw Error('The seat is already reserved.')
      const info=await this.#exchange({op:'disconnect'})
      if(this.#closed)throw Error('Network peer closed')
      this.#disconnected=true
      this.#pending.length=0
      this.#restore()
      this.status='disconnected'
      return info
    })
  }
  reconnect(){
    return this.#queue(async()=>{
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
    if(this.#disconnected)return this.game.tick()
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
    this.#view?.close()
    this.game.free()
    this.#verified.free()
    this.#pending.length=0
    this.#forecast.clear()
    this.#seen.clear()
  }
}
