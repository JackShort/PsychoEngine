export const keyDefaults={
   selectAll:'KeyA',advance:'KeyG',hold:'KeyH',regroup:'KeyB',rally:'KeyR',pause:'Space',focus:'KeyF',
   overview:'Home',queue:'KeyC',hideMarks:'KeyV',faster:'Period',slower:'Comma',
   rotateLeft:'KeyQ',rotateRight:'KeyE',zoomIn:'Equal',zoomOut:'Minus',
   up:'ArrowUp',down:'ArrowDown',left:'ArrowLeft',right:'ArrowRight'
}
export const keyName=code=>code.replace(/^Key|^Digit/,'').replace('Arrow','').replace('Equal','+').replace('Minus','−').replace('Comma',',').replace('Period','.')
const clamp=(x,a,b)=>Math.max(a,Math.min(x,b))
const length=(p,q)=>Math.hypot(p.x-q.x,p.y-q.y)
const interactive=el=>el?.matches('input,textarea,select,[contenteditable=true]')
export class Controls {
  constructor(api){
    this.api=api
    const {world:w,overlay,$}=api
    this.keys=new Set()
    this.points=new Map()
    this.down=null
    this.peek=null
    this.padId=-1;this.latch=[]
    this.cursor=[innerWidth/2,innerHeight/2]
    this.lastTap=0
    const surface=$('valley')
    surface.addEventListener('contextmenu',e=>e.preventDefault())
    surface.addEventListener('pointerdown',e=>this.press(e))
    surface.addEventListener('pointermove',e=>this.move(e))
    surface.addEventListener('pointerup',e=>this.release(e))
    surface.addEventListener('pointercancel',()=>this.clear())
    surface.addEventListener('lostpointercapture',e=>{if(this.points.has(e.pointerId))this.clear()})
    surface.addEventListener('wheel',e=>{
       if(!w.canMove)return
       e.preventDefault()
       w.camera.zoom(clamp(e.deltaY*(e.deltaMode===1?16:1),-190,190))
    },{passive:false})
    window.addEventListener('keydown',e=>this.key(e))
    window.addEventListener('keyup',e=>this.keys.delete(e.code))
    window.addEventListener('gamepaddisconnected',()=>{this.padId=-1;this.latch=[];overlay.cursor=null})
    const map=$('map')
    const travel=e=>{
       if(!w.canMove)return
       const b=map.getBoundingClientRect()
       const x=(e.clientX-b.x)/b.width*109.714-54.857
       const z=(e.clientY-b.y)/b.height*109.714-54.857
       if(e.button===2)this.destination([x,z])
       else w.camera.moveTo(x,z)
    }
    map.addEventListener('pointerdown',e=>{map.setPointerCapture(e.pointerId);travel(e)})
    map.addEventListener('pointermove',e=>{if(e.buttons===1&&map.hasPointerCapture(e.pointerId))travel(e)})
    map.addEventListener('contextmenu',e=>e.preventDefault())
  }
  clear(){
    this.keys?.clear()
    this.points?.clear()
    this.down=null;this.peek=null
    this.api.overlay.drag=null;this.api.overlay.cursor=null
    this.padId=-1;this.latch=[]
  }
  destination(point,orient,append=false) {
    const {world:w,toast,order,overlay}=this.api
    if(!point || overlay.blocked(...point)){toast('No clear route · choose open ground');return}
    if(!w.human){w.camera.moveTo(...point);return}
    const params={point:point.map(n=>Math.round(n*100)),append}
    if(orient){
      const [x,z]=orient.map((v,i)=>v-point[i]),d=Math.hypot(x,z)
      if(d>.16)params.facing=[Math.round(x/d*1000),Math.round(z/d*1000)]
    }
    order('move',params)
  }
  press(e){
    const {world:w,$,overlay}=this.api
    if(!w.canMove)return
    const p={x:e.clientX,y:e.clientY}
    overlay.cursor=null
    $('valley').focus({preventScroll:true})
    e.currentTarget.setPointerCapture(e.pointerId)
    this.points.set(e.pointerId,p)
    if(this.points.size>=2){this.down=null;overlay.drag=null;this.peek=this.touch();return}
    const touch=e.pointerType==='touch'
    let kind='box'
    if(e.button===1||e.altKey)kind='orbit'
    else if(e.button===2)kind=w.selected.length&&w.human?'face':'orbit'
    else if(touch)kind='pan'
    else if(e.ctrlKey)kind='pan'
    this.down={kind,...p,a:p.x,b:p.y,time:performance.now(),touch,pointer:e.pointerId,shift:e.shiftKey,secondary:e.button===2}
  }
  touch(){
    const [a,b]=this.points.values()
    return {x:(a.x+b.x)/2,y:(a.y+b.y)/2,distance:Math.max(10,length(a,b)),angle:Math.atan2(a.y-b.y,a.x-b.x)}
  }
  move(e){
    const {world:w,overlay}=this.api
    if(!w.canMove)return
    const p={x:e.clientX,y:e.clientY}
    if(!this.points.has(e.pointerId))return
    this.points.set(e.pointerId,p)
    if(this.points.size===2&&this.peek){
       const span=this.touch()
       w.camera.zoom(Math.log(this.peek.distance/span.distance)*710)
       const d=span.angle-this.peek.angle
       w.camera.orbit(Math.atan2(Math.sin(d),Math.cos(d))*192,(span.y-this.peek.y)*.37)
       w.camera.pan(this.peek.x-span.x,this.peek.y-span.y)
       this.peek=span
       return
    }
    const drag=this.down
    if(!drag||drag.pointer!==e.pointerId)return
    const dx=p.x-drag.a,dy=p.y-drag.b
    drag.a=p.x;drag.b=p.y
    if(length(p,drag)<6&&!drag.moved)return
    if(drag.touch&&!drag.moved&&performance.now()-drag.time>345){
       drag.kind=w.human&&w.selected.length?'face':'box'
    }
    drag.moved=true
    if(drag.kind==='pan')w.camera.pan(-dx,-dy)
    else if(drag.kind==='orbit')w.camera.orbit(dx,-dy)
    else overlay.drag=drag
  }
  release(e){
    const {world:w,overlay,select}=this.api
    this.points.delete(e.pointerId)
    this.peek=null
    const d=this.down
    this.down=null;overlay.drag=null
    if(!w.canMove||!d||e.pointerId!==d.pointer)return
    if(!d.moved){
       const now=performance.now()
       this.activate(d.x,d.y,d.shift||e.shiftKey,d.secondary,now-this.lastTap<314)
       this.lastTap=now;return
    }
    if(d.kind==='face'){
       this.destination(w.camera.ray(d.x,d.y),w.camera.ray(d.a,d.b),d.shift||e.shiftKey)
    }else if(d.kind==='box'){
       const ids=new Set()
       for(const [x,y,_,i] of overlay.spots){
         if((x-d.x)*(x-d.a)<=0&&(y-d.y)*(y-d.b)<=0&&(!w.human||w.hud.groups[i].t===w.squad))ids.add(i)
       }
       select([...ids],d.shift)
    }
  }
  activate(x,y,append=false,secondary=false,double=false){
    const {world:w,select,overlay,order}=this.api
    const i=overlay.groupAt(x,y)
    if(i>=0){
        const group=w.hud.groups[i]
        if(w.human&&group.t!==w.squad&&w.selected.length){order('engage',{target:i,append});return}
        if(!secondary||!w.human){
          select([i],append)
          if(double&&(group.t===w.squad||!w.human))w.camera.focus(i,w.hud,true)
          return
        }
    }
    if(w.human&&w.selected.length)this.destination(w.camera.ray(x,y),null,append)
    else if(!w.human&&double){
       const point=w.camera.ray(x,y)
       if(point)w.camera.moveTo(...point)
    }else select([])
  }
  key(e){
    const {modal,panels,world:w,$,select,choose}=this.api
    if(e.isComposing||e.metaKey||e.ctrlKey)return
    if(panels.capture){e.preventDefault();panels.capture(e.code);return}
    if(modal.open)return
    if(e.code==='F1'||e.code==='Slash'){
       e.preventDefault()
       if(w.mode==='menu'||w.playing)panels.guide()
       return
    }
    if(w.mode==='menu'){
       if(e.code==='ArrowLeft'||e.code==='ArrowRight'){
         e.preventDefault();choose((w.choice+(e.code==='ArrowRight'?1:-1)+w.game.armies.length)%w.game.armies.length)
       }
       if(e.code==='Enter'&&!e.target.closest('button,input,select'))$('command').click()
       return
    }
    if(!w.canMove||interactive(e.target))return
    if(e.code==='Escape'){
       if(this.down||this.api.overlay.drag)this.clear()
       else if(w.selected.length)select([])
       else panels.battle()
       return
    }
    if(e.code==='Enter'&&e.target.closest('button'))return
    if(/^Digit[1-9]$/.test(e.code)){
       const ids=w.hud.groups.map((g,i)=>g.t===w.squad?i:-1).filter(i=>i>=0)
       const index=ids[Number(e.code.at(-1))-1]
       if(index!==undefined&&w.hud.groups[index].n)select([index],e.shiftKey)
       return
    }
    const key=Object.entries({...keyDefaults,...w.settings.keys}).find(([,v])=>v===e.code)
    if(!key){return}
    e.preventDefault()
    if(e.repeat)return
    this.keys.add(e.code)
    this.action(key[0])
  }
  action(action){
    const {world:w,pause,select,owned,order,focus,follow,home,prefs,$,panels}=this.api
    switch(action){
      case 'pause':pause();break
      case 'selectAll':select(owned());break
      case 'focus':follow();break
      case 'overview':home();break
      case 'hideMarks':w.settings.marks=!w.settings.marks;prefs();break
      case 'advance':case 'rally':case 'hold':case 'regroup':case 'queue':order(action);break
      case 'faster':case 'slower':w.speed=clamp(w.speed*(action==='faster'?2:.5),.5,2);this.api.overlay.sync();break
      case 'menu':panels.battle();break
    }
  }
  gamepad(dt){
    const {world:w,overlay,modal,$,panels,select,owned}=this.api
    if(!navigator.getGamepads)return
    const pad=[...navigator.getGamepads()].find(p=>p?.connected)
    if(!pad){this.padId=-1;return}
    const buttons=pad.buttons.map(b=>b.pressed)
    if(this.padId!==pad.index){this.padId=pad.index;this.latch=buttons;return}
    const edge=i=>buttons[i]&&!this.latch[i]
    const axis=i=>Math.abs(pad.axes[i]||0)>w.settings.deadzone?pad.axes[i]:0
    if(buttons.some((b,i)=>b&&edge(i)))w.sound.unlock()
    if(modal.open||w.mode==='menu'){
       if(edge(1)&&modal.open)panels.close()
       else if(edge(0)&&document.activeElement?.matches('button'))document.activeElement.click()
       else if(edge(0)&&w.mode==='menu'&&!modal.open)$('command').click()
       else if([12,13,14,15].some(edge)){
         const root=modal.open?modal:$('title')
         const options=[...root.querySelectorAll('button:not(:disabled),input,select')].filter(n=>n.offsetWidth)
         const dir=(edge(12)||edge(14))?-1:1
         if(options.length)options[(Math.max(-1,options.indexOf(document.activeElement))+options.length+dir)%options.length].focus()
       }
       this.latch=buttons;return
    }
    if(!w.canMove)return
    if(axis(0)||axis(1)||edge(0)){
       const dx=axis(0)*dt*670,dy=axis(1)*dt*670
       this.cursor[0]=clamp(this.cursor[0]+dx,0,this.api.overlay.width)
       this.cursor[1]=clamp(this.cursor[1]+dy,0,this.api.overlay.height)
       if(buttons[10])w.camera.pan(dx,dy)
       overlay.cursor=this.cursor
    }
    w.camera.orbit(axis(2)*dt*406,axis(3)*dt*345)
    if(buttons[6]||buttons[7])w.camera.zoom((buttons[6]?1:-1)*dt*1150)
    if(edge(0))this.activate(...this.cursor,buttons[8])
    if(edge(1))select([])
    if(edge(2))this.action('selectAll')
    if(edge(3))this.action('focus')
    if(edge(8))this.action('queue')
    if(edge(9))panels.battle()
    if(edge(11))this.action('overview')
    if(edge(4)||edge(5)){
       const ids=owned()
       if(ids.length)select([ids[(ids.indexOf(w.selected[0])+ids.length+(edge(4)?-1:1))%ids.length]])
    }
    for(const [index,action] of [[12,'advance'],[13,'hold'],[14,'regroup'],[15,'rally']])if(edge(index))this.action(action)
    this.latch=buttons
  }
  update(dt){
    this.gamepad(dt)
    const {world:w}=this.api
    if(!w.canMove||!this.keys.size)return
    const keys={...keyDefaults,...w.settings.keys}
    const held=k=>Number(this.keys.has(keys[k]))
    const x=held('right')-held('left'),y=held('down')-held('up')
    if(x||y)w.camera.pan(x*dt*636,y*dt*636)
    if(held('rotateLeft')||held('rotateRight'))w.camera.orbit((held('rotateRight')-held('rotateLeft'))*dt*361,0)
    if(held('zoomIn')||held('zoomOut'))w.camera.zoom((held('zoomOut')-held('zoomIn'))*dt*1015)
  }
}
