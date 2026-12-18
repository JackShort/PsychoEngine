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
  constructor(){this.reset()}
  reset(){
    this.id=null
    this.pressed=[]
    this.blocked=new Set()
    this.neutral=[false,false]
    this.mapped=new Map()
    this.menu=null
  }
  detach(queue){
    for(const [index,binding] of this.mapped)queue.set('pad'+index,binding,false)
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
      const action=map.bindings.find(item=>item.button===i)
      if(action&&!menu){
        queue.set('pad'+i,action,down)
        if(down)this.mapped.set(i,action)
        else this.mapped.delete(i)
      }else if(down&&keys[i]&&(menu||i===9))route({type:'gamepad',key:keys[i]})
    }
    if(!menu)for(const [offset,base] of [[0,'move'],[2,'look']]){
      if(!map[base])continue
      const [x,y]=radial(pad.axes[offset]||0,pad.axes[offset+1]||0,map[base+'Deadzone'])
      if(!x&&!y)this.neutral[offset/2]=true
      if(!this.neutral[offset/2])continue
      analog[base+'X']=x;analog[base+'Y']=base==='look'&&map.invertY?y:-y
    }
    return analog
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
