// Device state belongs to this page. The simulation receives only normalized
// action names and levels. The rules that turn devices into those levels come
// from the Venom player runtime, which the desktop player shares too. This
// module reads the browser's devices and passes them on.
let player
// Use an instance of the player module that this page already has.
export function connect(bindings){player=bindings}
// Give the page its own instance of the worker's compiled module. The rules
// then answer at once, without waiting for the worker.
async function instantiate(module){
  const bindings=await import('./player.js')
  if(typeof bindings.default==='function')await bindings.default({module})
  else if(typeof bindings.initSync==='function')bindings.initSync({module})
  connect(bindings)
}
// Listen to a runtime worker. Its first `world` message carries the compiled
// module. Messages wait, in order, until the rules are ready.
export function afterRules(receive,failed,connected){
  let waiting
  return message=>{
    if(waiting){waiting.push(message);return}
    if(message.data.type!=='world'){receive(message);return}
    waiting=[message]
    instantiate(message.data.player).then(()=>{
      connected?.(player)
      const list=waiting
      waiting=null
      for(const m of list)try{receive(m)}catch(e){reportError(e)}
    },failed)
  }
}
const clamp=(v,min=-1,max=1)=>Math.min(max,Math.max(min,Number(v)||0))
const valid=id=>typeof id==='string' && /^[A-Za-z0-9][A-Za-z0-9_.-]{0,95}$/.test(id)
// Legacy DOM games retain their own defaults. Use the player's shared
// validator once connected, including aliases, reserved keys and chords.
const bindingCode=code=>typeof code!=='string'?undefined:player?.bindingCode?player.bindingCode(code):
  code.split('+').every(valid)&&!/(^|\+)(Escape|Tab|F\d+|CapsLock|NumLock|ContextMenu|Unidentified)$/.test(code)?code:undefined
const keysOf=v=>(Array.isArray(v)?v:[v]).map(bindingCode).filter(Boolean)
const bindable=code=>!!bindingCode(code)
export const bindingSlots=code=>player.bindingSlots(code)
const unique=values=>[...new Set(values)]
export const keyName=code=>String(code||'').split('+').map(part=>({
  ArrowUp:'↑',ArrowDown:'↓',ArrowLeft:'←',ArrowRight:'→',ShiftLeft:'Shift',ShiftRight:'R Shift',Space:'Space',
  Control:'Ctrl',ControlLeft:'L Ctrl',ControlRight:'R Ctrl',AltLeft:'L Alt',AltRight:'R Alt',MetaLeft:'L Meta',MetaRight:'R Meta',
  Mouse0:'Left click',Mouse1:'Middle click',Mouse2:'Right click',Mouse3:'Mouse 4',Mouse4:'Mouse 5',
  Equal:'+',Minus:'−',Period:'.',Comma:',',Slash:'/',Backslash:'\\',BracketLeft:'[',BracketRight:']'
})[part]||part.replace(/^(Key|Digit)/,'')).join('+')
// The names of a controller's buttons in the standard layout, by the browser's
// name for the device. Without one they are those of an unknown maker.
export const padNames=id=>JSON.parse(player.buttonNames(String(id||''))).buttons
const pointerName=i=>['Left click','Middle click','Right click'][i]||''

export function bindings(controls={},remap={}){
  const list=[]
  const add=(id,sign,label,keys,extra={})=>{
    if(!valid(id)||list.some(b=>b.id===id&&b.sign===sign))return
    const ref=id+(sign<0?'-':'+')
    const base=keysOf(keys)
    const chosen=Object.hasOwn(remap,ref)&&bindable(remap[ref])?bindingCode(remap[ref]):base[0]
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

export const keyFlags=e=>({shift:e.shiftKey,ctrl:e.ctrlKey,alt:e.altKey,meta:e.metaKey,control:e.ctrlKey})
// "control" on a pointer has always included Command.
export const pointerFlags=e=>({...keyFlags(e),control:e.ctrlKey||e.metaKey})
export const systemKey=e=>e.ctrlKey||e.metaKey||e.altKey

// Keyboard, pointer and button transitions, and the rules they belong to. A
// short tap and its release never cancel each other. An edge is retired when a
// worker frame advances at least one tick.
export class ActionQueue {
  constructor(onBinding){
    this.onBinding=onBinding
    this.rules=new player.InputRules()
    const held=source=>{const b=this.rules.source(source);return b&&JSON.parse(b)}
    this.sources={get:held,has:source=>!!held(source),keys:()=>this.rules.sources()}
  }
  get dropped(){return this.rules.dropped}
  // Report what the last call pressed or released.
  report(){
    const list=this.rules.changes()
    if(list&&this.onBinding)for(const [source,ref,id,down,value] of JSON.parse(list))this.onBinding(source,{ref:ref||undefined,id},down,value)
  }
  clear(){this.rules.clearQueue()}
  modifiers(e){return this.rules.modifiers(e.shiftKey,e.ctrlKey,e.altKey,e.metaKey)}
  keyDown(e){
    const flags=this.modifiers(e)
    if(!this.rules.boundWith(e.code,flags))return false
    if(!e.repeat){this.rules.keyWith(e.code,true,flags);this.report()}
    return true
  }
  keyUp(e){this.rules.key(e.code,false);this.report()}
  button(button,pointer,down,flags){this.rules.buttonWith(button,pointer,down,flags);this.report()}
  capture(e,down,code=e.code){return this.rules.captureKey(code,down,this.modifiers(e))}
  set(source,{id,ref='',sign,action},down){
    this.rules.set(source,id,ref,sign,!!action,down)
    this.report()
  }
  sample(analog={}){return JSON.parse(this.rules.sampleQueue(JSON.stringify(analog)))}
  commit(){this.rules.commit()}
}

export function radial(x,y,deadzone=.17){return player.radial(x,y,deadzone)}

export {clamp,bindable,pointerName}
// Start one rumble effect. False means the controller has no usable motor.
function play(pad,strongMagnitude,weakMagnitude,duration){
  try{
    const motor=pad?.vibrationActuator
    if(motor?.playEffect){
      motor.playEffect('dual-rumble',{startDelay:0,duration,strongMagnitude,weakMagnitude})?.catch?.(()=>{})
      return true
    }
    // Older single-motor interface.
    const legacy=pad?.hapticActuators?.[0]
    if(legacy?.pulse){legacy.pulse(Math.max(strongMagnitude,weakMagnitude),duration)?.catch?.(()=>{});return true}
  }catch{}
  return false
}
const motors=({strong=0,weak=0,ticks=1}={})=>[Number(strong)||0,Number(weak)||0,Number(ticks)||1]
export const pulse=(pad,cue)=>play(pad,...player.rumbleEffect(...motors(cue)))
export function still(pad){
  try{pad?.vibrationActuator?.reset?.()?.catch?.(()=>{})}catch{}
}
// Every connected controller, keyed by its browser index. The rules decide
// what each one does and which local seat it owns. This class reads the
// browser's gamepads for them and drives the motors.
export class PadHub {
  constructor(queue){
    this.queue=queue
    this.rules=queue.rules
    this.pads=new Map()
  }
  get connected(){return this.rules.connected}
  // The controller used last and its button names, or null.
  get controller(){
    const text=this.rules.controller()
    if(text!==this.controllerText){this.controllerText=text;this.shown=JSON.parse(text)}
    return this.shown
  }
  reset(){this.rules.resetPads()}
  // Returns whether somebody played with it.
  drop(index){
    const known=this.pads.delete(index),used=Number.isInteger(index)&&!!this.rules.dropPad(index)
    if(known)this.queue.report()
    return used
  }
  // Analog levels stay in the rules for the next sample.
  read(list,menu,route){
    const present=new Set()
    for(const pad of list||[]){
      if(!pad?.connected||!Number.isInteger(pad.index)||present.has(pad.index))continue
      present.add(pad.index)
      const id=String(pad.id),axes=pad.axes
      if(this.pads.has(pad.index)&&String(this.pads.get(pad.index).id)!==id)this.pads.delete(pad.index)
      this.pads.set(pad.index,pad)
      this.rules.pad(pad.index,id,pad.buttons.map(b=>b.pressed?1:b.value),axes[0]||0,axes[1]||0,axes[2]||0,axes[3]||0,
        !!(pad.vibrationActuator?.playEffect||pad.hapticActuators?.[0]?.pulse))
    }
    for(const index of [...this.pads.keys()])if(!present.has(index))this.pads.delete(index)
    const keys=this.rules.poll(menu)
    this.queue.report()
    if(keys)for(const key of keys)route({type:'gamepad',key})
  }
  // The same, for a page that owns one seat and merges the levels itself.
  poll(list,map,menu,queue,route){
    if(map!==this.map){this.map=map;this.rules.controls(JSON.stringify(map))}
    this.read(list,menu,route)
    return JSON.parse(this.rules.levels())
  }
  rumble(cue={}){
    const list=this.rules.rumble(cue.seat,...motors(cue))
    let reached=0
    for(let i=0;i<list.length;i+=4){
      if(play(this.pads.get(list[i]),...list.slice(i+1,i+4)))reached++
      else this.rules.rumbleRefused()
    }
    return reached
  }
  stop(){for(const pad of this.pads.values())still(pad)}
  inspect(){return JSON.parse(this.rules.inspectPads())}
}
// `haptic` events are cues for the present moment only. The rules drop late,
// repeated and malformed ones. This class sends the rest to the devices.
export class Haptics {
  constructor(hub,xr=null){
    this.hub=hub
    this.xr=xr
    this.enabled=true
    this.rules=hub.rules??new player.InputRules()
  }
  attachXR(xr){this.xr=xr||null}
  events(events,tick,{live=true,all=false}={}){
    const list=[]
    for(const [i,e] of (events||[]).entries())if(e?.kind==='haptic'){
      list.push({kind:e.kind,tick:e.tick,detail:e.detail,id:String(e.id??e.tick+'/'+i+'/'+e.detail)})
    }
    if(!list.length)return
    let reached
    for(const cue of JSON.parse(this.rules.acceptHaptics(JSON.stringify(list),tick,live&&this.enabled,all))){
      const xr=this.xr?this.xr.rumble(cue):0
      reached=xr+(!cue.hand||cue.hand==='both'||!xr?this.hub.rumble(cue):0)
    }
    if(reached!==undefined)this.rules.hapticsReached(reached)
  }
  stop(){this.hub.stop()}
  inspect(){return {...JSON.parse(this.rules.inspectHaptics()),enabled:this.enabled}}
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
    this.held=null
    this.restore=null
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
  // Unlike persistent FPS capture, a held UI drag needs its matching up
  // event and a continuous position, even beyond a screen edge. Track the
  // physical press before worker feedback so a late command after up is inert.
  press(event){
    if(event.pointerType!=='mouse'||this.locked)return
    if(event.type==='pointerdown'){
      this.held={id:event.pointerId,button:event.button,x:event.clientX,y:event.clientY}
    }else if(this.held?.id===event.pointerId){
      if(event.type==='pointermove'){
        this.held.x=event.clientX
        this.held.y=event.clientY
      }else if(event.type==='pointercancel'||event.type==='pointerup'){
        this.endDrag(this.held.button)
      }
    }
  }
  drag(button){
    if(!this.active||this.held?.button!==button||this.mode==='captured')return
    this.restore=this.mode
    this.set('captured',true)
    if(!this.pending&&!this.locked)this.restoreMode()
  }
  restoreMode(){
    if(this.restore===null)return
    const mode=this.restore
    this.restore=null
    this.set(mode)
  }
  dragBy(dx,dy){
    if(!this.locked||this.restore===null||!this.held)return
    this.held.x+=dx
    this.held.y+=dy
    return {...this.held}
  }
  endDrag(button){
    if(!this.held||this.held.button!==button)return
    const up=this.locked&&this.restore!==null?this.held:null
    this.held=null
    this.restoreMode()
    return up
  }
  set(mode,temporary=false){
    if(!cursorModes.includes(mode))return false
    if(!temporary)this.restore=null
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
    this.restoreMode()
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
    if(this.restore!==null)this.mode=this.restore
    this.restore=null
    this.held=null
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
// Build a deterministic, schema-validated `xr` input record for Venom `world/arcade/xr`.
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
