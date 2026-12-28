// Devices feed the game's checked mapping. The server repeats the ownership
// checks, merges each seat's held levels and assigns a canonical input tick.
import * as devices from './input.mjs'
const {ActionQueue,PadHub,Haptics,keyName,pointerName,padNames,PlayCursor}=devices
let bindings
export function connectInput(player){bindings=player;devices.connect(player)}

const visible=(el,name,value)=>{
  if(value==null)el.removeAttribute(name)
  else el.setAttribute(name,String(value))
}
export class SeatControls{
  #surface
  #entry
  #mirror
  #peer
  #active
  #unlock
  #execute
  #error
  #rules=new bindings.NetSession()
  #call(kind,data={}){
    return JSON.parse(this.#rules.command('seat_'+kind,JSON.stringify(data)))
  }
  #context(){
    const p=this.#peer
    return {active:this.#active(),focused:this.#focused,hidden:document.hidden,clock:p.clock?.state,
      spectator:p.spectator,controller:p.controller,disconnected:p.disconnected,ended:p.game.ended(),
      pending:p.pending,seat:p.seat}
  }
  #keys=new ActionQueue()
  #pad=new PadHub(this.#keys)
  #haptics=new Haptics(this.#pad)
  #map
  #cursor
  #listening=new AbortController()
  #focused=true
  #feedback={}
  #semantics=[]
  submissions=0
  commands=0
  withheld=0
  levels={}
  constructor(peer,{layout,surface,entry,mirror,active,unlock,execute,error}){
    this.#peer=peer
    this.#surface=surface
    this.#entry=entry
    this.#mirror=mirror
    this.#active=active
    this.#unlock=unlock
    this.#execute=execute
    this.#error=error
    const map=JSON.parse(peer.game.bindings(JSON.stringify(layout??null),'{}'))
    const plan=this.#call('configure',{map,slot:peer.slot})
    this.#map=plan.map
    this.#keys.rules.controls(JSON.stringify(this.#map))
    this.#cursor=new PlayCursor(surface,{
      signal:this.#listening.signal,
      lost:()=>{if(this.#active())this.#execute('pause',{})}
    })
    // A split seat can operate buttons without owning the look axes.
    this.#cursor.set(plan.cursor)
    this.#devices()
  }
  get cursor(){return this.#cursor.read()}
  arm(event){this.#cursor.arm(event)}
  #inGame(){return this.#call('active',{context:this.#context()})}
  #release(){
    this.#cursor.release()
    this.#keys.clear()
    this.#pad.reset()
    this.#haptics.stop()
  }
  reset(){
    this.#release()
    this.#call('reset')
  }
  forget(){
    this.#release()
    this.#call('reset',{forget:true})
    this.levels={}
  }
  close(){
    this.#listening.abort()
    this.#mirror.replaceChildren()
    this.#rules.free()
    this.#keys.rules.free()
  }
  get editing(){return !!this.#feedback.editing}
  get modal(){return !!this.#feedback.modal}
  get controller(){return this.#pad.controller}
  get bindings(){
    const names=this.controller?.buttons||padNames()
    return this.#map.bindings.map(b=>({
      ...b,devices:[...(b.keys||[]).map(keyName),pointerName(b.mouse),names[b.button]&&'Pad '+names[b.button]].filter(Boolean)
    }))
  }
  report(){
    const f=this.#feedback
    return {ui:{backend:'wgpu',stack:f.stack,focus:f.focus,modal:f.modal,editing:f.editing,
                digest:f.digest,semantics:this.#semantics,commands:this.commands},
      input:{cursor:this.cursor,levels:this.levels,active:this.#active(),focused:this.#focused,hidden:document.hidden,bindings:this.bindings,submitted:this.submissions,
              dropped:this.#keys.dropped,withheld:this.withheld,padConnected:this.#pad.connected,pads:this.#pad.inspect(),haptics:this.#haptics.inspect()}}
  }
  #route(event){
    if(this.#call('queue',{active:this.#active(),event})?.reset)this.#release()
  }
  drain(){return this.#call('drain')}
  #devices(){
    const on=(target,type,fn,options)=>target.addEventListener(type,fn,{...options,signal:this.#listening.signal})
    on(window,'keydown',e=>{
      const plan=this.#call('key',{context:this.#context(),code:e.code,prevented:e.defaultPrevented,
        locked:this.#cursor.locked,composing:e.isComposing,repeat:e.repeat,printable:e.key.length===1,
        system:!!(e.altKey||e.ctrlKey||e.metaKey),eligible:e.target===this.#entry||e.target===this.#surface||e.target===document.body})
      if(!plan)return
      this.#focused=true
      const claimed=plan.capture&&this.#keys.keyDown(e)
      if(plan.system)return
      this.#unlock()
      if(plan.pause){e.preventDefault();this.#execute('pause',{});return}
      if(plan.arm)this.arm(e)
      if(plan.prevent||claimed)e.preventDefault()
      if(plan.route&&!claimed)this.#route({type:'key',key:e.code,...devices.keyFlags(e)})
    })
    on(window,'keyup',e=>this.#keys.keyUp(e))
    on(this.#entry,'input',e=>{
      if(!e.isComposing&&e.data){this.#route({type:'text',text:e.data});this.#entry.value=''}
    })
    on(this.#entry,'compositionupdate',e=>this.#route({type:'composition',text:e.data}))
    on(this.#entry,'compositionend',e=>{this.#route({type:'compositionend',text:e.data});this.#entry.value=''})
    on(this.#surface,'contextmenu',e=>e.preventDefault())
    on(this.#surface,'wheel',e=>{
      e.preventDefault()
      this.#route({type:'wheel',x:e.clientX,y:e.clientY,delta:devices.wheelDelta(e),...devices.pointerFlags?.(e)})
    },{passive:false})
    on(document,'mousemove',e=>{
      if(this.#cursor.locked)this.#call('motion',{context:this.#context(),locked:true,dx:e.movementX,dy:e.movementY})
    })
    for(const event of ['mousedown','mouseup'])on(document,event,e=>{
      if(this.#cursor.locked&&this.#inGame())this.#keys.button(e.button,undefined,event==='mousedown',this.#keys.modifiers(e))
    })
    for(const type of ['pointerdown','pointerup','pointercancel','pointermove']){
      on(this.#surface,type,e=>{
        if(!this.#active())return
        const {clientX:x,clientY:y,pointerType:device,pointerId:id,button}=e
        const plan=this.#call('pointer',{context:this.#context(),kind:type,device,locked:this.#cursor.locked})
        if(!plan.route)return
        if(plan.capture){
          this.arm(e)
          this.#focused=true
          this.#unlock()
          this.#surface.focus({preventScroll:true})
          this.#surface.setPointerCapture(id)
        }
        if(plan.reset)this.reset()
        const modifiers=plan.capture?this.#keys.modifiers(e):undefined
        this.#route({type,x,y,device,id,button,shift:e.shiftKey,control:e.ctrlKey||e.metaKey,...devices.pointerFlags?.(e),modifiers,
          dx:e.movementX,dy:e.movementY})
      })
    }
    on(window,'blur',()=>{
      this.#focused=false
      const grabbed=this.#cursor.locked||this.#cursor.pending
      this.reset()
      if(grabbed&&this.#active())this.#execute('pause',{})
    })
    on(window,'pagehide',()=>this.reset())
    on(window,'focus',()=>{this.#focused=true})
    on(window,'gamepaddisconnected',e=>this.#pad.drop(e.gamepad?.index,this.#keys))
    // Committed `haptic` cues arrive with the other effects. One aimed at a
    // seat shakes only that peer's controllers. All local pads share its seat.
    on(document,'network-event',({detail:e})=>{
      if(e?.kind!=='haptic')return
      let cue
      try{cue=JSON.parse(e.detail)}catch{return}
      const plan=this.#call('haptic',{context:this.#context(),cue,recovered:e.recovered})
      if(plan)this.#haptics.events([{...e,detail:plan.cue}],this.#peer.tick,{live:plan.live})
    })
    on(document,'visibilitychange',()=>{if(document.hidden)this.reset()})
  }
  #access(packet){
    if(packet.locale&&document.documentElement.lang!==packet.locale)document.documentElement.lang=packet.locale
    const mirror=this.#mirror
    if(packet.semantics){
      this.#semantics=packet.semantics
      const old=new Map([...mirror.children].map(el=>[el.dataset.node,el]))
      const next=[]
      for(const n of this.#semantics){
        let el=old.get(n.id)
        if(!el||(el.tagName==='BUTTON')!==!!n.interactive){
          el=document.createElement(n.interactive?'button':'div')
          el.dataset.node=n.id
          el.id='a11y-'+encodeURIComponent(n.id)
          if(n.interactive){
            el.tabIndex=-1
            el.onclick=()=>{this.#unlock();this.#route({type:'activate',node:n.id,source:'accessibility'})}
          }
        }
        visible(el,'role',n.role==='text'?'group':n.role)
        visible(el,'aria-live',n.live||null)
        visible(el,'aria-disabled',!!n.disabled)
        visible(el,'aria-checked',n.checked)
        visible(el,'aria-selected',n.selected||n.role==='option'?!!n.selected:null)
        if(el.textContent!==n.name)el.textContent=n.name
        next.push(el)
      }
      if(next.length!==mirror.children.length||next.some((e,i)=>mirror.children[i]!==e))mirror.replaceChildren(...next)
    }
    const focus=this.#semantics.find(n=>n.id===packet.focus)
    visible(this.#surface,'aria-activedescendant',focus?'a11y-'+encodeURIComponent(focus.id):null)
    if(!this.#active())return
    if(packet.editing&&document.activeElement!==this.#entry)this.#entry.focus({preventScroll:true})
    else if(!packet.editing&&document.activeElement===this.#entry)this.#surface.focus({preventScroll:true})
  }
  feedback(packet,events){
    if(!packet)return
    const plan=this.#call('feedback',{packet,events,context:this.#context()})
    if(plan.reset)this.#release()
    this.#feedback=packet
    this.#access(packet)
    for(const err of packet.errors||[])this.#error(err)
    this.commands+=plan.commands
    this.withheld+=plan.withheld
    for(const action of plan.actions){
      switch(action.action){
        case 'button':{
          const event=events[action.index]
          this.#keys.button(event.button,action.pointer?String(event.id):undefined,action.down,event.modifiers??0)
          break
        }
        case 'axis':this.#keys.rules.axis(action.name,action.level);break
        case 'cursor':if(!this.#cursor.set(action.mode))this.#error('Invalid cursor mode');break
        case 'platform':this.#execute(action.name,action.data);break
      }
    }
  }
  sample(){
    const plan=this.#call('poll',{context:this.#context()})
    this.#cursor.sync(plan.live)
    if(!plan.sample)return
    let pads=[]
    if(plan.active)try{pads=[...(navigator.getGamepads?.()||[])]}catch{}
    const analog=this.#pad.poll(pads,this.#map,plan.menu,this.#keys,e=>this.#route(e))
    if(plan.aim)Object.assign(analog,plan.aim)
    const levels=plan.menu?{}:this.#keys.sample(analog)
    if(!plan.menu)this.#keys.commit()
    const result=this.#call('submit',{levels,active:plan.active})
    if(!result)return
    this.levels=result.levels
    this.submissions++
    return result.input
  }
}
