// Device state belongs to this page. The simulation receives only normalized
// action names and levels. The rules that turn devices into those levels come
// from the Venom player runtime, which the desktop player shares too. This
// module reads the browser's devices and passes them on.
let player
// Use an instance of the player module that this page already has.
export function connect(bindings){player=bindings}
export function playerBindings(){return player}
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
  // The worker may sample a state before submitting its picture. Dispatch
  // both together so an observer always sees a matching HUD and tick.
  const deliver=message=>{
    const {pictureState}=message.data
    if(pictureState)receive({data:{type:'state',...pictureState}})
    receive(message)
  }
  return message=>{
    if(waiting){waiting.push(message);return}
    if(message.data.type!=='world'){deliver(message);return}
    waiting=[message]
    instantiate(message.data.player).then(()=>{
      connected?.(player)
      const list=waiting
      waiting=null
      for(const m of list)try{deliver(m)}catch(e){reportError(e)}
    },failed)
  }
}
const clamp=(v,min=-1,max=1)=>Math.min(max,Math.max(min,Number(v)||0))
// A page can have more than one input queue. Stateless presentation queries
// share the module's reader, while device state stays with the supplied queue.
let reader,moduleOwner
export function pageRules(kind,mode,fields,rules){
  if(!rules){
    if(moduleOwner!==player){
      reader?.free()
      reader=new player.InputRules()
      moduleOwner=player
    }
    rules=reader
  }
  return JSON.parse(rules.surfaceIntent(JSON.stringify({op:'surface',kind,mode,...fields})))
}
const bindable=code=>typeof code==='string'&&!!player.bindingCode(code)
export const bindingSlots=code=>player.bindingSlots(code)
export const keyName=code=>pageRules('arcade','name',{code})
export const padNames=id=>JSON.parse(player.buttonNames(String(id||''))).buttons
const pointerName=button=>pageRules('arcade','pointerName',{button})
export const bindings=(controls={},remap={})=>pageRules('arcade','bindings',{controls,remap})

export const keyFlags=e=>({shift:e.shiftKey,ctrl:e.ctrlKey,alt:e.altKey,meta:e.metaKey,control:e.ctrlKey})
// "control" on a pointer has always included Command.
export const pointerFlags=e=>({...keyFlags(e),control:e.ctrlKey||e.metaKey})
export const wheelDelta=(e,rules)=>pageRules('wheel','',{
  units:e.deltaMode,delta:e.deltaY,page:e.currentTarget?.clientHeight
},rules)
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
export const rumbleEffect=cue=>player.rumbleEffect(...motors(cue))
export const pulse=(pad,cue)=>play(pad,...rumbleEffect(cue))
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
      const motor=pageRules('actions','motor',{hand:cue.hand,reached:xr},this.rules)
      reached=xr+(motor?this.hub.rumble(cue):0)
    }
    if(reached!==undefined)this.rules.hapticsReached(reached)
  }
  stop(){this.hub.stop()}
  inspect(){return {...JSON.parse(this.rules.inspectHaptics()),enabled:this.enabled}}
}
// One compiled capture session per canvas. DOM references and a pending
// browser promise stay on the page. The player matches physical presses,
// grant numbers, restoration modes and temporary loss policies.
export const cursorModes=['visible','hidden','captured']

export class PlayCursor {
  #rules
  #state
  #promise
  #dirty=true
  #closed=false
  #shape='default'
  constructor(surface,{lost,report=()=>{},signal}){
    this.surface=surface
    this.doc=surface.ownerDocument
    this.lost=lost
    this.report=report
    this.doc.addEventListener('pointerlockchange',()=>this.#event('changed'),{signal})
    this.doc.addEventListener('pointerlockerror',()=>{
      // Promise-capable implementations report rejection twice. Only the
      // promise names its request, so use the event for older browsers.
      if(this.#promise!==this.pending)this.#event('reject',{attempt:this.pending,error:'denied'})
    },{signal})
    signal?.addEventListener('abort',()=>{
      this.release()
      this.#closed=true
      this.#rules?.free()
    },{once:true})
  }
  get supported(){return typeof this.surface.requestPointerLock==='function'&&typeof this.doc.exitPointerLock==='function'}
  get owns(){return this.doc.pointerLockElement===this.surface}
  get locked(){return this.owns&&(this.acquired||this.pending!==null)}
  get active(){return this.#state?.active??false}
  get acquired(){return this.#state?.acquired??false}
  get pending(){return this.#state?.pending??null}
  get attempts(){return this.#state?.view.attempts??0}
  get held(){return this.#state?.held??null}
  get restore(){return this.#state?.restore??null}
  read(){
    return this.#state?{...this.#state.view}:{mode:'visible',actual:'visible',supported:this.supported,
      locked:false,pending:false,error:null,attempts:0}
  }
  lossPolicy(){return this.#state?.policy??{temporary:false,cancelOnLoss:false}}
  #event(mode,fields){
    // Events may arrive before the first worker response, or after abort.
    if(!player||this.#closed)return
    this.#rules??=new player.InputRules()
    const plan=pageRules('pointerLock',mode,{
      owns:this.owns,occupied:!!this.doc.pointerLockElement,supported:this.supported,
      activation:this.doc.defaultView?.navigator?.userActivation?.isActive,...fields
    },this.#rules)
    if(!plan)return
    this.#state=plan
    this.#draw()
    if(plan.exit)this.doc.exitPointerLock()
    if(plan.report)this.report(plan.report)
    if(plan.lost){this.lost(plan.lost);this.report(this.read())}
    if(plan.ask)this.#request(plan.ask)
    return plan
  }
  #request(attempt){
    const reject=error=>this.#event('reject',{attempt,error:error?.name||'denied'})
    try{
      const p=this.surface.requestPointerLock()
      if(!p?.then)return
      this.#promise=attempt
      p.then(()=>{
        if(this.#closed){if(this.owns)this.doc.exitPointerLock();return}
        this.#event('granted',{attempt})
      },reject)
    }catch(error){reject(error)}
  }
  // The interface is one picture for the browser, so it says itself what the mouse is over.
  point(shape='default'){this.#shape=shape;this.#draw()}
  #draw(){
    const actual=this.#state?.view.actual??'visible',style=actual==='visible'?(this.#shape==='default'?'':this.#shape):'none'
    if(this.surface.style.cursor!==style)this.surface.style.cursor=style
  }
  press(event){
    if(event.pointerType!=='mouse'||(event.type==='pointermove'&&!this.held))return
    return this.#event('press',{device:event.pointerType,type:event.type,id:event.pointerId,
      button:event.button,buttons:event.buttons,x:event.clientX,y:event.clientY})?.up
  }
  drag(button,cancelOnLoss=false){this.#event('drag',{button,cancelOnLoss})}
  dragBy(dx,dy){
    if(!this.#rules||this.#closed||!this.restore)return
    return pageRules('pointerLock','motion',{owns:this.owns,dx,dy},this.#rules)??undefined
  }
  endDrag(button){return this.#event('end',{button})?.up}
  set(cursor){return !!this.#event('set',{cursor})}
  arm(event){
    this.#dirty=true
    this.#event('arm',{trusted:event.isTrusted,repeat:event.repeat,composing:event.isComposing,
      type:event.type,code:event.code,device:event.pointerType,...keyFlags(event)})
  }
  sync(active){
    if(!this.#dirty&&this.active===active)return
    this.#dirty=false
    this.#event('sync',{active})
  }
  release(){this.#event('release')}
}

// Tracked device samples and UI feedback cross the bridge as one batch.
// Filtering, controller bindings, edges and the replay record live together
// in the compiled player. Nothing is allocated on a page that never enters XR.
export const trackedDevice=(mode,fields)=>pageRules('tracked',mode,fields)
export const quantizeXrFrame=meta=>meta?trackedDevice('quantize',{meta}):null
export class XrInput {
  constructor(){this.lastPointer=null}
  reset(){this.detach()}
  detach(queue){this.poll(null,null,{},queue)}
  poll(meta,map,{menu=false,uiActive=false,time=0,comfort,onSnapTurn}={},queue,route){
    if(!meta&&!this.rules)return {analog:{},xr:null,pulse:null,pointer:null}
    this.rules??=new player.InputRules()
    const out=JSON.parse(this.rules.surfaceIntent(JSON.stringify({
      op:'surface',kind:'tracked',mode:'poll',meta,map,menu,uiActive,time,comfort,queue:!!queue,route:!!route,
    })))
    for(const [source,binding,down] of out.actions)queue?.set(source,binding,down)
    for(const message of out.events)route?.(message)
    if(out.snap)onSnapTurn?.(...out.snap)
    this.lastPointer=out.sample.pointer
    return out.sample
  }
}

/**
 * Chrome on macOS stops the page for 30 to 45 ms, once, when it first looks
 * again at what lies under a resting mouse. It does so in the first frame after
 * a change of layout, which used to be the one where the opening menu gives way
 * to the game. With the first mouse event `node` gets another size, so that
 * the wait falls into the menu or into loading. No player sees `node`.
 */
export function lookUnderMouse(page,node){
  const types=['pointermove','pointerdown'],first={capture:true}
  const begin=e=>{
    if(e.pointerType!=='mouse')return
    for(const type of types)page.removeEventListener(type,begin,first)
    node.style.height='2px'
  }
  for(const type of types)page.addEventListener(type,begin,first)
}
