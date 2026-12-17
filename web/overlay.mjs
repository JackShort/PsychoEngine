import {shield,icon,emblemPath} from './marks.mjs'
const clamp=(x,a,b)=>Math.min(b,Math.max(a,x))
const reasonText={
  inactive:'Formation is no longer active',no_control:'This side is not under your command',foreign:'Choose a formation under your command',
  invalid_goal:'Destination blocked or occupied',outside_map:'Choose a point inside the valley',unknown_group:'Formation is unavailable',
  duplicate:'Duplicate formation',busy:'Another order is in progress',cooldown:'Rally is recharging',queue_full:'Order queue is full',
  invalid_input_tick:'Order arrived too late. Try again.',invalid_facing:'Drag farther to set a direction',match_finished:'The battle has ended'
}
function poly(c,points,close=false){
  c.beginPath()
  let first=true
  for(const p of points){if(!p)continue;first?c.moveTo(p[0],p[1]):c.lineTo(p[0],p[1]);first=false}
  if(close)c.closePath()
}
function circle(c,x,y,r){c.beginPath();c.arc(x,y,r,0,Math.PI*2)}
function segment(c,x,y,a,b){c.beginPath();c.moveTo(x,y);c.lineTo(a,b);c.stroke()}
function token(c,emblem,color,x,y,r){
  c.save()
  c.translate(x,y);c.scale(r/20,r/20)
  poly(c,[[-20,-19],[0,-22],[20,-19],[18,6],[13,14],[0,24],[-13,14],[-18,6]],true)
  c.fillStyle=color;c.fill()
  c.lineWidth=2.1;c.strokeStyle='#ffe3a3';c.stroke()
  c.scale(.82,.82)
  c.fillStyle='#fff4cf';c.fill(emblem,'evenodd')
  c.restore()
}

export class Overlay{
  constructor(api) {
    this.api=api
    const $=api.$
    this.layer=$('orders')
    this.ctx=this.layer.getContext('2d')
    this.map=$('map')
    this.m=this.map.getContext('2d')
    this.ground=document.createElement('canvas')
    this.ground.width=this.ground.height=384
    this.labels=[]
    this.drag=null
    this.marker=null
    this.spots=[]
    this.focused=-1
    this.statusKey=''
  }
  resize(w,h){
    const dpr=Math.min(2,window.devicePixelRatio||1)
    this.layer.width=w*dpr;this.layer.height=h*dpr
    this.ctx.setTransform(dpr,0,0,dpr,0,0)
    this.width=w;this.height=h
  }
  setup({game,landmarks}){
    this.sides=game.armies
    this.emblems=this.sides.map(emblemPath)
    this.blockers=landmarks.filter(e=>e.components.Collider&&!e.components.Collider.sensor)
    const c=this.ground.getContext('2d')
    const m=(x)=>192+x*3.5
    const gradient=c.createRadialGradient(192,192,14,192,192,259)
    gradient.addColorStop(0,'#a09c62');gradient.addColorStop(.65,'#637044');gradient.addColorStop(1,'#293f35')
    c.fillStyle=gradient;c.fillRect(0,0,384,384)
    for(let i=0;i<384;i+=4){
      for(let j=0;j<384;j+=4){
        const h=this.api.world.camera.ground((i-192)/3.5,(j-192)/3.5)
        c.fillStyle=h<-.58?'#527b80':h>.1?'rgba(240,224,139,'+Math.min(.21,h*.11)+')':'#152f330f'
        c.fillRect(i,j,4.1,4.1)
      }
    }
    c.strokeStyle='#dcc89078';c.lineWidth=3
    segment(c,8,27,369,353);segment(c,8,352,360,27)
    circle(c,192,192,15);c.stroke()
    for(const e of landmarks){
      const p=e.components.Prop
      if(!p)continue
      const [x,_,z]=e.components.Transform.translation
      if(p.kind==='tent'||p.kind==='fence')continue
      c.fillStyle=p.kind==='tree'||p.kind==='pine'?'#223e29':'#a8956c'
      circle(c,m(x),m(z),7);c.fill()
      c.lineWidth=1.4;c.strokeStyle='#19211c88';c.stroke()
    }
    c.strokeStyle='#f4e4c321';c.lineWidth=1
    for(let i=1;i<8;i++){
      segment(c,48*i,0,48*i,384)
      segment(c,0,48*i,384,48*i)
    }
    const standings=this.api.$('standings')
    this.scores=this.sides.map((a,i)=>{
      const b=document.createElement('button')
      b.className='side';b.style.setProperty('--color',a.color);b.title='View '+a.name
      b.innerHTML=shield(a,23,false)+'<span></span><strong>50</strong><em></em>'
      b.querySelector('span').textContent=a.name
      b.onclick=()=>{
        const {world:w,owned,select,toast}=this.api
        const group=owned(i)[0]
        if(group===undefined){toast(a.name+' has left the field');return}
        if(!w.human||i===w.squad)select([group])
        w.watchSide=i;w.camera.focus(group,w.hud,false)
        this.sync()
      }
      standings.append(b)
      return b
    })
  }
  clear(){this.ctx.clearRect(0,0,this.width,this.height);this.labels=[];this.marker=null;this.drag=null;this.spots=[]}
  reset(){
    this.clear()
    this.armyKey='';this.statusKey=''
    this.api.$('captions').replaceChildren()
    this.api.tip('')
  }
  cards(){
    const {$,world:w,select}=this.api
    const owner=w.squad
    if(this.armyKey===owner)return
    this.armyKey=owner
    const parent=$('cards')
    parent.replaceChildren()
    this.rows=[]
    let ordinal=0
    for(const [id,g] of w.hud.groups.entries()){
       if(g.t!==owner)continue
       ordinal++
       const item=document.createElement('button')
       item.className='unit'
       const title=w.groups[id].name.replace(this.sides[owner].name+' ','')
       item.style.setProperty('--color',this.sides[owner].color)
       item.innerHTML='<span class="key">'+ordinal+'</span>'+icon(g.k,24)+'<span class="amount"></span><span class="unit-label"></span><span class="cohesion"><i></i></span><small></small>'
       item.querySelector('.unit-label').textContent=title
       item.onclick=e=>select([id],e.shiftKey||e.metaKey||e.ctrlKey)
       item.ondblclick=()=>w.camera.focus(id,w.hud,true)
       item.dataset.id=id
       parent.append(item)
       this.rows.push({id,item,title,amount:item.querySelector('.amount'),bar:item.querySelector('.cohesion i'),note:item.querySelector('small')})
    }
  }
  sync(){
    const {world:w,$,time}=this.api
    if(!w.playing||!w.hud)return
    const h=w.hud
    const replay=w.mode==='replay'
    $('clock').value=time(h.tick)
    $('speed').textContent=w.speed+'×'
    $('pause').setAttribute('aria-label',w.paused?'Play':'Pause')
    $('pause').title=(w.paused?'Play':'Pause')+' · Space'
    if(this.lastPause!==w.paused){$('pause').innerHTML=icon(w.paused?'play':'pause',16);this.lastPause=w.paused}
    $('time').classList.toggle('paused',w.paused)
    const mode=$('mode-line')
    const label=w.paused?(h.tick===0&&!replay?'Deployment · paused':'Paused'):''
    mode.hidden=!label
    mode.textContent=label
    for(const [i,b] of this.scores.entries()){
       const army=h.armies[i]
       const n=army.active
       b.querySelector('strong').textContent=n
       b.querySelector('em').style.width=(100*n/army.total)+'%'
       b.classList.toggle('eliminated',!n)
       b.classList.toggle('mine',w.human&&w.squad===i)
       b.setAttribute('aria-label',this.sides[i].name+' · '+n+' active')
    }
    $('cards-frame').hidden=!w.human
    $('watch-tools').hidden=w.human||replay
    $('replay-bar').hidden=!replay
    $('focus').classList.toggle('active',w.camera.follow>=0)
    if(replay){
       $('scrub').max=Math.max(1,h.horizon)
       if(document.activeElement!==$('scrub')||!$('scrub').matches(':active')){
          $('scrub').value=h.tick;$('scrub-time').value=time(h.tick)
       }
       $('fork').disabled=!!h.outcome
    }else if(!w.human){
       $('watching').textContent=w.camera.follow>=0?'Following '+this.sides[w.watchSide].name:'Observer'
    }else{
       this.cards()
       for(const {id,item,title,amount,bar,note} of this.rows){
          const g=h.groups[id]
          const selected=w.selected.includes(id)
          item.classList.toggle('picked',selected)
          item.classList.toggle('risk',g.morale<h.thresholds.shaken||g.blocked>0)
          item.disabled=g.n===0
          item.setAttribute('aria-pressed',selected)
          item.title=title+' · '+g.n+' of '+g.total+' · Morale '+g.morale+' · '+g.status+(g.blocked?' · Path blocked for '+(g.blocked/60).toFixed(1)+'s':'')+(g.queue?' · '+g.queue+' queued':'')
          amount.textContent=g.n
          bar.style.width=(g.n?g.morale:0)+'%'
          const status=g.blocked?'×':g.queue?'+'+g.queue:g.status==='routing'?'!':g.contact?'◆':g.goal.action==='move'?'›':''
          note.textContent=status
       }
       for(const button of $('tools').children){
          const action=button.dataset.action
          button.disabled=!['all','queue'].includes(action)&&!w.selected.length
          if(action==='queue')button.setAttribute('aria-pressed',w.queued)
          if(action==='rally'){
             const cool=w.selected.reduce((v,i)=>Math.max(v,h.groups[i]?.cd||0),0)
             button.querySelector('span').textContent=cool?'Rally '+Math.ceil(cool/60):'Rally'
             button.disabled ||= cool>0
          }
       }
    }
  }
  reject(reason){this.api.toast(reasonText[reason]||'Order refused · '+reason);this.api.world.sound.ui('reject')}
  accept(r){if(r.accepted)performance.mark('order-accepted')}
  events(events){
    const {world:w,$}=this.api
    for(const e of events){
       const name=e.group!=null?w.groups[e.group]?.name:null
       let text=''
       if(e.kind==='formation.blocked'&&w.hud.groups[e.group].t===w.squad)text=name+' · Route blocked, trying again'
       if(e.kind==='formation.unblocked'&&w.hud.groups[e.group].t===w.squad)text=name+' · Route clear'
       if(e.kind==='formation.rallied'&&w.hud.groups[e.group].t===w.squad)text=name+' rallied'
       if(e.kind==='formation.state'&&e.detail==='routing'&&w.hud.groups[e.group].t===w.squad)text=name+' is routing'
       if(e.kind==='army.eliminated')text=this.sides[Number(e.detail)].name+' has left the field'
       if(e.kind==='contest.started'&&w.settings.captions)text=this.sides[w.hud.groups[e.group].t].name+' and '+this.sides[w.hud.groups[e.other].t].name+' make contact'
       if(!text)continue
       const item=document.createElement('div')
       item.textContent=text
       $('captions').append(item)
       while($('captions').children.length>3)$('captions').firstChild.remove()
       setTimeout(()=>item.remove(),4500)
    }
  }
  mark(x,z){this.marker={x,z,time:performance.now()}}
  blocked(x,z){
     if(Math.abs(x)>52||Math.abs(z)>52)return true
     return this.blockers.some(e=>{
         const [a,_,b]=e.components.Transform.translation
         return Math.hypot(x-a,z-b)<e.components.Collider.radius+.4
     })
  }
  groupAt(x,y,kind='any'){
     const {world:w}=this.api
     const allowed=i=>kind==='own'?w.hud.groups[i].t===w.squad:kind==='other'?w.hud.groups[i].t!==w.squad:true
     let id=-1,dist=worldTouch()?33:21
     for(const [a,b,i] of this.labels){
        const d=Math.hypot(a-x,b-y)
        if(allowed(i)&&d<dist){dist=d;id=i}
     }
     if(id>=0)return id
     let score=1
     for(const [a,b,r,i] of this.spots){
       if(!allowed(i))continue
       const d=Math.hypot(a-x,b-y)/Math.max(r,worldTouch()?20:12)
       if(d<score){score=d;id=i}
     }
     return id
  }
  minimap(){
     const {world:w}=this.api
     if(this.api.$('map-frame').offsetWidth===0)return
     const c=this.m
     c.drawImage(this.ground,0,0)
     const m=x=>192+x*3.5
     c.lineWidth=3
     if(w.positions)for(let i=0;i<w.positions.length;i+=4){
        if(!w.positions[i+3])continue
        const army=w.hud.groups[w.positions[i+2]].t
        c.fillStyle=this.sides[army].color
        circle(c,m(w.positions[i]),m(w.positions[i+1]),4.6);c.fill()
     }
     for(const [i,g] of w.hud.groups.entries()){
        if(!g.n)continue
        const x=m(g.p[0]),y=m(g.p[1])
        if(w.selected.includes(i)){circle(c,x,y,12);c.strokeStyle='#fff5c9';c.stroke()}
        token(c,this.emblems[g.t],this.sides[g.t].color,x,y,8.7)
     }
     const corners=[[0,0],[this.width,0],[this.width,this.height],[0,this.height]]
     const pts=corners.map(([x,y])=>w.camera.ray(x,y)).filter(Boolean).map(([x,z])=>[m(x),m(z)])
     c.lineWidth=2.8;c.strokeStyle='#ffe29a';c.fillStyle='#fff09921'
     if(pts.length>2){poly(c,pts,true);c.fill();c.stroke()}
     const [x,_,z]=w.camera.aim
     circle(c,m(x),m(z),6);c.stroke()
  }
  draw(){
    const {world:w}=this.api
    const c=this.ctx,h=w.hud,cam=w.camera
    if(!h||!cam.matrix)return
    const at=(x,z,y=0)=>cam.project(x,cam.ground(x,z)+y,z)
    c.clearRect(0,0,this.width,this.height)
    this.labels=[];this.spots=[]
    const roster=w.positions
    if(roster)for(let k=0;k<roster.length;k+=4){
       if(!roster[k+3])continue
       const i=roster[k+2],x=roster[k],z=roster[k+1]
       const mounted=h.groups[i].k==='cavalry'
       const p=at(x,z,mounted?1.54:1.02)
       if(!p||p[0]<-72||p[1]<-72||p[0]>this.width+72||p[1]>this.height+72)continue
       this.spots.push([p[0],p[1],this.height/p[2]*(mounted?1.19:.86),i])
       if(w.selected.includes(i)&&p[2]>7.4){
          const feet=at(x,z,.041)
          if(!feet)continue
          const wide=clamp(this.height/p[2]*.56,3.5,30)
          c.beginPath()
          c.ellipse(feet[0],feet[1],wide,wide*clamp(Math.sin(cam.current.pitch),.13,1),0,0,Math.PI*2)
          c.lineWidth=2.8;c.strokeStyle='#1724178c';c.stroke()
          c.lineWidth=1.4;c.strokeStyle='#fff1a3';c.stroke()
       }
    }
    for(const [i,g] of h.groups.entries()){
       if(!g.n)continue
       const [x,z]=g.p
       const root=at(x,z,1.98)
       if(!root||root[2]<6)continue
       const selected=w.selected.includes(i),a=this.sides[g.t]
       if(selected){
          let q
          if(g.goal.point)q=g.goal.point.map(v=>v/100)
          else if(g.focus!=null&&h.groups[g.focus]?.n)q=h.groups[g.focus].p
          if(q){
            const p=at(q[0],q[1],.18)
            if(p){
             c.setLineDash([5,6]);c.lineWidth=1.6;c.strokeStyle=g.goal.point?'#fff3afcc':'#ffb17cc9'
             segment(c,root[0],root[1],p[0],p[1]);c.setLineDash([])
            }
          }
       }
       if(!w.settings.marks&&!selected)continue
       const p=at(x,z,g.k==='cavalry'?4.97:4.19)
       if(!p||p[0]<0||p[0]>this.width||p[1]<0||p[1]>this.height||p[2]<14)continue
       let left=p[0],top=p[1]-13
       const mine=g.t===h.seat
       const r=selected?12.5:mine?10.2:8.7
       if(!selected&&this.labels.some(([a,b])=>Math.abs(a-left)<18&&Math.abs(b-top)<23))continue
       this.labels.push([left,top,i])
       c.shadowColor='#071d1eca';c.shadowBlur=3;c.shadowOffsetY=1
       if(selected){
         c.fillStyle='#fff5ac';poly(c,[[left-5,top-r-10],[left+5,top-r-10],[left,top-r-5]],true);c.fill()
       }
       token(c,this.emblems[g.t],a.color,left,top,r)
       c.shadowBlur=0;c.shadowOffsetY=0
       if(mine||selected||g.contact){
          c.fillStyle='#1b2323d4';c.fillRect(left-13,top+r+3,26,4)
          c.fillStyle=g.morale<38?'#fe9954':mine?'#a1df8f':'#f7d488';c.fillRect(left-12,top+r+4,24*g.n/g.total,2)
       }
    }
    const now=performance.now()
    if(this.marker){
       const {x,z,time}=this.marker
       const t=(now-time)/1120
       const p=at(x,z,.22)
       if(t>1)this.marker=null
       else if(p){
        c.save();c.globalAlpha=1-t;c.strokeStyle='#ffe69b';c.lineWidth=2
        circle(c,p[0],p[1],9+t*26);c.stroke()
        segment(c,p[0],p[1]+4,p[0],p[1]-22);c.restore()
       }
    }
    if(this.drag){
       const {x,y,a,b,kind}=this.drag
       if(kind==='box'){
          c.fillStyle='#f6ca681f';c.strokeStyle='#ffe6a3';c.lineWidth=1.5
          c.fillRect(x,y,a-x,b-y);c.strokeRect(x,y,a-x,b-y)
       }else if(kind==='face'){
          const p=cam.ray(x,y)
          c.strokeStyle=!p||this.blocked(...p)?'#ff7770':'#ffeda2';c.lineWidth=2.5
          circle(c,x,y,13);c.stroke();segment(c,x,y,a,b)
          const t=Math.atan2(b-y,a-x)
          for(const s of [-1,1])segment(c,a,b,a-15*Math.cos(t+s*.55),b-15*Math.sin(t+s*.55))
       }
    }
    if(this.cursor){
       const [x,y]=this.cursor
       circle(c,x,y,12);c.strokeStyle='#132122';c.lineWidth=5;c.stroke()
       c.strokeStyle='#fff9d8';c.lineWidth=2;c.stroke()
       circle(c,x,y,2);c.fillStyle='white';c.fill()
    }
    this.minimap()
  }
}
const worldTouch=()=>matchMedia('(pointer:coarse)').matches
