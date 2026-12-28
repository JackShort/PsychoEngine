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
// Canonical JSON + FIPS 180-4 SHA-256 (byte-identical to Venom hotpatch::HotPatch::compute_digest).
const SHA256_K=new Uint32Array([
  0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
  0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
  0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
  0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
  0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
  0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
  0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
  0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2
])
export function sha256Hex(input){
  const data=typeof input==='string'?new TextEncoder().encode(input):(input instanceof Uint8Array?input:new Uint8Array(input))
  const bitLen=data.length*8
  const paddedLen=Math.ceil((data.length+9)/64)*64
  const buf=new Uint8Array(paddedLen)
  buf.set(data)
  buf[data.length]=0x80
  const dv=new DataView(buf.buffer)
  dv.setUint32(paddedLen-8,Math.floor(bitLen/0x100000000),false)
  dv.setUint32(paddedLen-4,bitLen>>>0,false)
  let h0=0x6a09e667,h1=0xbb67ae85,h2=0x3c6ef372,h3=0xa54ff53a
  let h4=0x510e527f,h5=0x9b05688c,h6=0x1f83d9ab,h7=0x5be0cd19
  const w=new Uint32Array(64)
  for(let off=0;off<paddedLen;off+=64){
    for(let i=0;i<16;i++)w[i]=dv.getUint32(off+i*4,false)
    for(let i=16;i<64;i++){
      const s0=((w[i-15]>>>7)|(w[i-15]<<25))^((w[i-15]>>>18)|(w[i-15]<<14))^(w[i-15]>>>3)
      const s1=((w[i-2]>>>17)|(w[i-2]<<15))^((w[i-2]>>>19)|(w[i-2]<<13))^(w[i-2]>>>10)
      w[i]=(w[i-16]+s0+w[i-7]+s1)>>>0
    }
    let a=h0,b=h1,c=h2,d=h3,e=h4,f=h5,g=h6,h=h7
    for(let i=0;i<64;i++){
      const S1=((e>>>6)|(e<<26))^((e>>>11)|(e<<21))^((e>>>25)|(e<<7))
      const ch=(e&f)^((~e)&g)
      const t1=(h+S1+ch+SHA256_K[i]+w[i])>>>0
      const S0=((a>>>2)|(a<<30))^((a>>>13)|(a<<19))^((a>>>22)|(a<<10))
      const maj=(a&b)^(a&c)^(b&c)
      const t2=(S0+maj)>>>0
      h=g;g=f;f=e;e=(d+t1)>>>0;d=c;c=b;b=a;a=(t1+t2)>>>0
    }
    h0=(h0+a)>>>0;h1=(h1+b)>>>0;h2=(h2+c)>>>0;h3=(h3+d)>>>0
    h4=(h4+e)>>>0;h5=(h5+f)>>>0;h6=(h6+g)>>>0;h7=(h7+h)>>>0
  }
  return [h0,h1,h2,h3,h4,h5,h6,h7].map(v=>v.toString(16).padStart(8,'0')).join('')
}
export function canonicalJson(value){
  if(value===null||value===undefined)return 'null'
  if(typeof value==='boolean')return value?'true':'false'
  if(typeof value==='number'){
    if(!Number.isFinite(value))return '0'
    if(Object.is(value,-0))return '0'
    return JSON.stringify(value)
  }
  if(typeof value==='string')return JSON.stringify(value)
  if(Array.isArray(value))return '['+value.map(v=>canonicalJson(v)).join(',')+']'
  if(typeof value==='object'){
    const keys=Object.keys(value).sort()
    return '{'+keys.map(k=>JSON.stringify(k)+':'+canonicalJson(value[k])).join(',')+'}'
  }
  return 'null'
}
export function computeHotPatchDigest(patch){
  const payload={
    patchId:patch.patchId,
    version:patch.version,
    applyTick:patch.applyTick,
    scriptSha256:patch.scriptSha256??null,
    tuning:patch.tuning&&typeof patch.tuning==='object'?patch.tuning:{},
    tables:patch.tables&&typeof patch.tables==='object'?patch.tables:{}
  }
  return sha256Hex(canonicalJson(payload))
}
export function verifyHotPatchDigest(patch){
  if(!patch||typeof patch.patchId!=='string'||!Number.isSafeInteger(patch.version)||!Number.isSafeInteger(patch.applyTick))
    return {ok:false,reason:'malformed_patch',expected:'',actual:String(patch?.digest??'')}
  if(typeof patch.digest!=='string'||patch.digest.length!==64)
    return {ok:false,reason:'missing_digest',expected:'',actual:String(patch.digest??'')}
  const expected=computeHotPatchDigest(patch)
  if(expected!==patch.digest)
    return {ok:false,reason:'digest_mismatch',expected,actual:patch.digest}
  return {ok:true,expected,actual:patch.digest}
}
function clampAxis(v){
  const n=Number(v)
  return Number.isFinite(n)?Math.max(-1,Math.min(1,n)):0
}
function clonePose(pose){
  return {
    at:[Number(pose?.at?.[0])||0,Number(pose?.at?.[1])||0,Number(pose?.at?.[2])||0],
    rotation:Array.isArray(pose?.rotation)&&pose.rotation.length===4?[...pose.rotation]:[0,0,0,1],
    vel:Array.isArray(pose?.vel)&&pose.vel.length===3?[...pose.vel]:[0,0,0],
    grounded:typeof pose?.grounded==='boolean'?pose.grounded:undefined
  }
}
function defaultKinematicStep(pose,input,dt,cfg){
  const p=[pose.at[0],pose.at[1],pose.at[2]]
  const v=[pose.vel[0],pose.vel[1],pose.vel[2]]
  const rot=[...pose.rotation]
  const ix=clampAxis(input?.moveX??input?.x??0)
  const iz=clampAxis(input?.moveZ??input?.z??input?.moveY??0)
  const sprint=Math.max(0,clampAxis(input?.sprint??input?.boost??0))
  const speedMult=1+0.5*sprint
  v[0]=ix*cfg.moveSpeed*speedMult
  v[2]=iz*cfg.strafeSpeed*speedMult
  const jump=Number(input?.jump??0)
  const onGround=pose.grounded??(p[1]<=cfg.groundY+1e-4)
  if(jump>0&&onGround&&v[1]<=0)v[1]=cfg.jumpSpeed
  if(!onGround||v[1]>0)v[1]+=cfg.gravity*dt
  p[0]+=v[0]*dt
  p[1]+=v[1]*dt
  p[2]+=v[2]*dt
  let grounded=false
  if(p[1]<=cfg.groundY){
    p[1]=cfg.groundY
    v[1]=0
    grounded=true
  }
  return {at:p,rotation:rot,vel:v,grounded}
}
function resolveCollider(options){
  if(typeof options?.collider==='function')return options.collider
  if(typeof options?.collider?.predictMove==='function'){
    return req=>options.collider.predictMove(req)
  }
  const game=options?.game
  if(game&&typeof game.predictMove==='function'){
    return req=>{
      const raw=game.predictMove(JSON.stringify(req))
      return typeof raw==='string'?JSON.parse(raw):raw
    }
  }
  if(game&&typeof game.predict_move==='function'){
    return req=>{
      const raw=game.predict_move(JSON.stringify(req))
      return typeof raw==='string'?JSON.parse(raw):raw
    }
  }
  return null
}
function collisionKinematicStep(pose,input,dt,cfg){
  const p=[pose.at[0],pose.at[1],pose.at[2]]
  const v=[pose.vel[0],pose.vel[1],pose.vel[2]]
  const rot=[...pose.rotation]
  const ix=clampAxis(input?.moveX??input?.x??0)
  const iz=clampAxis(input?.moveZ??input?.z??input?.moveY??0)
  const sprint=Math.max(0,clampAxis(input?.sprint??input?.boost??0))
  const speedMult=1+0.5*sprint
  v[0]=ix*cfg.moveSpeed*speedMult
  v[2]=iz*cfg.strafeSpeed*speedMult
  const jump=Number(input?.jump??0)
  const onGround=pose.grounded??(p[1]<=cfg.groundY+1e-4)
  if(jump>0&&onGround&&v[1]<=0){
    v[1]=cfg.jumpSpeed
  }else if(!onGround||v[1]>0){
    v[1]+=cfg.gravity*dt
  }else{
    // Small downward probe velocity keeps grounded contact across slopes/stairs.
    v[1]=Math.min(v[1],-0.05)
  }
  const disp=[v[0]*dt,v[1]*dt,v[2]*dt]
  const req={
    translation:p,
    rotation:rot,
    displacement:disp,
    staticOnly:cfg.staticOnly,
    ...(cfg.entityId&&{entityId:cfg.entityId}),
    ...(Number.isFinite(cfg.radius)&&{radius:cfg.radius}),
    ...(Number.isFinite(cfg.halfHeight)&&{halfHeight:cfg.halfHeight}),
    ...(Number.isFinite(cfg.stepHeight)&&{stepHeight:cfg.stepHeight}),
    ...(Number.isFinite(cfg.snapDistance)&&{snapDistance:cfg.snapDistance}),
    ...(Number.isFinite(cfg.maxSlopeDegrees)&&{maxSlopeDegrees:cfg.maxSlopeDegrees}),
  }
  const moved=cfg.collider(req)
  if(!moved||!Array.isArray(moved.translation)||moved.translation.length!==3){
    return defaultKinematicStep(pose,input,dt,cfg)
  }
  const nextP=[
    Number(moved.translation[0])||0,
    Number(moved.translation[1])||0,
    Number(moved.translation[2])||0,
  ]
  const grounded=Boolean(moved.grounded)
  if(grounded&&v[1]<0)v[1]=0
  if(moved.blocked&&Array.isArray(moved.hits)){
    for(const h of moved.hits){
      const n=h?.normal
      if(!Array.isArray(n)||n.length!==3)continue
      const dot=v[0]*n[0]+v[1]*n[1]+v[2]*n[2]
      if(dot<0){
        v[0]-=dot*n[0]
        v[1]-=dot*n[1]
        v[2]-=dot*n[2]
      }
    }
  }
  return {at:nextP,rotation:rot,vel:v,grounded}
}
// Client-side prediction & server reconciliation engine for `mode: "projected"`.
// Maintains a bounded ring buffer of unacknowledged inputs, advances local visual
// motion immediately at zero latency, reconciles against authoritative projected
// deltas carrying `ackSeq`, replays unacked inputs on misprediction, and smoothly
// damps small visual error offsets instead of hard-teleporting.
export class ProjectedPredictor{
  #cfg
  #ring=[]
  #predicted=clonePose(null)
  #errorOffset=[0,0,0]
  #lastAckSeq=0
  #reconciliations=0
  #mispredictions=0
  #maxErrorM=0
  #collisionSteps=0
  #initialized=false
  constructor(options={}){
    const tickRate=Number.isFinite(options.tickRate)&&options.tickRate>0?options.tickRate:60
    const halfLifeMs=Number.isFinite(options.smoothingHalfLifeMs)&&options.smoothingHalfLifeMs>0?options.smoothingHalfLifeMs:60
    const collider=options.collision===false?null:resolveCollider(options)
    this.#cfg={
      maxPending:Number.isSafeInteger(options.maxPending)&&options.maxPending>0?Math.min(options.maxPending,1024):128,
      tickRate,
      dt:1/tickRate,
      moveSpeed:Number.isFinite(options.moveSpeed)?options.moveSpeed:6.0,
      strafeSpeed:Number.isFinite(options.strafeSpeed)?options.strafeSpeed:(Number.isFinite(options.moveSpeed)?options.moveSpeed:6.0),
      jumpSpeed:Number.isFinite(options.jumpSpeed)?options.jumpSpeed:6.5,
      gravity:Number.isFinite(options.gravity)?options.gravity:-18.0,
      groundY:Number.isFinite(options.groundY)?options.groundY:0.0,
      epsilon:Number.isFinite(options.epsilon)&&options.epsilon>=0?options.epsilon:0.01,
      snapThreshold:Number.isFinite(options.snapThreshold)&&options.snapThreshold>0?options.snapThreshold:2.5,
      smoothingRate:Number.isFinite(options.smoothingRate)&&options.smoothingRate>0?options.smoothingRate:(Math.LN2/(halfLifeMs/1000)),
      entityId:typeof options.entityId==='string'?options.entityId:null,
      stepFn:typeof options.stepFn==='function'?options.stepFn:null,
      collider,
      staticOnly:options.staticOnly!==false,
      radius:Number.isFinite(options.radius)?options.radius:undefined,
      halfHeight:Number.isFinite(options.halfHeight)?options.halfHeight:undefined,
      stepHeight:Number.isFinite(options.stepHeight)?options.stepHeight:undefined,
      snapDistance:Number.isFinite(options.snapDistance)?options.snapDistance:undefined,
      maxSlopeDegrees:Number.isFinite(options.maxSlopeDegrees)?options.maxSlopeDegrees:undefined,
    }
  }
  get entityId(){return this.#cfg.entityId}
  set entityId(id){this.#cfg.entityId=id||null}
  get initialized(){return this.#initialized}
  get predictedPose(){return clonePose(this.#predicted)}
  get errorOffset(){return [...this.#errorOffset]}
  get pendingBuffer(){return this.#ring.map(e=>({seq:e.seq,tick:e.tick,dt:e.dt,input:structuredClone(e.input),predictedPose:clonePose(e.predictedPose)}))}
  pendingFrom(minSeq){
    return this.#ring.filter(e=>e.seq>=minSeq).map(e=>({seq:e.seq,tick:e.tick,dt:e.dt,input:structuredClone(e.input)}))
  }
  #step(pose,input,dt){
    if(this.#cfg.stepFn)return clonePose(this.#cfg.stepFn(clonePose(pose),input,dt,this.#cfg))
    if(this.#cfg.collider){
      try{
        this.#collisionSteps++
        return clonePose(collisionKinematicStep(pose,input,dt,this.#cfg))
      }catch{
        return defaultKinematicStep(pose,input,dt,this.#cfg)
      }
    }
    return defaultKinematicStep(pose,input,dt,this.#cfg)
  }
  reset(pose,ackSeq=0,{preserveVisualOffset=false}={}){
    const prevVis=this.#initialized?this.visualPose():null
    this.#predicted=clonePose(pose)
    this.#lastAckSeq=Math.max(0,Number(ackSeq)||0)
    this.#ring=this.#ring.filter(e=>e.seq>this.#lastAckSeq)
    if(preserveVisualOffset&&prevVis){
      const d=[prevVis.at[0]-this.#predicted.at[0],prevVis.at[1]-this.#predicted.at[1],prevVis.at[2]-this.#predicted.at[2]]
      const mag=Math.hypot(d[0],d[1],d[2])
      this.#errorOffset=mag<=this.#cfg.snapThreshold?d:[0,0,0]
    }else{
      this.#errorOffset=[0,0,0]
    }
    this.#initialized=true
    return this.visualPose()
  }
  recordInput(seq,tick,input,dt=this.#cfg.dt){
    const stepDt=Number.isFinite(dt)&&dt>0?dt:this.#cfg.dt
    this.#initialized=true
    this.#predicted=this.#step(this.#predicted,input??{},stepDt)
    const entry={seq,tick,dt:stepDt,input:structuredClone(input??{}),predictedPose:clonePose(this.#predicted)}
    const existingIdx=this.#ring.findIndex(e=>e.seq===seq)
    if(existingIdx>=0)this.#ring[existingIdx]=entry
    else this.#ring.push(entry)
    if(this.#ring.length>this.#cfg.maxPending){
      this.#ring.splice(0,this.#ring.length-this.#cfg.maxPending)
    }
    return this.visualPose()
  }
  reconcile(authoritativePose,ackSeq,{force=false}={}){
    const ack=Math.max(0,Number(ackSeq)||0)
    if(!force&&this.#initialized&&ack<this.#lastAckSeq){
      return {reconciled:false,mispredicted:false,errorM:0,visual:this.visualPose()}
    }
    const auth=clonePose(authoritativePose)
    if(!this.#initialized){
      this.reset(auth,ack)
      this.#reconciliations++
      return {reconciled:true,mispredicted:false,errorM:0,visual:this.visualPose()}
    }
    const prevVisual=this.visualPose()
    let predictedAtAck=null
    let dropCount=0
    for(let i=0;i<this.#ring.length;i++){
      if(this.#ring[i].seq<=ack){
        if(this.#ring[i].seq===ack)predictedAtAck=this.#ring[i].predictedPose
        dropCount=i+1
      }else break
    }
    if(dropCount>0)this.#ring.splice(0,dropCount)
    this.#lastAckSeq=force?ack:Math.max(this.#lastAckSeq,ack)
    this.#reconciliations++

    const compareTarget=predictedAtAck??(this.#ring.length===0?this.#predicted:null)
    let err=0
    if(compareTarget){
      err=Math.hypot(
        auth.at[0]-compareTarget.at[0],
        auth.at[1]-compareTarget.at[1],
        auth.at[2]-compareTarget.at[2]
      )
    }else{
      // Auth acked a sequence older than the ring buffer (or unknown): replay from auth to measure drift.
      let probe=clonePose(auth)
      for(const item of this.#ring)probe=this.#step(probe,item.input,item.dt)
      err=Math.hypot(
        probe.at[0]-this.#predicted.at[0],
        probe.at[1]-this.#predicted.at[1],
        probe.at[2]-this.#predicted.at[2]
      )
    }
    if(err>this.#maxErrorM)this.#maxErrorM=err

    let mispredicted=false
    if(err>this.#cfg.epsilon){
      mispredicted=true
      this.#mispredictions++
      let replayed=clonePose(auth)
      for(const item of this.#ring){
        replayed=this.#step(replayed,item.input,item.dt)
        item.predictedPose=clonePose(replayed)
      }
      this.#predicted=replayed
      const d=[prevVisual.at[0]-replayed.at[0],prevVisual.at[1]-replayed.at[1],prevVisual.at[2]-replayed.at[2]]
      const dMag=Math.hypot(d[0],d[1],d[2])
      this.#errorOffset=dMag>this.#cfg.snapThreshold?[0,0,0]:d
    }else if(this.#ring.length===0){
      this.#predicted=auth
    }
    return {reconciled:true,mispredicted,errorM:err,visual:this.visualPose()}
  }
  stepSmoothing(dt=this.#cfg.dt){
    const stepDt=Number.isFinite(dt)&&dt>0?dt:0
    if(stepDt>0){
      const decay=Math.exp(-this.#cfg.smoothingRate*stepDt)
      this.#errorOffset[0]*=decay
      this.#errorOffset[1]*=decay
      this.#errorOffset[2]*=decay
      if(Math.hypot(this.#errorOffset[0],this.#errorOffset[1],this.#errorOffset[2])<1e-4){
        this.#errorOffset=[0,0,0]
      }
    }
    return this.visualPose()
  }
  visualPose(){
    return {
      at:[
        this.#predicted.at[0]+this.#errorOffset[0],
        this.#predicted.at[1]+this.#errorOffset[1],
        this.#predicted.at[2]+this.#errorOffset[2]
      ],
      rotation:[...this.#predicted.rotation]
    }
  }
  get telemetry(){
    return {
      pendingInputs:this.#ring.length,
      lastAckSeq:this.#lastAckSeq,
      reconciliations:this.#reconciliations,
      mispredictions:this.#mispredictions,
      collisionSteps:this.#collisionSteps,
      collisionEnabled:Boolean(this.#cfg.collider),
      maxErrorM:Math.round(this.#maxErrorM*10000)/10000,
      smoothingOffsetM:Math.round(Math.hypot(this.#errorOffset[0],this.#errorOffset[1],this.#errorOffset[2])*10000)/10000
    }
  }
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
// Datagrams. A frame is the same JSON text the WebSocket carries, split over
// at most 64 datagrams: a magic byte, a frame number, this datagram's
// index and the count, then a slice of the frame. Nothing is sent again.
const DATAGRAM_MAGIC=0xD1
const DATAGRAM_HEADER=7
const DATAGRAM_CHUNK=1000
const DATAGRAM_FRAGMENTS=64
function splitFrame(id,bytes,chunk=DATAGRAM_CHUNK){
  if(!bytes.length||bytes.length>chunk*DATAGRAM_FRAGMENTS)return null
  const count=Math.ceil(bytes.length/chunk)
  const parts=[]
  for(let index=0;index<count;index++){
    const body=bytes.subarray(index*chunk,(index+1)*chunk)
    const part=new Uint8Array(DATAGRAM_HEADER+body.length)
    part[0]=DATAGRAM_MAGIC
    new DataView(part.buffer).setUint32(1,id,false)
    part[5]=index
    part[6]=count
    part.set(body,DATAGRAM_HEADER)
    parts.push(part)
  }
  return parts
}
// Puts frames back together from datagrams that arrive in any order, more
// than once or not at all. It holds at most 64 unfinished frames.
class Reassembly{
  #partial=new Map()
  #done=[]
  accept(datagram){
    if(datagram.length<=DATAGRAM_HEADER||datagram[0]!==DATAGRAM_MAGIC)return null
    const id=new DataView(datagram.buffer,datagram.byteOffset,datagram.byteLength).getUint32(1,false)
    const index=datagram[5],count=datagram[6]
    if(!count||count>DATAGRAM_FRAGMENTS||index>=count||this.#done.includes(id))return null
    const body=datagram.subarray(DATAGRAM_HEADER)
    if(count===1)return this.#finish(id,[body])
    let entry=this.#partial.get(id)
    if(!entry){
      if(this.#partial.size===64)this.#partial.delete(this.#partial.keys().next().value)
      entry={parts:new Array(count).fill(null),missing:count}
      this.#partial.set(id,entry)
    }
    if(entry.parts.length!==count||entry.parts[index])return null
    entry.parts[index]=body.slice()
    if(--entry.missing)return null
    this.#partial.delete(id)
    return this.#finish(id,entry.parts)
  }
  #finish(id,parts){
    if(this.#done.push(id)>64)this.#done.shift()
    const whole=new Uint8Array(parts.reduce((n,p)=>n+p.length,0))
    let at=0
    for(const part of parts){whole.set(part,at);at+=part.length}
    return whole
  }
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
// Compact 0xB1 binary delta wire codec decoder (exact parity with Venom network/codec).
const BINARY_DELTA_MAGIC=0xB1
const BINARY_DELTA_VERSION=1
const FLAG_BASELINE=1<<0
const FLAG_STATE=1<<1
const FLAG_EVENTS=1<<2
const FLAG_CLOCK=1<<3
const FLAG_COMMITS=1<<4
const FLAG_REWOUND=1<<5
const FLAG_PROJECTED=1<<6
const FLAG_ACK_SEQ=1<<7
const BIT_POS=1<<0
const BIT_ROT=1<<1
const BIT_SCALE=1<<2
const BIT_VIS=1<<3
const BIT_ANIM=1<<4
const BIT_STYLE=1<<5
const BIT_PARENT=1<<6
const BIT_COMPONENTS=1<<7
const BIT_POS_DELTA=1<<8

function unpackQuatSmallestThree(bits){
  const largest=(bits>>>30)&3
  const invSqrt2=Math.SQRT1_2
  const dec=u=>((u/1023)*2-1)*invSqrt2
  const lanes=[dec((bits>>>20)&0x3FF),dec((bits>>>10)&0x3FF),dec(bits&0x3FF)]
  const out=[0,0,0,0]
  let src=0,sumSq=0
  for(let i=0;i<4;i++){
    if(i!==largest){
      const v=lanes[src++]
      out[i]=v
      sumSq+=v*v
    }
  }
  out[largest]=Math.sqrt(Math.max(0,1-sumSq))
  const len=Math.hypot(...out)||1
  return out.map(v=>v/len)
}

function writeTrsMat4(dst,off,px,py,pz,q,sx,sy,sz){
  const [x,y,z,w]=q
  const x2=x+x,y2=y+y,z2=z+z
  const xx=x*x2,xy=x*y2,xz=x*z2
  const yy=y*y2,yz=y*z2,zz=z*z2
  const wx=w*x2,wy=w*y2,wz=w*z2
  dst[off+0]=(1-(yy+zz))*sx; dst[off+1]=(xy+wz)*sx;     dst[off+2]=(xz-wy)*sx;     dst[off+3]=0
  dst[off+4]=(xy-wz)*sy;     dst[off+5]=(1-(xx+zz))*sy; dst[off+6]=(yz+wx)*sy;     dst[off+7]=0
  dst[off+8]=(xz+wy)*sz;     dst[off+9]=(yz-wx)*sz;     dst[off+10]=(1-(xx+yy))*sz;dst[off+11]=0
  dst[off+12]=px;            dst[off+13]=py;            dst[off+14]=pz;            dst[off+15]=1
}

export function decodeProjectedPieces(raw){
  if(!raw||typeof raw!=='object')return null
  const count=raw.n|0
  if(count<=0||count>4096)return null
  const joints=new Float32Array(count*16)
  for(let i=0;i<count;i++){
    const o=i*16
    joints[o]=1;joints[o+5]=1;joints[o+10]=1;joints[o+15]=1
  }
  if(Array.isArray(raw.z)){
    for(const idx of raw.z){
      if(idx>=0&&idx<count)joints.fill(0,idx*16,idx*16+16)
    }
  }
  if(Array.isArray(raw.m)){
    for(const row of raw.m){
      const idx=row[0]|0
      if(idx<0||idx>=count)continue
      writeTrsMat4(joints,idx*16,row[1]/1000,row[2]/1000,row[3]/1000,unpackQuatSmallestThree(row[4]>>>0),1,1,1)
    }
  }
  if(Array.isArray(raw.s)){
    for(const row of raw.s){
      const idx=row[0]|0
      if(idx<0||idx>=count)continue
      writeTrsMat4(joints,idx*16,row[1]/1000,row[2]/1000,row[3]/1000,unpackQuatSmallestThree(row[4]>>>0),row[5]/1000,row[6]/1000,row[7]/1000)
    }
  }
  return {version:raw.v??0,count,joints}
}

export function decodeBinaryDelta(input,state){
  const bytes=input instanceof Uint8Array?input:new Uint8Array(input)
  if(bytes.length<3||bytes[0]!==BINARY_DELTA_MAGIC||bytes[1]!==BINARY_DELTA_VERSION)
    throw Error('Unsupported 0xB1 binary delta header')
  const view=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength)
  const decoder=new TextDecoder()
  const names=state?.names??null
  const baselines=state?.baselines??null
  const nextNames=new Map(names??[])
  const nextBaselines=new Map()
  let pos=3
  const readUvarint=()=>{
    let out=0,mult=1
    for(let i=0;i<10;i++){
      if(pos>=bytes.length)throw Error('Truncated varint in 0xB1 delta')
      const b=bytes[pos++]
      out+=(b&0x7F)*mult
      if((b&0x80)===0)return out
      mult*=128
    }
    throw Error('Varint overflow in 0xB1 delta')
  }
  const readIvarint=()=>{
    const u=readUvarint()>>>0
    return ((u>>>1)^-(u&1))|0
  }
  const readBytes=()=>{
    const len=readUvarint()
    if(pos+len>bytes.length)throw Error('Truncated slice in 0xB1 delta')
    const slice=bytes.subarray(pos,pos+len)
    pos+=len
    return slice
  }
  const readStr=()=>decoder.decode(readBytes())
  const readDigest=()=>{
    if(pos>=bytes.length)throw Error('Truncated digest length')
    const len=bytes[pos++]
    if(pos+len>bytes.length)throw Error('Truncated digest bytes')
    const slice=bytes.subarray(pos,pos+len)
    pos+=len
    if(len===32){
      let hex=''
      for(let i=0;i<32;i++)hex+=slice[i].toString(16).padStart(2,'0')
      return hex
    }
    return decoder.decode(slice)
  }
  const flags=bytes[2]
  const baseline=Boolean(flags&FLAG_BASELINE)
  const rewound=Boolean(flags&FLAG_REWOUND)
  const projected=Boolean(flags&FLAG_PROJECTED)
  const from=readUvarint()
  const to=readUvarint()
  const serverTick=readUvarint()
  const ack=readUvarint()
  const next=readUvarint()
  if(pos>=bytes.length)throw Error('Truncated seat byte')
  const seatByte=bytes[pos++]
  const seat=seatByte===255?null:seatByte
  const generation=readUvarint()
  const digest=readDigest()

  const nameCount=readUvarint()
  for(let i=0;i<nameCount;i++){
    const netId=readUvarint()
    const name=readStr()
    nextNames.set(netId,name)
  }

  if(!baseline&&baselines){
    for(const [k,v] of baselines)nextBaselines.set(k,v)
  }
  const entityCount=readUvarint()
  const entities=[]
  for(let i=0;i<entityCount;i++){
    const netId=readUvarint()
    const mask=readUvarint()
    const prev=nextBaselines.get(netId)||{
      qpos:[0,0,0],at:[0,0,0],rotation:[0,0,0,1],scale:[1,1,1],
      visible:true,clip:'',seconds:0,tint:[1,1,1],emission:1,opacity:1,parentNetId:0,components:{}
    }
    const cur={
      qpos:[...prev.qpos],at:[...prev.at],rotation:[...prev.rotation],scale:[...prev.scale],
      visible:prev.visible,clip:prev.clip,seconds:prev.seconds,tint:[...prev.tint],
      emission:prev.emission,opacity:prev.opacity,parentNetId:prev.parentNetId,
      components:{...prev.components}
    }
    if(mask&BIT_POS){
      const x=readIvarint(),y=readIvarint(),z=readIvarint()
      if(mask&BIT_POS_DELTA){
        cur.qpos=[(prev.qpos[0]+x)|0,(prev.qpos[1]+y)|0,(prev.qpos[2]+z)|0]
      }else{
        cur.qpos=[x,y,z]
      }
      cur.at=[cur.qpos[0]/1000,cur.qpos[1]/1000,cur.qpos[2]/1000]
    }
    if(mask&BIT_ROT){
      if(pos+4>bytes.length)throw Error('Truncated quaternion')
      const bits=view.getUint32(pos,true)
      pos+=4
      cur.rotation=unpackQuatSmallestThree(bits)
    }
    if(mask&BIT_SCALE){
      cur.scale=[readIvarint()/1000,readIvarint()/1000,readIvarint()/1000]
    }
    if(mask&BIT_VIS){
      if(pos>=bytes.length)throw Error('Truncated visibility')
      cur.visible=bytes[pos++]!==0
    }
    if(mask&BIT_ANIM){
      cur.clip=readStr()
      cur.seconds=readUvarint()/1000
    }
    if(mask&BIT_STYLE){
      if(pos+3>bytes.length)throw Error('Truncated tint')
      cur.tint=[bytes[pos]/255,bytes[pos+1]/255,bytes[pos+2]/255]
      pos+=3
      cur.emission=readUvarint()/256
      if(pos>=bytes.length)throw Error('Truncated opacity')
      cur.opacity=bytes[pos++]/255
    }
    if(mask&BIT_PARENT){
      cur.parentNetId=readUvarint()
    }
    if(mask&BIT_COMPONENTS){
      cur.components=JSON.parse(readStr())
    }
    nextBaselines.set(netId,cur)
    const id=nextNames.get(netId)||('#'+netId)
    const parent=cur.parentNetId?(nextNames.get(cur.parentNetId)||null):null
    const pieces=cur.components?._pieces?decodeProjectedPieces(cur.components._pieces):null
    entities.push({
      id,netId,parent,at:cur.at,rotation:cur.rotation,scale:cur.scale,visible:cur.visible,
      clip:cur.clip||null,seconds:cur.seconds,tint:cur.tint,emission:cur.emission,
      opacity:cur.opacity,components:cur.components,...(pieces?{pieces}:{})
    })
  }

  const removedCount=readUvarint()
  const removed=[]
  for(let i=0;i<removedCount;i++){
    const netId=readUvarint()
    nextBaselines.delete(netId)
    const name=nextNames.get(netId)
    if(name)removed.push(name)
  }

  const stateJson=(flags&FLAG_STATE)?JSON.parse(readStr()):undefined
  const events=[]
  if(flags&FLAG_EVENTS){
    const count=readUvarint()
    for(let i=0;i<count;i++){
      events.push({tick:readUvarint(),id:readStr(),kind:readStr(),detail:readStr()})
    }
  }
  const clock=(flags&FLAG_CLOCK)?JSON.parse(readStr()):undefined
  const commits=[]
  if(flags&FLAG_COMMITS){
    const count=readUvarint()
    for(let i=0;i<count;i++){
      const tick=readUvarint()
      const cDigest=readDigest()
      const cmdCount=readUvarint()
      const commands=[]
      for(let j=0;j<cmdCount;j++)commands.push(readStr())
      const evCount=readUvarint()
      const evIds=[]
      for(let j=0;j<evCount;j++)evIds.push(readStr())
      commits.push({tick,digest:cDigest,commands,events:evIds})
    }
  }
  let ackSeq,ackTick
  if(flags&FLAG_ACK_SEQ){
    ackSeq=readUvarint()
    ackTick=readUvarint()
  }
  // Commit staged decoder state only after the entire frame parses cleanly, so
  // truncated or corrupt datagrams never wipe or half-mutate client baselines.
  if(names){
    names.clear()
    for(const [k,v] of nextNames)names.set(k,v)
  }
  if(baselines){
    baselines.clear()
    for(const [k,v] of nextBaselines)baselines.set(k,v)
  }
  return {
    binary:true,mode:projected?'projected':'lockstep',projected,baseline,rewound,
    from,to,serverTick,ack,next,seat,generation,digest,entities,removed,
    ...(ackSeq!==undefined?{ackSeq,lastAckSeq:ackSeq,ackTick}:{}),
    ...(stateJson!==undefined?{state:stateJson}:{}),
    ...(events.length?{events}:{}),
    ...(clock!==undefined?{clock}:{}),
    ...(commits.length?{commits}:{})
  }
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
        if(frame.length>=3&&frame[0]===BINARY_DELTA_MAGIC){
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
    }catch{}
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
      if(data.byteLength>=3&&new Uint8Array(data,0,1)[0]===BINARY_DELTA_MAGIC){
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

let playerModule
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
      const hash=await crypto.subtle.digest('SHA-256',guest)
      const digest=Array.from(new Uint8Array(hash),b=>b.toString(16).padStart(2,'0')).join('')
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
      playerModule??=await compilePlayer(options?.remoteAssets&&typeof link.asset==='function'?link:null)
      if(typeof init==='function')await init({module:playerModule})
      else if(typeof bindings.initSync==='function')bindings.initSync({module:playerModule})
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
    this.game.free()
    this.#verified.free()
    this.#pending.length=0
    this.#forecast.clear()
    this.#seen.clear()
    this.#recovered.clear()
  }
}
