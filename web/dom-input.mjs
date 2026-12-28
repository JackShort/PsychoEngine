// Compatibility adapter for older, DOM-based projects.
import {pageRules,ActionQueue,keyName,padNames,Haptics,pulse,still,systemKey} from './input.mjs'
export {keyName}
const $=id=>document.getElementById(id)
const touchCapable=()=>matchMedia('(pointer:coarse)').matches||navigator.maxTouchPoints>0
function selectMenu(direction){
  const root=document.querySelector('dialog[open]')||document
  const options=[...root.querySelectorAll('button,input,select,a[href]')].filter(el=>!el.disabled&&el.offsetWidth)
  if(!options.length)return
  const current=options.indexOf(document.activeElement)
  options[pageRules('arcade','navigate',{index:current,count:options.length,direction,cycle:true})].focus()
}

export class PlayerInput {
  constructor(surface,controls,prefs,callbacks){
    this.surface=surface
    this.controls=controls
    this.prefs=prefs
    this.api=callbacks
    this.queue=new ActionQueue((source,b,down,value)=>{
      if(source.startsWith('key')||source.startsWith('mouse'))this.record(source,{...b,sign:value},down)
    })
    this.points=new Map()
    this.device=this.decide('initialDevice',{touch:touchCapable()})
    this.trace=[]
    // This shell has one seat, served by whichever controller is in use.
    this.haptics=new Haptics({
      rumble:cue=>Number(this.decide('rumble',{seat:cue.seat,device:this.device})&&pulse(this.pad,cue)),
      stop:()=>still(this.pad)
    })
    this.deactivate()
    this.refresh()
    window.addEventListener('keydown',e=>this.key(e))
    window.addEventListener('keyup',e=>this.queue.keyUp(e))
    window.addEventListener('gamepaddisconnected',e=>{
      if(e.gamepad.index===this.padId)this.disconnect()
    })
    document.addEventListener('pointerlockchange',()=>{
      const lock=document.pointerLockElement===surface
      if(this.decide('lockChange',{wasLocked:this.locked,locked:lock,active:this.active}))this.api.pause()
      this.locked=lock
    })
    document.addEventListener('pointerlockerror',()=>this.lockError())
    surface.addEventListener('contextmenu',e=>e.preventDefault())
    surface.addEventListener('pointerdown',e=>this.pointerDown(e))
    surface.addEventListener('pointermove',e=>this.pointerMove(e))
    $('stick').addEventListener('pointerdown',e=>this.pointerDown(e,'move'))
    $('stick').addEventListener('pointermove',e=>this.pointerMove(e))
    for(const name of ['pointerup','pointercancel','lostpointercapture']){
      window.addEventListener(name,e=>this.pointerUp(e))
    }
    this.button($('prompt'),()=>this.promptBinding)
  }
  decide(mode,fields){return pageRules('arcade',mode,fields,this.queue.rules)}
  refresh(){
    const plan=this.decide('configure',{controls:this.controls,remap:this.prefs.keys})
    this.bindings=plan.bindings
    this.queue.rules.bind(JSON.stringify({bindings:this.bindings}))
    $('stick').hidden=!plan.walks
    $('touchActions').replaceChildren()
    for(const b of plan.touch){
      const el=document.createElement('button')
      el.dataset.ref=b.ref
      el.textContent=b.label
      el.setAttribute('aria-label',b.label)
      this.button(el,()=>b)
      $('touchActions').append(el)
    }
    document.body.dataset.touch=String(touchCapable()||this.device==='touch')
  }
  button(el,get){
    el.addEventListener('pointerdown',e=>{if(get())this.pointerDown(e,'button',get())})
    el.addEventListener('click',e=>{
      // Keyboard and assistive technology synthesize clicks without a pointerdown.
      const b=get()
      if(e.detail===0&&this.active&&b){
        this.press('button:'+b.ref,b,'keyboard')
        this.release('button:'+b.ref)
        this.surface.focus({preventScroll:true})
      }
    })
  }
  // Of the controller in use, or of the first one there is.
  get padNames(){
    const id=this.pad?.id||''
    if(this.names?.id!==id)this.names={id,buttons:padNames(id)}
    return this.names.buttons
  }
  prompt(id){
    const p=this.decide('prompt',{id,device:this.device,names:this.padNames})
    this.promptBinding=p.binding
    return p.label
  }
  remap(ref,code){
    const error=this.decide('remap',{ref,code})
    if(error)return error
    this.prefs.keys[ref]=code
    this.refresh()
    return ''
  }
  deactivate(){
    this.active=false
    this.decide('reset')
    this.queue.clear()
    for(const [id,p] of this.points)if(p.el.hasPointerCapture(id))p.el.releasePointerCapture(id)
    this.points.clear()
    this.haptics.stop()
    this.padId=-1
    this.last={}
    this.centerStick()
    if(document.pointerLockElement===this.surface)document.exitPointerLock()
  }
  activate(){
    this.decide("reset")
    this.active=true
    this.padId=-1
    this.surface.focus({preventScroll:true})
  }
  lockError(e){
    if(e)this.lastLockError=e.message||String(e)
    this.api.notice('Mouse capture is unavailable. Drag to look around.')
  }
  requestLock(){
    if(!this.decide('lock',{request:this.prefs.pointerLock,device:this.device,locked:this.locked}))return
    this.lastLockError=''
    try{this.surface.requestPointerLock()?.catch(e=>this.lockError(e))}catch(e){this.lockError(e)}
  }
  record(source,b,down){
    if(this.trace.length>=80)this.trace.shift()
    this.trace.push({at:Math.round(performance.now()),source,action:b.id,value:down?b.sign:0})
  }
  use(device){
    if(device===this.device)return
    this.device=device
    if(device==='touch')document.body.dataset.touch='true'
    this.api.device?.(device)
  }
  press(key,b,device){
    if(!this.active||!b||this.queue.sources.has(key))return
    this.use(device)
    this.queue.set(key,b,true)
    this.record(key,b,true)
  }
  release(key){
    const b=this.queue.sources.get(key)
    if(!b)return
    this.queue.set(key,b,false)
    this.record(key,b,false)
  }
  key(e){
    if(e.isComposing)return
    if(this.api.key(e))return
    const editing=!!e.target.closest?.('button,input,select,textarea,dialog,[contenteditable]')
    if(!this.decide('keyboard',{active:this.active,editing}))return
    if(!this.queue.keyDown(e))return
    if(!systemKey(e))e.preventDefault()
    if(!e.repeat)this.use('keyboard')
  }
  pointerDown(e,kind='look',binding){
    if(!this.active)return
    e.preventDefault()
    this.surface.focus({preventScroll:true})
    const touch=e.pointerType==='touch'
    this.use(touch?'touch':'mouse')
    const el=e.currentTarget
    if(!this.locked)try{el.setPointerCapture(e.pointerId)}catch{}
    const point={x:e.clientX,y:e.clientY,kind,el,touch}
    this.points.set(e.pointerId,point)
    if(kind==='button')this.press('touch:'+e.pointerId,binding,this.device)
    else if(kind==='move'){
      point.bounds=el.getBoundingClientRect()
      this.moveStick(point,e)
    } else if(!touch)this.mouse(e)
  }
  mouse(e){
    const flags=this.queue.modifiers(e)
    for(const [button,down] of this.decide('mouse',{buttons:e.buttons}))this.queue.button(button,undefined,down,flags)
  }
  pointerMove(e){
    if(!this.active)return
    const p=this.points.get(e.pointerId)
    if(p?.kind==='move')return this.moveStick(p,e)
    if(!this.locked&&p?.kind!=='look')return
    if(!p?.touch)this.mouse(e)
    const dx=this.locked?e.movementX:e.clientX-p.x
    const dy=this.locked?e.movementY:e.clientY-p.y
    if(p){p.x=e.clientX;p.y=e.clientY}
    const used=this.decide('drag',{x:dx,y:dy,width:innerWidth,sensitivity:this.prefs.sensitivity})
    if(used)this.use(p?.touch?'touch':'mouse')
  }
  pointerUp(e){
    const p=this.points.get(e.pointerId)
    if(!p)return
    this.points.delete(e.pointerId)
    if(p.kind==='move')this.centerStick()
    else if(p.kind==='button')this.release('touch:'+e.pointerId)
    else if(!p.touch)this.mouse({buttons:0})
  }
  moveStick(p,e){
    const {x,y,width:w,height:h}=p.bounds
    const [left,top]=this.decide('stick',{x:e.clientX-x,y:e.clientY-y,width:w,height:h})
    $('knob').style.transform='translate('+left+'px,'+top+'px)'
  }
  centerStick(){
    this.decide('center')
    $('knob').style.transform=''
  }
  releasePad(){
    for(const key of [...this.queue.sources.keys()])if(key.startsWith('pad:'))this.release(key)
  }
  disconnect(){
    const pause=this.decide('disconnect',{device:this.device,active:this.active})
    this.dropPad(pause)
  }
  dropPad(pause){
    this.padId=-1
    this.pad=null
    this.releasePad()
    if(pause){
      this.api.pause()
      this.api.notice('Controller disconnected')
    }
  }
  menuPad({menu,cycle,adjust}){
    if(!menu&&!cycle&&!adjust)return
    const el=document.activeElement
    const {action,direction}=this.decide('shell',{
      request:'controller',menu,cycle,adjust,interactive:!!el?.matches('button,input,a'),
      range:!!el?.matches('input[type=range]'),select:!!el?.matches('select'),
    })
    switch(action){
      case 'click':el.click();break
      case 'accept':case 'back':case 'pause':this.api[action]();break
      case 'cycle':selectMenu(direction);break
      case 'lower':case 'raise':
        if(action==='lower')el.stepDown();else el.stepUp()
        el.dispatchEvent(new Event('input',{bubbles:true}))
        break
      case 'select':
        el.selectedIndex=this.decide('navigate',{index:el.selectedIndex,direction,count:el.length})
        el.dispatchEvent(new Event('change',{bubbles:true}))
        break
    }
  }
  poll(){
    let pads
    try{pads=[...(navigator.getGamepads?.()||[])].filter(p=>p?.connected)}catch{return}
    if(!pads.length&&this.padId===-1)return
    const packet=this.decide('poll',{
      pads:pads.map(p=>({index:p.index,axes:Array.from(p.axes),buttons:Array.from(p.buttons,b=>b.pressed)})),
      active:this.active,device:this.device,deadzone:this.prefs.deadzone,
    })
    if(packet.disconnect)this.dropPad(packet.pause)
    if(packet.index==null)return
    this.pad=pads.find(p=>p.index===packet.index)
    this.padId=packet.index
    if(packet.changed){
      this.releasePad()
      this.api.pad?.()
    }
    if(packet.device)this.use(packet.device)
    for(const [source,binding,down] of packet.actions||[]){
      if(down)this.press(source,binding,packet.device)
      else this.release(source)
    }
    this.menuPad(packet)
  }
  sample(elapsed){
    const {sensitivity,invertY:invert}=this.prefs
    return this.last=this.queue.sample(this.decide('sample',{elapsed,sensitivity,invert}))
  }
  commit(){
    if(!this.active)return
    this.queue.commit()
    this.decide('commit')
  }
  inspect(){
    return {device:this.device,active:this.active,locked:!!this.locked,controller:this.padId,
      lockError:this.lastLockError,haptics:this.haptics.inspect(),bindings:this.bindings,trace:this.trace,dropped:this.queue.dropped,levels:this.last}
  }
}
