// Devices feed the game's checked mapping. The server repeats the ownership
// checks, merges each seat's held levels and assigns a canonical input tick.
import * as devices from './input.mjs'
const {ActionQueue,PadHub,Haptics,keyName,pointerName,padNames,clamp}=devices
// The network shell can join an older sealed player. Its input module
// predates cursor policy and has always supplied a free pointer.
const PlayCursor=devices.PlayCursor??class {
  read(){return {mode:'visible',actual:'visible',supported:false,locked:false,pending:false,attempts:0,error:null}}
  release(){}
  arm(){}
  sync(){}
  set(mode){return mode==='visible'}
}

// Its input rules also ran in the page. Newer ones live in the player module.
export const connectInput=devices.connect??(()=>{})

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
  #events=[]
  #keys=new ActionQueue()
  #shared=!!this.#keys.rules?.boundWith
  #pad=new PadHub(this.#keys)
  #haptics=new Haptics(this.#pad)
  #aim=[0,0]
  #pulse=Object.create(null)
  #sent='{}'
  #axes
  #map
  #cursor
  #cursorDefault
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
    this.#axes=new Set(peer.slot.axes)
    const map=JSON.parse(peer.game.bindings(JSON.stringify(layout??null),'{}'))
    map.bindings=map.bindings.filter(b=>this.#axes.has(b.id))
    this.#map=map
    if(this.#shared)this.#keys.rules.controls(JSON.stringify(map))
    this.#cursor=new PlayCursor(surface,{
      signal:this.#listening.signal,
      lost:()=>{if(this.#active())this.#execute('pause',{})}
    })
    // A split seat can operate buttons without owning the look axes.
    this.#cursorDefault=map.look&&!this.#axes.has('lookX')&&!this.#axes.has('lookY')?'visible':map.cursor||'visible'
    this.#cursor.set(this.#cursorDefault)
    this.#devices()
  }
  get cursor(){return this.#cursor.read()}
  arm(event){this.#cursor.arm(event)}
  #inGame(){
    return this.#active()&&this.#focused&&!document.hidden&&!this.modal&&!this.editing&&
      !this.#peer.spectator&&this.#peer.controller&&!this.#peer.disconnected&&!this.#peer.game.ended()&&
      !['paused','expired'].includes(this.#peer.clock?.state)
  }
  reset(){
    this.#cursor.release()
    this.#keys.clear()
    this.#pad.reset()
    this.#haptics.stop()
    this.#aim=[0,0]
    this.#pulse=Object.create(null)
    this.#events=[{type:'cancel',source:'device'}]
  }
  forget(){
    this.reset()
    this.levels={}
    this.#sent='{}'
  }
  close(){
    this.#listening.abort()
    this.#mirror.replaceChildren()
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
    if(!this.#active())return
    const last=this.#events.at(-1)
    if(event.type==='pointermove'&&last?.type==='pointermove'&&last.id===event.id)this.#events.pop()
    if(this.#events.length>=96){
      if(event.type==='pointermove')return
      this.reset()
    }
    this.#events.push({source:'device',...event})
  }
  drain(){
    const events=this.#events
    this.#events=[]
    return events
  }
  #devices(){
    const on=(target,type,fn,options)=>target.addEventListener(type,fn,{...options,signal:this.#listening.signal})
    const binding=code=>this.#map.bindings.find(b=>b.keys.includes(code))
    on(window,'keydown',e=>{
      if(!this.#active()||e.isComposing||e.defaultPrevented)return
      if(this.editing&&e.key.length===1)return
      if(e.target!==this.#entry&&e.target!==this.#surface&&e.target!==document.body)return
      this.#focused=true
      const claimed=this.#shared&&this.#inGame()&&this.#keys.keyDown(e)
      if(e.altKey||e.ctrlKey||e.metaKey)return
      this.#unlock()
      if(e.code==='Escape'&&this.#cursor.locked){
        e.preventDefault()
        this.#execute('pause',{})
        return
      }
      if(!this.editing)this.arm(e)
      const action=this.#shared?claimed:binding(e.code)
      if(action||e.code.startsWith('Arrow')||['Tab','Space','Enter','Backspace','Escape'].includes(e.code))e.preventDefault()
      if(e.repeat||claimed)return
      if(!this.modal&&!this.editing&&action)this.#keys.set('key'+e.code,action,true)
      else this.#route({type:'key',key:e.code,shift:e.shiftKey,...devices.keyFlags?.(e)})
    })
    on(window,'keyup',e=>{
      if(this.#shared){this.#keys.keyUp(e);return}
      const action=binding(e.code)
      if(action)this.#keys.set('key'+e.code,action,false)
    })
    on(this.#entry,'input',e=>{
      if(!e.isComposing&&e.data){this.#route({type:'text',text:e.data});this.#entry.value=''}
    })
    on(this.#entry,'compositionupdate',e=>this.#route({type:'composition',text:e.data}))
    on(this.#entry,'compositionend',e=>{this.#route({type:'compositionend',text:e.data});this.#entry.value=''})
    on(this.#surface,'contextmenu',e=>e.preventDefault())
    on(this.#surface,'wheel',e=>{
      e.preventDefault()
      this.#route({type:'wheel',x:e.clientX,y:e.clientY,delta:e.deltaY,...devices.pointerFlags?.(e)})
    },{passive:false})
    on(document,'mousemove',e=>{
      if(!this.#cursor.locked||!this.#inGame()||!this.#map.look)return
      const factor=.034*this.#map.sensitivity
      this.#aim[0]=clamp(this.#aim[0]+e.movementX*factor)
      this.#aim[1]=clamp(this.#aim[1]+e.movementY*(this.#map.invertY?1:-1)*factor)
    })
    for(const event of ['mousedown','mouseup'])on(document,event,e=>{
      if(!this.#cursor.locked||!this.#inGame())return
      if(this.#shared){this.#keys.button(e.button,undefined,event==='mousedown',this.#keys.modifiers(e));return}
      const b=this.#map.bindings.find(b=>b.mouse===e.button)
      if(b)this.#keys.set('mouse'+e.button,b,event==='mousedown')
    })
    for(const type of ['pointerdown','pointerup','pointercancel','pointermove']){
      on(this.#surface,type,e=>{
        if(!this.#active())return
        const {clientX:x,clientY:y,pointerType:device,pointerId:id,button}=e
        if(device==='mouse'&&this.#cursor.locked)return
        if(type==='pointerdown'){
          this.arm(e)
          this.#focused=true
          this.#unlock()
          this.#surface.focus({preventScroll:true})
          this.#surface.setPointerCapture(id)
        }
        if(type==='pointercancel')this.reset()
        const modifiers=this.#shared&&type==='pointerdown'?this.#keys.modifiers(e):undefined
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
      if(cue?.seat!==undefined&&cue.seat!==this.#peer.seat)return
      const {seat:_,...local}=cue||{}
      this.#haptics.events([{...e,detail:local}],this.#peer.tick,{live:!e.recovered&&this.#inGame()})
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
  #command(c){
    this.commands++
    if(c.kind==='input'){
      if(this.#axes.has(c.name))this.#pulse[c.name]=c.value
      else this.withheld++
    }else if(c.kind==='event'){
      if(this.#peer.slot.ui&&(this.#pulse.uiEvents?.length??0)<16)(this.#pulse.uiEvents??=[]).push(c.event)
      else this.withheld++
    }else if(c.kind==='platform'){
      const d=c.data||{}
      if(c.name==='cursor'){
        if(!this.#cursor.set(d.mode==='default'?this.#cursorDefault:d.mode))this.#error('Invalid cursor mode')
      }else if(c.name==='axis'){
        if(!this.#axes.has(d.name)){this.withheld++;return}
        const level=clamp(d.value)
        const source='ui'+d.name
        const old=this.#keys.sources.get(source)
        if(old&&old.sign!==level)this.#keys.set(source,old,false)
        if(level)this.#keys.set(source,{id:d.name,sign:level,action:this.#map.bindings.some(b=>b.id===d.name&&b.action)},true)
      }else this.#execute(c.name,d)
    }
  }
  feedback(packet,events){
    if(!packet)return
    if((packet.modal&&!this.modal)||(packet.editing&&!this.editing))this.reset()
    this.#feedback=packet
    this.#access(packet)
    for(const err of packet.errors||[])this.#error(err)
    if(!this.#active())return
    if(!packet.modal&&!packet.editing)for(const [i,e] of events.entries()){
      if(e.type==='pointermove'&&!packet.input?.[i]&&this.#map.look){
        const factor=(e.device==='touch'?.059:.034)*this.#map.sensitivity
        this.#aim[0]=clamp(this.#aim[0]+e.dx*factor)
        this.#aim[1]=clamp(this.#aim[1]+e.dy*(this.#map.invertY?1:-1)*factor)
      }
      if(e.type!=='pointerdown'&&e.type!=='pointerup')continue
      if(this.#shared){
        if(e.type==='pointerup'||(this.#inGame()&&!packet.input?.[i]))
          this.#keys.button(e.button,e.device==='mouse'?undefined:String(e.id),e.type==='pointerdown',e.modifiers??0)
        continue
      }
      const action=this.#map.bindings.find(b=>b.mouse===e.button)
      if(action&&(e.type==='pointerup'||!packet.input?.[i]))
        this.#keys.set('point'+e.id+'-'+e.button,action,e.type==='pointerdown')
    }
    for(const command of packet.commands||[])this.#command(command)
  }
  sample(){
    const peer=this.#peer
    this.#cursor.sync(this.#inGame())
    if(peer.spectator||!peer.controller||peer.pending>=6||peer.game.ended()||peer.disconnected)return
    const active=this.#active()&&this.#focused&&!document.hidden
    let pads=[]
    if(active)try{pads=[...(navigator.getGamepads?.()||[])]}catch{}
    const menu=!active||this.modal||this.editing
    const analog=this.#pad.poll(pads,this.#map,menu,this.#keys,e=>this.#route(e))
    if(this.#aim[0]||this.#aim[1]){analog.lookX=this.#aim[0];analog.lookY=this.#aim[1]}
    this.#aim=[0,0]
    const current=menu?{}:this.#keys.sample(analog)
    const owned=Object.entries(current).filter(([id])=>this.#axes.has(id))
    const levels=Object.fromEntries(owned.sort(([a],[b])=>a<b?-1:a>b?1:0))
    const pulse=active?this.#pulse:{}
    this.#pulse=Object.create(null)
    const encoded=JSON.stringify(levels)
    if(!menu)this.#keys.commit()
    if(this.#sent===encoded&&!Object.keys(pulse).length)return
    this.#sent=Object.keys(pulse).length?null:encoded
    this.levels=levels
    this.submissions++
    return {...levels,...pulse}
  }
}
