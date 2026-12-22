// Device state belongs to this page. The simulation receives only normalized action
// names and levels. An edge is retired when a worker frame advances at least one tick.
const clamp=(v,min=-1,max=1)=>Math.min(max,Math.max(min,Number(v)||0))
const valid=id=>typeof id==='string' && /^[A-Za-z0-9][A-Za-z0-9_.-]{0,95}$/.test(id)
const keysOf=v=>(Array.isArray(v)?v:[v]).filter(valid)
const bindable=code=>valid(code)&&!/^(Escape|Tab|F[1-9][0-9]?|Meta.*|Control.*|Alt.*|CapsLock|NumLock|ContextMenu|Unidentified)$/.test(code)
const unique=values=>[...new Set(values)]
export const keyName=code=>({
  ArrowUp:'↑',ArrowDown:'↓',ArrowLeft:'←',ArrowRight:'→',ShiftLeft:'Shift',ShiftRight:'R Shift',Space:'Space',
  Equal:'+',Minus:'−',Period:'.',Comma:',',Slash:'/',Backslash:'\\',BracketLeft:'[',BracketRight:']'
})[code]||String(code||'').replace(/^(Key|Digit)/,'')
export const padName=i=>['A','B','X','Y','LB','RB','LT','RT','Back','Start','LS','RS','D↑','D↓','D←','D→'][i]||''
const pointerName=i=>['Left click','Middle click','Right click'][i]||''

export function bindings(controls={},remap={}){
  const list=[]
  const add=(id,sign,label,keys,extra={})=>{
    if(!valid(id)||list.some(b=>b.id===id&&b.sign===sign))return
    const ref=id+(sign<0?'-':'+')
    const base=keysOf(keys).filter(bindable)
    const chosen=Object.hasOwn(remap,ref)&&bindable(remap[ref])?remap[ref]:base[0]
    list.push({id,ref,sign,label:String(label||id),keys:unique([chosen,...base.slice(1)].filter(Boolean)),...extra})
  }
  const pair=(id,neg,pos,labels,axis)=>{
    add(id,-1,labels[0],neg,{axis})
    add(id, 1,labels[1],pos,{axis})
  }
  if(controls.move!==false){
    const movement=(k,d)=>controls.look?[k]:[k,'Arrow'+d]
    pair('moveY',movement('KeyS','Down'),movement('KeyW','Up'),['Back','Forward'],1)
    pair('moveX',movement('KeyA','Left'),movement('KeyD','Right'),['Left','Right'],0)
  }
  if(controls.look){
    pair('lookX','ArrowLeft','ArrowRight',['Look left','Look right'],2)
    pair('lookY','ArrowDown','ArrowUp',['Look down','Look up'],3)
  }
  const axes=Array.isArray(controls.axes)?controls.axes:[]
  for(const a of axes.slice(0,6)){
    if(!a||!valid(a.id))continue
    for(const [i,sign]of [-1,1].entries()){
      add(a.id,sign,a.labels?.[i]||((a.label||a.id)+(i?' +':' −')),i?a.positive:a.negative,
          {button:a.buttons?.[i],touch:a.touch!==false})
    }
  }
  const actions=Array.isArray(controls.actions)?controls.actions:[{id:'fire',label:'Fire',mouse:0}]
  for(const [i,a] of actions.slice(0,16).entries()){
    if(!a||!valid(a.id)||list.some(b=>b.id===a.id))continue
    add(a.id,1,a.label,a.key??['Space','KeyE','ShiftLeft','KeyR','KeyF','KeyQ'][i],
        {button:a.button??[0,2,1,3,4,5][i],mouse:a.mouse,touch:a.touch!==false,action:true})
  }
  return list
}

// Analog devices are sampled continuously. Keyboard, pointer and button transitions
// use a separate queue so a short tap and its release can never cancel each other.
export class ActionQueue {
  constructor(onBinding){this.onBinding=onBinding;this.clear();this.dropped=0}
  clear(){
    this.sources=new Map()
    this.edges=new Map()
    this.sent=[]
  }
  set(source,binding,down){
    if(down===this.sources.has(source))return
    const {id,action}=binding
    if(down)this.sources.set(source,binding)
    else this.sources.delete(source)
    let value=0
    for(const b of this.sources.values())if(b.id===id)value+=b.sign
    value=clamp(value)
    this.onBinding?.(source,binding,down,value)
    const q=this.edges.get(id)||{value:0,confirmed:0,levels:[]}
    if(q.value===value)return
    q.value=value
    // Axis reversals should respond immediately without a forced neutral tick.
    const prior=q.levels.at(-2)??q.confirmed
    if(!action&&value*prior<0&&q.levels.at(-1)===0)q.levels.pop()
    if(q.levels.length>=24){q.levels.splice(1,2);this.dropped+=2}
    q.levels.push(value)
    this.edges.set(id,q)
  }
  sample(analog={}){
    const levels=Object.assign(Object.create(null),analog)
    this.sent=[]
    for(const [id,q] of this.edges){
      const v=q.levels[0]??q.value
      if(q.levels.length)this.sent.push([q,v])
      levels[id]=clamp((levels[id]||0)+v)
    }
    for(const k in levels){
      levels[k]=Math.round(clamp(levels[k])*1000)/1000
      if(!levels[k])delete levels[k]
    }
    return levels
  }
  commit(){
    for(const [q,v]of this.sent){
      q.confirmed=v
      if(q.levels[0]===v)q.levels.shift()
    }
    this.sent=[]
  }
}

// Pointer displacement is a one-tick pulse, separate from held look axes.
// One worker frame can be in flight. Sampling again without a commit (no
// simulation step, or a skipped frame) must include the original motion.
export class LookDelta {
  constructor(){this.clear()}
  clear(){
    this.pending=[0,0]
    this.remainder=[0,0]
    this.sent=null
  }
  move(dx,dy,{sensitivity=1,invertY=false}){
    if(Number.isFinite(dx))this.pending[0]+=dx*sensitivity
    if(Number.isFinite(dy))this.pending[1]+=dy*sensitivity*(invertY?1:-1)
  }
  sample(){
    this.sent=null
    if(!this.pending[0]&&!this.pending[1])return
    // Round half away from zero on both hosts. Don't re-quantize a
    // half-count remainder until this axis receives new displacement.
    const totals=this.pending.map((n,i)=>n+this.remainder[i])
    const whole=totals.map((n,i)=>this.pending[i]?Math.sign(n)*Math.round(Math.abs(n)):0)
    this.sent={counts:this.pending.slice(),remainder:totals.map((n,i)=>n-whole[i])}
    const [x,y]=whole
    if(x||y)return {...(x&&{lookDX:clamp(x/1000)}),...(y&&{lookDY:clamp(y/1000)})}
  }
  commit(){
    if(!this.sent)return
    // Keep events received in flight. Retire the full sample even if its
    // transmitted pulse saturated, so a fast flick cannot trail or replay.
    for(let i=0;i<2;i++)this.pending[i]-=this.sent.counts[i]
    this.remainder=this.sent.remainder
    this.sent=null
  }
}

export function radial(x,y,deadzone=.17){
  const length=Math.hypot(x,y)
  if(!Number.isFinite(length)||length<=deadzone)return [0,0]
  const k=clamp((length-deadzone)/(1-deadzone))/length
  return [x*k,y*k]
}

export {clamp,bindable,pointerName}
// Each controller must pass through neutral after attachment, focus changes,
// or leaving a modal UI. Keep the keyboard and touch sources independent.
export class PadAdapter {
  // `source` prefixes this controller's entries in the shared queue. `suffix`
  // renames every action and stick to the local seat that the controller owns.
  constructor(source='pad',suffix=''){this.source=source;this.suffix=suffix;this.used=false;this.reset()}
  reset(){
    this.id=null
    this.pressed=[]
    this.blocked=new Set()
    this.neutral=[false,false]
    this.mapped=new Map()
    this.menu=null
  }
  detach(queue){
    for(const [index,binding] of this.mapped)queue.set(this.source+index,binding,false)
    this.reset()
  }
  poll(pad,map,menu,queue,route){
    const analog={}
    const device=pad?.connected?String(pad.index)+'-'+String(pad.id):null
    if(this.id!==device||this.menu!==menu){
      this.detach(queue)
      if(!device)return analog
      this.id=device
      this.menu=menu
      pad.buttons.forEach((b,i)=>{
        if(b.pressed||b.value>=map.trigger)this.blocked.add(i)
      })
    }
    if(!device)return analog
    // X lifts and drops a draggable item. The shoulders change tabs.
    const keys={0:'Accept',1:'Back',2:'Grab',4:'TabPrevious',5:'TabNext',9:menu?'Accept':'Back',12:'DPadUp',13:'DPadDown',14:'DPadLeft',15:'DPadRight'}
    for(let i=0;i<Math.max(pad.buttons.length,this.pressed.length);i++){
      const b=pad.buttons[i]
      const down=!!b&&(b.pressed||b.value>=map.trigger)
      if(!down)this.blocked.delete(i)
      if(this.blocked.has(i))continue
      if(down===!!this.pressed[i])continue
      this.pressed[i]=down
      if(down)this.used=true
      const action=map.bindings.find(item=>item.button===i)
      if(action&&!menu){
        const bound=this.suffix?{...action,id:action.id+this.suffix,ref:action.id+this.suffix+(action.sign<0?'-':'+')}:action
        queue.set(this.source+i,bound,down)
        if(down)this.mapped.set(i,bound)
        else this.mapped.delete(i)
      }else if(down&&keys[i]&&(menu||i===9))route({type:'gamepad',key:keys[i]})
    }
    if(!menu)for(const [offset,base] of [[0,'move'],[2,'look']]){
      if(!map[base])continue
      const [x,y]=radial(pad.axes[offset]||0,pad.axes[offset+1]||0,map[base+'Deadzone'])
      if(!x&&!y)this.neutral[offset/2]=true
      if(!this.neutral[offset/2])continue
      if(x||y)this.used=true
      analog[base+'X'+this.suffix]=x;analog[base+'Y'+this.suffix]=base==='look'&&map.invertY?y:-y
    }
    return analog
  }
}
// One rumble effect on one controller. False means it has no usable motor.
export function pulse(pad,{strong=0,weak=0,ticks=1}={}){
  const duration=Math.round(Math.min(300,Math.max(1,Number(ticks)||1))*1000/60)
  const level=v=>Math.min(1,Math.max(0,Number(v)||0))
  try{
    const motor=pad?.vibrationActuator
    if(motor?.playEffect){
      motor.playEffect('dual-rumble',{startDelay:0,duration,strongMagnitude:level(strong),weakMagnitude:level(weak)})?.catch?.(()=>{})
      return true
    }
    // Older single-motor interface.
    const legacy=pad?.hapticActuators?.[0]
    if(legacy?.pulse){legacy.pulse(Math.max(level(strong),level(weak)),duration)?.catch?.(()=>{});return true}
  }catch{}
  return false
}
export function still(pad){
  try{pad?.vibrationActuator?.reset?.()?.catch?.(()=>{})}catch{}
}
// Every connected controller, keyed by its browser index. With one local seat
// all of them drive the same actions, so plugging in a second pad or swapping
// pads needs no menu. With several seats a controller claims one on its first
// press and keeps it. A seat stays reserved for its controller across an
// unplug, and only a different controller pressing with no free seat takes it.
export const LOCAL_SEATS=4
export class PadHub {
  constructor(){
    this.slots=new Map()
    this.reserved=new Map()
    this.suffixes=['']
    this.changes=[]
    this.played=0
    this.unsupported=0
  }
  // One suffix per local seat. Seat 0 is the keyboard's and uses plain names.
  configure(suffixes,queue){
    const list=Array.isArray(suffixes)&&suffixes.length?suffixes.slice(0,LOCAL_SEATS).map(String):['']
    if(list.length===this.suffixes.length&&list.every((s,i)=>s===this.suffixes[i]))return
    if(queue)this.detach(queue)
    this.suffixes=list
    this.reserved.clear()
    for(const slot of this.slots.values())this.seat(slot,list.length===1?0:null)
  }
  get seats(){return this.suffixes.length}
  get connected(){return this.slots.size>0}
  // Forget transient button state. Seats and reservations survive a pause.
  reset(){for(const slot of this.slots.values())slot.adapter.reset()}
  detach(queue){for(const slot of this.slots.values())slot.adapter.detach(queue)}
  note(kind,slot){
    if(this.changes.length>=32)this.changes.shift()
    this.changes.push({kind,index:slot.index,id:slot.name,seat:slot.seat})
  }
  seat(slot,seat){
    slot.seat=seat
    slot.adapter.suffix=seat===null?'':this.suffixes[seat]
    slot.adapter.reset()
  }
  taken(seat){for(const s of this.slots.values())if(s.seat===seat)return true;return false}
  // Controllers fill the seats beside the keyboard first, then share seat 0.
  claim(slot){
    const order=[...this.suffixes.keys()].slice(1).concat(0)
    const open=order.filter(i=>!this.taken(i))
    let seat=open.find(i=>this.reserved.get(i)===slot.name)
    seat??=open.find(i=>!this.reserved.has(i))
    seat??=open[0]
    if(seat===undefined)return false
    this.reserved.delete(seat)
    this.seat(slot,seat)
    this.note('join',slot)
    return true
  }
  drop(index,queue){
    const slot=this.slots.get(index)
    if(!slot)return
    slot.adapter.detach(queue)
    this.slots.delete(index)
    if(slot.seat!==null&&this.seats>1)this.reserved.set(slot.seat,slot.name)
    this.note('disconnect',slot)
  }
  poll(list,map,menu,queue,route){
    const analog={},present=new Set()
    for(const pad of list||[]){
      if(!pad?.connected||!Number.isInteger(pad.index)||present.has(pad.index))continue
      present.add(pad.index)
      let slot=this.slots.get(pad.index)
      if(slot&&slot.name!==String(pad.id)){this.drop(pad.index,queue);slot=null}
      if(!slot){
        // The first controller keeps the historical source names.
        slot={index:pad.index,name:String(pad.id),seat:null,armed:false,adapter:new PadAdapter(pad.index?'pad'+pad.index+'.':'pad')}
        this.slots.set(pad.index,slot)
        this.note('connect',slot)
        if(this.seats===1)this.seat(slot,0)
        else{
          // A returning controller resumes its own seat without a press.
          const mine=[...this.reserved].find(([seat,name])=>name===slot.name&&!this.taken(seat))
          if(mine){this.reserved.delete(mine[0]);this.seat(slot,mine[0]);this.note('rejoin',slot)}
        }
      }
      slot.pad=pad
      if(slot.seat===null){
        // Wait for a release, so a button held while plugging in cannot join.
        const held=pad.buttons.some(b=>b.pressed||b.value>=map.trigger)
        if(!held)slot.armed=true
        else if(slot.armed){slot.armed=false;this.claim(slot)}
        if(slot.seat===null)continue
      }
      const sample=slot.adapter.poll(pad,map,menu,queue,route)
      for(const k in sample)if(Math.abs(sample[k])>Math.abs(analog[k]||0))analog[k]=sample[k]
    }
    for(const index of [...this.slots.keys()])if(!present.has(index))this.drop(index,queue)
    return analog
  }
  // Reach the controllers of one seat, or all of them. A controller that was
  // never touched stays still when every pad shares the single seat.
  rumble(cue={}){
    let reached=0
    for(const slot of this.slots.values()){
      if(slot.seat===null||(cue.seat!==undefined&&slot.seat!==cue.seat)||(this.seats===1&&!slot.adapter.used))continue
      if(pulse(slot.pad,cue)){reached++;this.played++}
      else this.unsupported++
    }
    return reached
  }
  stop(){for(const slot of this.slots.values())still(slot.pad)}
  inspect(){
    return {seats:this.seats,played:this.played,unsupported:this.unsupported,changes:this.changes.slice(),
      reserved:Object.fromEntries(this.reserved),
      pads:[...this.slots.values()].map(s=>({index:s.index,id:s.name,seat:s.seat,used:s.adapter.used,
        rumble:!!(s.pad?.vibrationActuator?.playEffect||s.pad?.hapticActuators?.[0]?.pulse)}))}
  }
}
// `haptic` events are cues for the present moment only. A replay, a seek, a
// restore or a late batch must never shake a controller.
export class Haptics {
  constructor(hub,xr=null){
    this.hub=hub
    this.xr=xr
    this.enabled=true
    this.seen=new Set()
    this.delivered=this.late=this.muted=this.invalid=0
    this.last=null
  }
  attachXR(xr){this.xr=xr||null}
  events(events,tick,{live=true,all=false}={}){
    for(const [i,e] of (events||[]).entries()){
      if(e?.kind!=='haptic')continue
      const id=e.id??e.tick+'/'+i+'/'+e.detail
      if(this.seen.has(id))continue
      if(this.seen.size>=256)this.seen.delete(this.seen.values().next().value)
      this.seen.add(id)
      if(all||!live||!this.enabled){this.muted++;continue}
      if(!(tick-e.tick<=12)){this.late++;continue}
      let cue
      try{cue=typeof e.detail==='string'?JSON.parse(e.detail):e.detail}catch{}
      if(!cue||typeof cue!=='object'||!Number.isFinite(cue.ticks)||
         (cue.seat!==undefined&&!(Number.isInteger(cue.seat)&&cue.seat>=0&&cue.seat<LOCAL_SEATS))||
         (cue.hand!==undefined&&!['left','right','both'].includes(cue.hand))){this.invalid++;continue}
      this.delivered++
      const xrReached=this.xr?this.xr.rumble(cue):0
      const padReached=!cue.hand||cue.hand==='both'||!xrReached?this.hub.rumble(cue):0
      this.last={tick:e.tick,...cue,reached:xrReached+padReached}
    }
  }
  stop(){this.hub.stop()}
  inspect(){
    return {enabled:this.enabled,delivered:this.delivered,late:this.late,muted:this.muted,invalid:this.invalid,last:this.last}
  }
}
// The game owns a cursor policy. Only the browser knows if relative motion
// is actually available. Keep this adapter independent of game and UI state.
export const cursorModes=['visible','hidden','captured']

export class PlayCursor {
  constructor(surface,{lost,report=()=>{},signal}){
    this.surface=surface
    this.doc=surface.ownerDocument
    this.lost=lost
    this.report=report
    this.mode='visible'
    this.active=false
    this.armed=false
    this.acquired=false
    this.error=null
    this.pending=null
    this.attempts=0
    this.generation=0
    this.doc.addEventListener('pointerlockchange',()=>this.changed(),{signal})
    this.doc.addEventListener('pointerlockerror',()=>this.reject(this.pending,'denied'),{signal})
    signal?.addEventListener('abort',()=>this.release(),{once:true})
  }
  get supported(){return typeof this.surface.requestPointerLock==='function'&&typeof this.doc.exitPointerLock==='function'}
  get owns(){return this.doc.pointerLockElement===this.surface}
  get locked(){return this.active&&this.mode==='captured'&&this.owns}
  read(){
    return {mode:this.mode,actual:this.locked?'captured':this.active&&this.mode!=='visible'?'hidden':'visible',
            supported:this.supported,locked:this.locked,pending:!!this.pending,error:this.error,attempts:this.attempts}
  }
  set(mode){
    if(!cursorModes.includes(mode))return false
    if(mode!==this.mode){
      if(this.mode==='captured')this.unlock()
      this.mode=mode
      this.error=null
      this.sync(this.active)
    }
    return true
  }
  // A UI press is resolved asynchronously in the worker. Allow the start or
  // resume command from that press to use the same transient user activation.
  arm(event){
    if(!event.isTrusted||event.repeat||event.isComposing)return
    if(event.type==='keydown'){
      if(event.code==='Escape'||event.altKey||event.metaKey||event.ctrlKey)return
    }else if(event.pointerType&&event.pointerType!=='mouse'){
      this.armed=false
      return
    }
    this.armed=true
  }
  sync(active){
    if(!active){
      if(this.active)this.release()
      return
    }
    this.active=true
    const mode=this.mode
    const style=mode==='visible'?'':'none'
    if(this.surface.style.cursor!==style)this.surface.style.cursor=style
    if(mode!=='captured'||this.owns||this.pending||this.error)return
    if(!this.supported){this.error='unsupported';this.report(this.read());return}
    if(!this.armed)return
    this.armed=false
    if(this.doc.pointerLockElement||this.doc.defaultView?.navigator?.userActivation?.isActive===false)return
    const request={attempt:++this.attempts,generation:this.generation}
    this.pending=request
    try{
      const p=this.surface.requestPointerLock()
      p?.then?.(()=>{
        if(this.pending===request)this.changed()
        else if((!this.active||this.mode!=='captured')&&this.owns)this.doc.exitPointerLock()
      },err=>this.reject(request,err?.name||'denied'))
    }catch(err){this.reject(request,err?.name||'denied')}
  }
  reject(request,name){
    if(!request||request!==this.pending)return
    this.pending=null
    if(request.generation!==this.generation)return
    this.error=name
    this.report(this.read())
  }
  changed(){
    if(this.owns){
      if(this.acquired)return
      const request=this.pending
      this.pending=null
      if(!this.active||this.mode!=='captured'||!request||request.generation!==this.generation){
        this.unlock()
        return
      }
      this.acquired=true
      this.error=null
      this.report(this.read())
    }else if(this.acquired){
      this.acquired=false
      this.armed=false
      this.lost()
      this.report(this.read())
    }
  }
  unlock(){
    this.generation++
    this.pending=null
    this.acquired=false
    if(this.owns)this.doc.exitPointerLock()
  }
  release(){
    this.active=false
    this.armed=false
    this.error=null
    this.surface.style.cursor=''
    this.unlock()
  }
}

const xrQ3=v=>(Math.round(clamp(v,-1,1)*1000)/1000)||0
const xrU3=v=>(Math.round(clamp(v,0,1)*1000)/1000)||0
const xrQ4=v=>(Math.round(v*10000)/10000)||0
function xrForward(q=[0,0,0,1]){
  const [x=0,y=0,z=0,w=1]=q
  const fx=-2*(x*z+w*y),fy=-2*(y*z-w*x),fz=-(1-2*(x*x+y*y))
  const len=Math.hypot(fx,fy,fz)
  return len>1e-8?[xrQ4(fx/len),xrQ4(fy/len),xrQ4(fz/len)]:[0,0,-1]
}
function quantizePose(pose){
  if(!pose?.position||!pose?.orientation)return undefined
  const len=Math.hypot(...pose.orientation)
  const q=len>1e-8?pose.orientation.map(v=>xrQ4(v/len)):[0,0,0,1]
  return {position:pose.position.map(v=>xrQ4(clamp(v,-1000,1000))),orientation:q}
}
function quantizeHand(hand){
  if(!hand?.wrist||!hand?.thumbTip||!hand?.indexTip)return undefined
  return {
    wrist:quantizePose(hand.wrist),
    thumbTip:quantizePose(hand.thumbTip),
    indexTip:quantizePose(hand.indexTip),
    pinch:xrU3(hand.pinch),
    pinching:!!hand.pinching,
  }
}
function quantizeController(c){
  if(!c)return undefined
  const aim=quantizePose(c.aim),grip=quantizePose(c.grip),hand=quantizeHand(c.hand)
  return {
    ...(aim&&{aim}),
    ...(grip&&{grip}),
    trigger:xrU3(c.trigger),
    squeeze:xrU3(c.squeeze),
    thumbstick:[xrQ3(c.thumbstick?.[0]||0),xrQ3(c.thumbstick?.[1]||0)],
    buttons:(c.buttons>>>0),
    select:!!c.select,
    squeezePressed:!!c.squeezePressed,
    ...(hand&&{hand}),
  }
}
// Build a deterministic, schema-validated `xr` input record for `crates/world/src/arcade/xr.rs`.
export function quantizeXrFrame(meta){
  if(!meta)return null
  const head=quantizePose(meta.head)
  const left=quantizeController(meta.inputs?.left)
  const right=quantizeController(meta.inputs?.right)
  return {
    space:meta.space==='local-floor'?'local-floor':'local',
    yawOffset:xrQ4(clamp(meta.yawOffset||0,-100,100)),
    ...(head&&{head}),
    ...(left&&{left}),
    ...(right&&{right}),
  }
}

// Translates WebXR 6DoF controllers, articulated hand tracking, and gaze fallback
// into normalized gameplay axes, comfort snap-turns, 3D laser-pointer UI events,
// and deterministic simulation `xr` snapshots.
export class XrInput {
  constructor(){
    this.dominant='right'
    this.reset()
  }
  reset(){
    this.menu=null
    this.mapped=new Map()
    this.pressed={left:0,right:0}
    this.blocked={left:0,right:0}
    this.pointerDown=false
    this.pointerId=null
    this.pointerHand=null
    this.snapArmed=true
    this.lastSnapAt=-Infinity
    this.lastPointer=null
  }
  detach(queue){
    if(queue)for(const [key,binding] of this.mapped)queue.set(key,binding,false)
    this.mapped.clear()
    this.reset()
  }
  poll(meta,map,{menu=false,uiActive=false,time=0,comfort={},onSnapTurn}={},queue,route){
    const analog={}
    if(!meta){
      if(this.pointerDown&&this.pointerId&&route){
        route({type:'pointercancel',id:this.pointerId,device:'xr-controller',hand:this.pointerHand})
      }
      this.detach(queue)
      return {analog,xr:null,pulse:null,pointer:null}
    }
    const left=meta.inputs?.left||null,right=meta.inputs?.right||null
    const rawBits=c=>c?((c.buttons>>>0)|(c.select?(1<<6):0)|(c.squeezePressed?(1<<7):0)):0
    if(this.menu!==menu){
      const switching=this.menu!==null
      if(queue)for(const [key,binding] of this.mapped)queue.set(key,binding,false)
      this.mapped.clear()
      this.menu=menu
      // Neutral-gate currently held triggers/buttons when switching between menu and gameplay.
      if(switching){
        this.blocked.left=rawBits(left)
        this.blocked.right=rawBits(right)
        this.pressed.left=this.blocked.left
        this.pressed.right=this.blocked.right
      }
    }
    const bindings=map?.bindings||[]
    const bindAction=(sourceKey,buttonIndex,down)=>{
      if(!queue)return
      const action=bindings.find(b=>b.button===buttonIndex)
      if(!action)return
      queue.set(sourceKey,action,down)
      if(down)this.mapped.set(sourceKey,action)
      else this.mapped.delete(sourceKey)
    }
    // Process left & right controller buttons (neutral-gated).
    const handleSide=(side,ctrl)=>{
      if(!ctrl){
        this.pressed[side]=0;this.blocked[side]=0
        for(const [k,b] of [...this.mapped]){
          if(k.startsWith('xr.'+side+'.')){queue?.set(k,b,false);this.mapped.delete(k)}
        }
        return {selectDown:false,selectRising:false,selectFalling:false}
      }
      const bits=(ctrl.buttons>>>0)|(ctrl.select?(1<<6):0)|(ctrl.squeezePressed?(1<<7):0)
      this.blocked[side]&=bits
      const activeBits=bits&~this.blocked[side]
      const prevBits=this.pressed[side]
      const rising=activeBits&~prevBits
      const falling=prevBits&~activeBits
      this.pressed[side]=activeBits

      // Secondary button (B on right, Y on left, bit 5) toggles pause/Back in both play & menu.
      if((rising&(1<<5))&&route)route({type:'gamepad',key:'Back'})

      // When in gameplay (not menu), map triggers/grips/face buttons to bound actions.
      if(!menu){
        const slots=side==='right'
          ?[[0,0],[1,1],[4,0]] // right trigger->btn0, grip->btn1, A->btn0
          :[[0,2],[1,3],[4,2]] // left trigger->btn2, grip->btn3, X->btn2
        for(const [bit,btn] of slots){
          const mask=1<<bit
          if(rising&mask)bindAction('xr.'+side+'.'+bit,btn,true)
          else if(falling&mask)bindAction('xr.'+side+'.'+bit,btn,false)
        }
      }
      const selMask=(1<<0)|(1<<6)
      const wasSel=(prevBits&selMask)!==0
      const nowSel=(activeBits&selMask)!==0
      return {selectDown:nowSel,selectRising:nowSel&&!wasSel,selectFalling:!nowSel&&wasSel}
    }
    const leftEdge=handleSide('left',left)
    const rightEdge=handleSide('right',right)

    // Switch dominant laser hand automatically when the other hand presses select/pinch.
    if(leftEdge.selectRising)this.dominant='left'
    else if(rightEdge.selectRising)this.dominant='right'
    else if(this.dominant==='right'&&!right&&left)this.dominant='left'
    else if(this.dominant==='left'&&!left&&right)this.dominant='right'

    // Thumbsticks -> movement, look, and optional comfort snap-turn.
    let snapPulse=null
    if(!menu){
      if(map?.move!==false&&left?.thumbstick){
        const [mx,my]=radial(left.thumbstick[0],left.thumbstick[1],map?.moveDeadzone??.17)
        if(mx)analog.moveX=mx
        if(my)analog.moveY=-my
      }
      if(right?.thumbstick){
        const snapEnabled=comfort?.snapTurn===true
        if(snapEnabled){
          const deadzone=clamp(comfort.snapDeadzone??0.65,0.2,0.95)
          const release=deadzone*0.6
          const cooldown=Math.max(0,Number(comfort.snapCooldownMs??250)||0)
          const rx=right.thumbstick[0]
          if(Math.abs(rx)<release)this.snapArmed=true
          else if(this.snapArmed&&Math.abs(rx)>=deadzone&&time-this.lastSnapAt>=cooldown){
            const dir=Math.sign(rx)
            const angleRad=(Number(comfort.snapAngleDeg??30)||30)*Math.PI/180
            this.snapArmed=false
            this.lastSnapAt=time
            onSnapTurn?.(dir,angleRad)
            snapPulse={xrSnapTurn:dir}
          }
        }else if(map?.look){
          const [lx,ly]=radial(right.thumbstick[0],right.thumbstick[1],map?.lookDeadzone??.17)
          if(lx)analog.lookX=lx
          if(ly)analog.lookY=map.invertY?ly:-ly
        }
      }
    }

    // 3D laser-pointer UI interaction (controller aim ray -> hand pinch ray -> gaze cursor fallback).
    let pointer=null
    if(uiActive&&route){
      const activeHand=this.dominant==='left'&&left?'left':right?'right':left?'left':'head'
      const ctrl=activeHand==='left'?left:activeHand==='right'?right:null
      const edge=activeHand==='left'?leftEdge:activeHand==='right'?rightEdge:{selectDown:false,selectRising:false,selectFalling:false}
      const rayPose=ctrl?.aim||meta.head
      const device=ctrl?(ctrl.hand&&!ctrl.grip?'xr-hand':'xr-controller'):'xr-gaze'
      const id='xr-'+activeHand
      if(this.pointerDown&&this.pointerId&&this.pointerId!==id){
        route({type:'pointercancel',id:this.pointerId,device,hand:this.pointerHand})
        this.pointerDown=false
      }
      if(rayPose){
        const xrRay={space:'xr',origin:rayPose.position.map(xrQ4),direction:xrForward(rayPose.orientation)}
        pointer={active:true,hand:activeHand,device,pressed:edge.selectDown,ray:xrRay}
        route({type:'pointermove',id,device,hand:activeHand,xrRay})
        if(edge.selectRising){
          this.pointerDown=true;this.pointerId=id;this.pointerHand=activeHand
          route({type:'pointerdown',id,device,hand:activeHand,button:0,xrRay})
        }else if(edge.selectFalling&&this.pointerDown){
          this.pointerDown=false
          route({type:'pointerup',id,device,hand:activeHand,button:0,xrRay})
        }
        // Thumbstick Y scrolls scrollable containers under the active 3D ray.
        const scrollY=ctrl?.thumbstick?.[1]||0
        if(Math.abs(scrollY)>=0.25){
          route({type:'wheel',id,device,hand:activeHand,delta:Math.round(scrollY*48),xrRay})
        }
      }else if(this.pointerDown&&this.pointerId){
        route({type:'pointercancel',id:this.pointerId,device,hand:this.pointerHand})
        this.pointerDown=false
      }
    }else if(this.pointerDown&&this.pointerId&&route){
      route({type:'pointercancel',id:this.pointerId,device:'xr-controller',hand:this.pointerHand})
      this.pointerDown=false
    }
    this.lastPointer=pointer
    return {analog,xr:quantizeXrFrame(meta),pulse:snapPulse,pointer}
  }
}
