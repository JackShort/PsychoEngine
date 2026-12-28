// Screen-space UI uses native text and controls. A single transparent canvas
// projects world-space annotations with the submitted frame's camera matrix.
import {words} from './audio.mjs'
import {pageRules} from './input.mjs'
const $=id=>document.getElementById(id)
const text=(el,value='')=>{if(el.textContent!==String(value))el.textContent=value}
const span=name=>{const el=document.createElement('span');el.className=name;return el}
const plan=(request,fields)=>pageRules('arcade','dashboard',{request,...fields})
// Preserve insertion order across serializers that sort object keys.
const order=value=>value&&!Array.isArray(value)?Object.keys(value):undefined

export function theme(ui){
  const {palette,lang,dir,colors}=plan('theme',{ui})
  const {style,align,hud}=palette
  Object.assign(document.body.dataset,{style,align,hud})
  const root=document.documentElement
  root.lang=lang
  root.dir=dir
  for(const [name,value] of Object.entries(colors))root.style.setProperty('--'+name,value)
  return palette
}
export const clock=seconds=>plan('clock',{seconds})
export const rows=(base,values,field='value')=>plan('rows',{base,values,field,order:order(values)})
export const project=(matrix,position,width,height,margins)=>
  plan('project',{matrix:matrix&&Array.from(matrix),position,width,height,margins})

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
    const dpr=plan('resize',{dpr:window.devicePixelRatio,compact})
    const c=this.ctx
    c.canvas.width=Math.round(width*dpr);c.canvas.height=Math.round(height*dpr)
    c.setTransform(dpr,0,0,dpr,0,0)
    c.textAlign='center'
    c.textBaseline='middle'
    c.lineJoin='round'
    c.lineCap='round'
  }
  stats(values){
    this.rows=values.map(s=>s.row)
    const active=new Set()
    const order={}
    for(const {row:s,tint,ink,segments,tracks,segmented} of values){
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
      if(n.tint!==tint){
        n.tint=tint;el.style.setProperty('--tint',tint)
        el.style.setProperty('--on-tint',ink)
      }
      text(label,s.label)
      text(value,s.display)
      if(s.style==='bar'){
        if(n.segments!==segments){
          track.style.setProperty('--segments',tracks)
          track.classList.toggle('segmented',segmented)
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
    const action=plan('caption',{enabled:this.prefs.captions,line:!!this.line,present:!!value,duration:ms})
    if(!action.write)return
    clearTimeout(this.captionTimeout)
    text($('captions'),words(value,navigator.language))
    if(action.duration)this.captionTimeout=setTimeout(()=>text($('captions')),action.duration)
  }
  announce(cue){
    if(cue.id===this.callout)return
    this.callout=cue.id
    const el=$('callout')
    clearTimeout(this.calloutTimeout)
    el.hidden=cue.hidden
    text($('headline'),cue.title)
    text($('subline'),cue.body)
    el.style.setProperty('--tint',cue.tint)
    if(cue.duration)this.calloutTimeout=setTimeout(()=>el.hidden=true,cue.duration)
  }
  hint({label,action}){
    const key=this.input.active?this.input.prompt(action):''
    $('prompt').hidden=!key||!label
    $('hint').hidden=!!key||!label
    text($('promptKey'),key)
    text($('promptText'),label)
    text($('hint'),key?'':label)
    this.prompt={label,key}
  }
  aim(spec){
    const el=$('meter')
    el.hidden=!spec
    this.meter=spec?.meter??null
    if(!spec)return
    el.style.setProperty('--tint',spec.tint)
    for(const key of ['fill','zone','span'])el.style.setProperty('--'+key,spec[key]+'%')
    el.dataset.hit=String(this.meter.hit)
    el.setAttribute('aria-label',spec.aria)
    el.setAttribute('aria-valuenow',spec.percent)
    el.setAttribute('aria-valuetext',spec.spoken)
    text($('meterLabel'),this.meter.label)
  }
  update(state={}){
    const {stats,meter,prompt,callout,markers,crosshair,flash}=state
    const view=plan('state',{
      ...this.palette,motion:this.prefs.motion,baseStats:this.ui.stats,stats,statOrder:order(stats),
      meter,prompt,callout,defaultCrosshair:this.ui.crosshair,crosshair,flash,
      markers,markerOrder:order(markers),baseMarkers:this.ui.markers,eye:state.camera?.eye,
    })
    this.stats(view.stats)
    this.aim(view.meter)
    this.hint(view.prompt)
    this.announce(view.callout)
    this.subtitle(state.subtitle)
    this.crosshair=view.crosshair??undefined
    this.markers=view.markers
    text($('landmarks'),view.landmarks)
    $('flash').style.opacity=view.strength
    $('flash').style.setProperty('--tint',view.flash)
  }
  draw(matrix){
    const c=this.ctx,width=this.width,height=this.height
    this.projected=[]
    if(this.drew)c.clearRect(0,0,width,height)
    this.drew=!!(this.crosshair||this.markers.length)
    if(!this.drew)return
    const size=this.prefs.textSize
    c.font='600 '+plan('font',{width,size})+'px system-ui, sans-serif'
    const widths=this.markers.map(m=>c.measureText(m.label).width)
    const view=plan('draw',{
      matrix:matrix&&Array.from(matrix),width,height,size,widths,touch:document.body.dataset.touch==='true',
      contrast:this.prefs.contrast,markers:this.markers,crosshair:this.crosshair,accent:this.palette.accent,
    })
    for(const {record,tint,focus} of view.marks){
      const {x,y,radius,shape,angle,label,rect}=record
      symbol(c,x,y,radius,shape,tint,angle,focus)
      this.projected.push(record)
      if(!rect)continue
      const {left,top,width:w,height:h}=rect
      c.fillStyle=view.background
      c.beginPath();c.roundRect(left,top,w,h,3);c.fill()
      c.fillStyle='#fff'
      c.fillText(label,left+w/2,top+h/2,w-10)
    }
    const dot=view.reticle
    if(dot)symbol(c,dot.x,dot.y,dot.radius,dot.shape,dot.tint)
  }
  inspect(){
    return {stats:this.rows,markers:this.projected,crosshair:this.crosshair,prompt:this.prompt,meter:this.meter,
      callout:$('callout').hidden?null:$('headline').textContent,caption:$('captions').textContent}
  }
}
