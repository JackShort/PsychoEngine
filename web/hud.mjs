// Screen-space UI uses native text and controls. A single transparent canvas
// projects world-space annotations with the submitted frame's camera matrix.
import {words} from './audio.mjs'
const $=id=>document.getElementById(id)
const finite=(v,fallback=0)=>Number.isFinite(Number(v))?Number(v):fallback
const clamp=(n,a=0,b=1)=>Math.max(a,Math.min(b,finite(n)))
const color=(value,fallback)=>/^#[a-f\d]{6}$/i.test(value)?value:fallback
const text=(el,value='')=>{if(el.textContent!==String(value))el.textContent=value}
const point=p=>Array.isArray(p)&&p.length===3&&p.every(Number.isFinite)
const obj=v=>v&&typeof v==='object'&&!Array.isArray(v)
const span=name=>{const el=document.createElement('span');el.className=name;return el}
const slots=['left','right','center','bottom']
const accents={precision:'#8af5f0',bold:'#ffb13a',classic:'#f7d193',noir:'#f59481'}
const contrast=hex=>{
  const channels=hex.slice(1).match(/../g).map(v=>parseInt(v,16)/255)
  const [r,g,b]=channels.map(n=>n<=.04045?n/12.92:Math.pow((n+.055)/1.055,2.4))
  return .2126*r+.7152*g+.0722*b>.19?'#061015':'#ffffff'
}
export function theme(ui){
  const style=Object.hasOwn(accents,ui.style)?ui.style:'precision'
  const hud=['glass','scoreboard','minimal','classic'].includes(ui.hud)?ui.hud:
    ({precision:'glass',bold:'scoreboard',classic:'classic',noir:'minimal'})[style]
  const accent=color(ui.accent,accents[style])
  const secondary=color(ui.secondary,'#ffcf83')
  const align=['left','center','right'].includes(ui.align)?ui.align:ui.direction==='rtl'?'right':'left'
  Object.assign(document.body.dataset,{style,align,hud})
  const root=document.documentElement
  root.lang=typeof ui.lang==='string'?ui.lang:'en'
  root.dir=ui.direction==='rtl'?'rtl':'ltr'
  for(const [name,value] of Object.entries({accent,secondary,ink:contrast(accent),paper:color(ui.text,'#f8f8f5')})){
    root.style.setProperty('--'+name,value)
  }
  return {style,align,accent,secondary,hud}
}

export function clock(seconds){
  const s=Math.max(0,Math.ceil(finite(seconds)))
  return Math.floor(s/60)+':'+String(s%60).padStart(2,'0')
}

// An authored row can be completed by a scalar keyed by ID. Scripts can also
// send entire rows and omit a static declaration.
export function rows(base,values,kind='value'){
  const templates=Array.isArray(base)?base.filter(obj):[]
  const array=Array.isArray(values)
  const ids=templates.map((b,i)=>String(b.id??i))
  const fields=new Map()
  if(array)values.forEach((v,i)=>fields.set(String(v?.id??ids[i]??i),v))
  else if(obj(values))for(const [k,v]of Object.entries(values))fields.set(k,v)
  const out=[]
  const merge=(id,b)=>{
    const v=fields.get(id)
    fields.delete(id)
    if(v===null||v===false)return
    const row={...b,...(obj(v)?v:v===undefined?{}:{[kind]:v}),id}
    if(!row.hidden&&row[kind]!=null)out.push(row)
  }
  templates.forEach((b,i)=>merge(ids[i],b))
  for(const id of fields.keys())merge(id,{})
  return out
}

function statSpec(s){
  const style=['score','clock','bar','text'].includes(s.style)?s.style:finite(s.max)>0?'bar':'text'
  const slot=slots.includes(s.slot)?s.slot:['score','clock'].includes(style)?'center':'left'
  let value=s.value
  if(style==='clock'&&Number.isFinite(Number(value)))value=clock(value)
  else if(s.decimals!=null&&Number.isFinite(Number(value)))value=Number(value).toFixed(clamp(s.decimals,0,5))
  const label=String(s.label??(isNaN(Number(s.id))?s.id:''))
  const min=finite(s.min),max=finite(s.max,1)
  const fill=clamp((finite(s.value)-min)/Math.max(.0001,max-min))
  return {...s,style,slot,label,fill,display:(s.prefix||'')+String(value)+(s.suffix||'')}
}

function statNode(){
  const el=document.createElement('div')
  const label=span('stat-label'),value=span('stat-value'),track=span('track'),fill=span('fill')
  label.dir=value.dir='auto'
  el.className='stat'
  el.setAttribute('role','group')
  track.setAttribute('aria-hidden','true')
  track.append(fill)
  el.append(label,value,track)
  return {el,label,value,fill,track}
}

// WebGPU column-major clip transform. Behind the camera, use the un-divided
// direction to avoid a mirrored arrow when a subject crosses the near plane.
export function project(matrix,position,width,height,margins={}){
  if(!matrix||matrix.length!==16||!point(position))return null
  const [x,y,z]=position,m=matrix
  const w=m[3]*x+m[7]*y+m[11]*z+m[15]
  const cx=.5*width,cy=.5*height
  let dx=cx*(m[0]*x+m[4]*y+m[8]*z+m[12])
  let dy=-cy*(m[1]*x+m[5]*y+m[9]*z+m[13])
  if(!Number.isFinite(dx+dy+w))return null
  const horizontal=Math.max(1,cx-(margins.side??32))
  const vertical=Math.max(1,cy-(dy<0?margins.top??66:margins.bottom??54))
  if(w>.0001&&Math.abs(dx)<=horizontal*w&&Math.abs(dy)<=vertical*w){
    return {x:cx+dx/w,y:cy+dy/w,offscreen:false,angle:0}
  }
  if(Math.abs(dx)+Math.abs(dy)<.00001)dy=1
  const k=Math.max(Math.abs(dx)/horizontal,Math.abs(dy)/vertical)
  return {x:cx+dx/k,y:cy+dy/k,offscreen:true,angle:Math.atan2(dy,dx)}
}

function path(c,x,y,r,shape,angle){
  c.save()
  c.translate(x,y)
  c.beginPath()
  if(shape==='arrow'){
    c.rotate(angle)
    c.moveTo(r,0);c.lineTo(-r,r*.75);c.lineTo(-.45*r,0);c.lineTo(-r,-r*.75);c.closePath()
  }else if(shape==='bracket'){
    for(let i=0;i<4;i++){
      c.moveTo(-.4*r,-r);c.lineTo(-r,-r);c.lineTo(-r,-.4*r)
      c.rotate(Math.PI/2)
    }
  }else if(shape==='cross'){
    for(let i=0;i<4;i++){
      c.moveTo(.4*r,0);c.lineTo(r,0)
      c.rotate(Math.PI/2)
    }
  }else if(shape==='dot'||shape==='ring'){
    c.arc(0,0,shape==='dot'?r*.32:r,0,Math.PI*2)
  }else{
    c.moveTo(0,-r);c.lineTo(-r,0);c.lineTo(0,r);c.lineTo(r,0);c.closePath()
  }
  c.restore()
}
function symbol(c,x,y,r,shape,tint,angle=0,focus=false){
  path(c,x,y,r,shape,angle)
  c.lineWidth=focus?4.6:3.8
  c.strokeStyle='rgba(2,8,13,.76)'
  c.stroke()
  if(shape==='dot'||shape==='arrow'){
    c.fillStyle=tint;c.fill()
  }else{
    c.lineWidth=focus?2.4:1.55
    c.strokeStyle=tint;c.stroke()
  }
  if(shape==='bracket'||shape==='ring'){
    c.beginPath();c.arc(x,y,1.5,0,Math.PI*2);c.fillStyle=tint;c.fill()
  }
}

export class Display {
  constructor(ui,prefs,input){
    this.ui=ui
    this.palette=theme(ui)
    this.prefs=prefs
    this.input=input
    this.ctx=$('marks').getContext('2d')
    this.nodes=new Map()
    this.reset()
  }
  reset(){
    this.rows=[]
    this.markers=[]
    this.projected=[]
    this.crosshair=false
    this.callout=''
    this.prompt=''
    this.meter=null
    this.clearMessage()
    this.ctx.clearRect(0,0,this.width||0,this.height||0)
  }
  clearMessage(){
    clearTimeout(this.captionTimeout)
    clearTimeout(this.calloutTimeout)
    text($('captions'))
    this.line=''
    this.callout=''
    $('callout').hidden=true
  }
  resize(width,height,compact){
    this.width=width;this.height=height
    const dpr=clamp(window.devicePixelRatio,1,compact?1.5:2)
    const c=this.ctx
    c.canvas.width=Math.round(width*dpr);c.canvas.height=Math.round(height*dpr)
    c.setTransform(dpr,0,0,dpr,0,0)
    c.textAlign='center'
    c.textBaseline='middle'
    c.lineJoin='round'
    c.lineCap='round'
  }
  stats(values){
    this.rows=rows(this.ui.stats,values).slice(0,18).map(statSpec)
    const active=new Set()
    const order={}
    for(const s of this.rows){
      active.add(s.id)
      let n=this.nodes.get(s.id)
      if(!n){n=statNode();this.nodes.set(s.id,n)}
      const {el,label,value,track,fill}=n
      const parent=$('stats-'+s.slot)
      const index=order[s.slot]||0
      if(parent.children[index]!==el)parent.insertBefore(el,parent.children[index]||null)
      order[s.slot]=index+1
      if(el.dataset.id!==s.id)el.dataset.id=s.id
      if(el.dataset.style!==s.style)el.dataset.style=s.style
      const tint=color(s.color,this.palette.accent)
      if(n.tint!==tint){
        n.tint=tint;el.style.setProperty('--tint',tint)
        el.style.setProperty('--on-tint',contrast(tint))
      }
      text(label,s.label)
      text(value,s.display)
      if(s.style==='bar'){
        const segments=Math.floor(clamp(s.segments,0,36))
        if(n.segments!==segments){
          track.style.setProperty('--segments',Math.max(1,segments))
          track.classList.toggle('segmented',segments>1)
          n.segments=segments
        }
        fill.style.transform='scaleX('+s.fill+')'
      }
    }
    for(const [id,n] of this.nodes)if(!active.has(id)){n.el.remove();this.nodes.delete(id)}
  }
  // The line of a cutscene. It comes and goes with its frames.
  subtitle(value){
    const line=this.prefs.captions?words(value,navigator.language):''
    if(line===this.line)return
    this.line=line
    clearTimeout(this.captionTimeout)
    text($('captions'),line)
  }
  caption(value,ms=2300){
    if(!this.prefs.captions||this.line)return
    clearTimeout(this.captionTimeout)
    text($('captions'),words(value,navigator.language))
    if(!value)return
    this.captionTimeout=setTimeout(()=>text($('captions')),clamp(ms,600,10000))
  }
  announce(value){
    const cue=obj(value)?value:{title:value}
    const id=String(cue.id??'')+'/'+String(cue.title??'')+'/'+String(cue.body??'')
    if(id===this.callout)return
    this.callout=id
    const el=$('callout')
    clearTimeout(this.calloutTimeout)
    el.hidden=!cue.title&&!cue.body
    text($('headline'),cue.title||'')
    text($('subline'),cue.body||'')
    el.style.setProperty('--tint',color(cue.color,this.palette.accent))
    if(cue.duration>0)this.calloutTimeout=setTimeout(()=>el.hidden=true,clamp(cue.duration,250,60000))
  }
  hint(value){
    const p=obj(value)?value:{label:value}
    const key=this.input.active?this.input.prompt(p.action):''
    const label=String(p.label||'')
    $('prompt').hidden=!key||!label
    $('hint').hidden=!!key||!label
    text($('promptKey'),key)
    text($('promptText'),label)
    text($('hint'),key?'':label)
    this.prompt={label,key}
  }
  aim(v){
    const el=$('meter')
    el.hidden=!obj(v)
    this.meter=null
    if(el.hidden)return
    const max=Math.max(.001,finite(v.max,1))
    const fraction=clamp(v.value/max)
    const low=clamp(v.zone?.[0]/max),high=clamp(v.zone?.[1]/max,low)
    const hit=high>low&&fraction>=low&&fraction<=high
    this.meter={value:fraction,zone:[low,high],hit,label:String(v.label||'')}
    el.style.setProperty('--tint',color(v.color,this.palette.accent))
    el.style.setProperty('--fill',fraction*100+'%')
    el.style.setProperty('--zone',low*100+'%')
    el.style.setProperty('--span',(high-low)*100+'%')
    el.dataset.hit=String(hit)
    el.setAttribute('aria-label',v.label||'Power')
    el.setAttribute('aria-valuenow',Math.round(fraction*100))
    el.setAttribute('aria-valuetext',Math.round(fraction*100)+'%'+(hit?' · In range':''))
    text($('meterLabel'),v.label||'')
  }
  update(state={}){
    this.stats(state.stats)
    this.aim(state.meter)
    this.hint(state.prompt)
    this.announce(state.callout)
    this.subtitle(state.subtitle)
    this.crosshair=state.crosshair??this.ui.crosshair
    this.markers=rows(this.ui.markers,state.markers,'position').filter(m=>point(m.position)).slice(0,96)
    this.eye=state.camera?.eye
    text($('landmarks'),this.markers.map(m=>m.label).filter(Boolean).join(', '))
    const effect=state.flash
    const strength=clamp(obj(effect)?effect.strength:effect,0,this.prefs.motion?.08:.68)
    $('flash').style.opacity=strength
    $('flash').style.setProperty('--tint',color(effect?.color,this.palette.secondary))
  }
  draw(matrix){
    const c=this.ctx,w=this.width,h=this.height
    this.projected=[]
    if(this.drew)c.clearRect(0,0,w,h)
    this.drew=!!(this.crosshair||this.markers.length)
    if(!this.drew)return
    const size=this.prefs.textSize||1
    c.font='600 '+Math.round((w<650?11:12)*size)+'px system-ui, sans-serif'
    const margins={side:w<600?24:42,top:Math.min(.22*h,w<630?116:94),
      bottom:Math.min(.24*h,document.body.dataset.touch==='true'?151:76)}
    const labels=[]
    for(const marker of this.markers){
      const p=project(matrix,marker.position,w,h,margins)
      if(!p||p.offscreen&&marker.arrow===false)continue
      const r=clamp(marker.size??(marker.focus?13:8),3,32)
      const tint=color(marker.color,this.palette.accent)
      const shape=p.offscreen?'arrow':marker.shape||'diamond'
      const {x,y,angle}=p
      symbol(c,x,y,r,shape,tint,angle,marker.focus)
      let label=String(marker.label||'')
      if(marker.distance&&point(this.eye)){
        const distance=Math.hypot(...marker.position.map((v,i)=>v-this.eye[i]))
        label+=(label?'  ':'')+Math.round(distance)+' m'
      }
      const record={id:marker.id,label,shape,...p,radius:r}
      this.projected.push(record)
      if(!label||p.offscreen&&!marker.edgeLabel)continue
      const width=Math.min(156*size,c.measureText(label).width)+14
      const height=Math.ceil(21*size)
      const left=clamp(x-width/2,6,w-width-6)
      const top=y+(y>h*.74||marker.above?-1:1)*(r+height/2+5)-height/2
      if(labels.some(l=>l.left+ l.width>left&&l.left<left+width&&Math.abs(l.top-top)<height))continue
      record.rect={left,top,width,height}
      labels.push(record.rect)
      c.fillStyle=this.prefs.contrast?'#02080d':'rgba(2,8,13,.77)'
      c.beginPath();c.roundRect(left,top,width,height,3);c.fill()
      c.fillStyle='#fff'
      c.fillText(label,left+width/2,top+height/2,width-10)
    }
    if(this.crosshair){
      const pointer=obj(this.crosshair)?this.crosshair:{shape:this.crosshair}
      const shape=typeof pointer.shape==='string'?pointer.shape:'cross'
      const radius=clamp(pointer.size??(shape==='dot'?7:12),3,70)
      symbol(c,w*clamp(pointer.x??.5),h*clamp(pointer.y??.5),radius,shape,color(pointer.color,'#ffffff'))
    }
  }
  inspect(){
    return {stats:this.rows,markers:this.projected,crosshair:this.crosshair,prompt:this.prompt,meter:this.meter,
      callout:$('callout').hidden?null:$('headline').textContent,caption:$('captions').textContent}
  }
}
