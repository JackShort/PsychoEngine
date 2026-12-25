// Compatibility adapter for older, DOM-based projects.
import {clamp,bindable,bindingSlots,pointerName,bindings,ActionQueue,radial,keyName,padNames,Haptics,pulse,still,systemKey} from './input.mjs'
export {keyName}
const $=id=>document.getElementById(id)
const touchCapable=()=>matchMedia('(pointer:coarse)').matches||navigator.maxTouchPoints>0
function selectMenu(direction){
  const root=document.querySelector('dialog[open]')||document
  const options=[...root.querySelectorAll('button,input,select,a[href]')].filter(el=>!el.disabled&&el.offsetWidth)
  if(!options.length)return
  const current=options.indexOf(document.activeElement)
  options[current<0?0:(current+direction+options.length)%options.length].focus()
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
    this.device=touchCapable()?'touch':'keyboard'
    this.trace=[]
    // This shell has one seat, served by whichever controller is in use.
    this.haptics=new Haptics({
      rumble:cue=>Number((cue.seat??0)===0&&this.device==='gamepad'&&pulse(this.pad,cue)),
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
      if(this.locked&&!lock&&this.active)this.api.pause()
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
  refresh(){
    this.bindings=bindings(this.controls,this.prefs.keys)
    this.queue.rules.bind(JSON.stringify({bindings:this.bindings}))
    this.keyMap=new Map()
    for(const b of this.bindings){
      for(const k of b.keys.flatMap(bindingSlots))if(!this.keyMap.has(k))this.keyMap.set(k,b)
      if(b.mouse!=null)this.keyMap.set('mouse '+b.mouse,b)
    }
    $('stick').hidden=this.controls.move===false
    $('touchActions').replaceChildren()
    for(const b of this.bindings.filter(b=>b.touch).sort((a,b)=>Number(!!b.action)-Number(!!a.action))){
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
    const b=this.bindings.find(b=>b.id===id&&b.action)
    this.promptBinding=b
    if(!b)return ''
    if(this.device==='touch')return b.label
    if(this.device==='gamepad')return this.padNames[b.button]||''
    return keyName(b.keys[0])||pointerName(b.mouse)
  }
  remap(ref,code){
    if(!bindable(code))return 'Choose a key, modifier or combination.'
    for(const slot of bindingSlots(code)){
      const current=this.keyMap.get(slot)
      if(current&&current.ref!==ref)return keyName(code)+' is assigned to '+current.label+'.'
    }
    this.prefs.keys[ref]=code
    this.refresh()
    return ''
  }
  deactivate(){
    this.active=false
    this.buttons=0
    this.queue.clear()
    for(const [id,p] of this.points)if(p.el.hasPointerCapture(id))p.el.releasePointerCapture(id)
    this.points.clear()
    this.haptics.stop()
    this.padId=-1
    this.padAxes=this.joy={}
    this.drag=[0,0]
    this.consumed=[0,0]
    this.last={}
    this.centerStick()
    if(document.pointerLockElement===this.surface)document.exitPointerLock()
  }
  activate(){
    this.active=true
    this.padId=-1
    this.surface.focus({preventScroll:true})
  }
  lockError(e){
    if(e)this.lastLockError=e.message||String(e)
    this.api.notice('Mouse capture is unavailable. Drag to look around.')
  }
  requestLock(){
    if(!this.controls.look||!this.prefs.pointerLock||this.device==='touch'||this.locked)return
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
    if(!this.active||e.target.closest?.('button,input,select,textarea,dialog,[contenteditable]'))return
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
    // Only physical transitions can start an action. Releasing a modifier
    // while dragging must not start a second action on the next move.
    const changed=this.buttons^e.buttons
    this.buttons=e.buttons
    for(const [button,mask] of [1,4,2,8,16].entries()){
      if(changed&mask)this.queue.button(button,undefined,!!(e.buttons&mask),this.queue.modifiers(e))
    }
  }
  pointerMove(e){
    if(!this.active)return
    const p=this.points.get(e.pointerId)
    if(p?.kind==='move')return this.moveStick(p,e)
    if(!this.locked&&p?.kind!=='look')return
    if(!p?.touch)this.mouse(e)
    if(!this.controls.look)return
    const dx=this.locked?e.movementX:e.clientX-p.x
    const dy=this.locked?e.movementY:e.clientY-p.y
    if(p){p.x=e.clientX;p.y=e.clientY}
    const scale=1.28/Math.max(360,innerWidth)*this.prefs.sensitivity
    this.drag[0]=clamp(this.drag[0]+dx*scale,-.22,.22)
    this.drag[1]=clamp(this.drag[1]-dy*scale,-.22,.22)
    this.use(p?.touch?'touch':'mouse')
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
    const [moveX,moveY]=radial((e.clientX-x-w/2)/(.36*w),-(e.clientY-y-h/2)/(.36*h),.08)
    this.joy={moveX,moveY}
    $('knob').style.transform='translate('+moveX*.31*w+'px,'+(-moveY*.31*h)+'px)'
  }
  centerStick(){
    this.joy={}
    $('knob').style.transform=''
  }
  releasePad(){
    for(const key of [...this.queue.sources.keys()])if(key.startsWith('pad:'))this.release(key)
    this.padAxes={}
  }
  disconnect(){
    this.padId=-1
    this.pad=null
    this.releasePad()
    if(this.active&&this.device==='gamepad'){
      this.api.pause()
      this.api.notice('Controller disconnected')
    }
  }
  menuPad(edge){
    if(edge(1))return this.api.back()
    if(edge(9))return this.api.accept()
    const el=document.activeElement
    if(edge(0))return el?.matches('button,input,a')?el.click():this.api.accept()
    if(edge(12)||edge(13))return selectMenu(edge(12)?-1:1)
    if(!edge(14)&&!edge(15))return
    const dir=edge(14)?-1:1
    if(el?.matches('input[type=range]')){
      dir<0?el.stepDown():el.stepUp()
      el.dispatchEvent(new Event('input',{bubbles:true}))
    }else if(el?.matches('select')){
      el.selectedIndex=clamp(el.selectedIndex+dir,0,el.length-1)
      el.dispatchEvent(new Event('change',{bubbles:true}))
    }else selectMenu(dir)
  }
  poll(){
    let pads
    try{pads=[...(navigator.getGamepads?.()||[])].filter(p=>p?.connected)}catch{return}
    const held=p=>p.buttons.some(b=>b.pressed)
    let pad=pads.find(p=>p.index===this.padId)
    if(!pad&&this.padId!==-1)this.disconnect()
    // Stay with the controller in use. Another one takes over when a button
    // is pressed on it while this one rests, and must then pass through neutral.
    if(!pad||!held(pad)){
      const next=pads.find(p=>p!==pad&&held(p))||pad||pads[0]
      if(next&&next!==pad){
        this.releasePad()
        this.pad=next
        this.padId=next.index
        this.api.pad?.()
        this.padButtons=next.buttons.map(b=>b.pressed)
        this.padBlocked=[true,true]
        return
      }
    }
    if(!pad)return
    this.pad=pad
    const buttons=pad.buttons.map(b=>b.pressed)
    const before=this.padButtons
    this.padButtons=buttons
    const edge=i=>buttons[i]&&!before[i]
    if(buttons.some((_,i)=>edge(i)))this.use('gamepad')
    if(!this.active)return this.menuPad(edge)
    if(edge(9))return this.api.pause()
    for(const b of this.bindings){
      if(!Number.isInteger(b.button))continue
      const key='pad:'+b.button
      if(edge(b.button))this.press(key,b,'gamepad')
      if(!buttons[b.button])this.release(key)
    }
    this.padAxes={}
    for(let i=0;i<2;i++){
      if(i?!this.controls.look:this.controls.move===false)continue
      const [x,y]=radial(pad.axes[2*i]||0,-(pad.axes[2*i+1]||0),this.prefs.deadzone)
      if(!x&&!y)this.padBlocked[i]=false
      if(this.padBlocked[i])continue
      const axis=i?'look':'move'
      this.padAxes[axis+'X']=x
      this.padAxes[axis+'Y']=y
      if(x||y)this.use('gamepad')
    }
  }
  sample(elapsed){
    const analog={...this.padAxes,...this.joy}
    const dt=clamp(elapsed,1/60,.2)
    this.consumed=this.drag.map(v=>clamp(v/dt)*dt)
    if(this.controls.look){
      analog.lookX=(analog.lookX||0)*this.prefs.sensitivity+this.consumed[0]/dt
      analog.lookY=(analog.lookY||0)*this.prefs.sensitivity+this.consumed[1]/dt
      if(this.prefs.invertY)analog.lookY*=-1
    }
    return this.last=this.queue.sample(analog)
  }
  commit(){
    if(!this.active)return
    this.queue.commit()
    this.drag=this.drag.map((v,i)=>v-this.consumed[i])
  }
  inspect(){
    return {device:this.device,active:this.active,locked:!!this.locked,controller:this.padId,
      lockError:this.lastLockError,haptics:this.haptics.inspect(),bindings:this.bindings,trace:this.trace,dropped:this.queue.dropped,levels:this.last}
  }
}
