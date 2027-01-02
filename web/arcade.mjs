// Static player for an authored game. Only the local worker can advance, save,
// restore or replay the simulation. DOM state never becomes part of a recording.
import {PlayerInput} from './dom-input.mjs'
import {afterRules,pageRules,keyFlags} from './input.mjs'
import {Display,clock} from './hud.mjs'
import {Mixer} from './audio.mjs'
import {Progress,Keeper} from './progress.mjs'
import {phone,webgpuIssue,ShownCanvas,failureText,watchViewport,outputOptions,simulationThreads} from './support.mjs'

const $=id=>document.getElementById(id)
const canvas=$('world'),shown=new ShownCanvas(canvas),panel=$('panel')
const {content:build,dataset:{world}}=document.querySelector('meta[name=build]')
const gui=element=>element?.closest?.('input,select,button,textarea,a,dialog,[contenteditable]')
const now=()=>performance.now()
const announce=(id,value)=>{$(id).textContent=String(value??'')}
const icon=(id,name,label)=>{
  $(id).querySelector('use').setAttribute('href','#i-'+name)
  $(id).title=label;$(id).setAttribute('aria-label',label)
}
const focus=id=>$(id)?.focus({preventScroll:true})
const storage={
  read(k){try{return JSON.parse(localStorage.getItem(k))}catch{return null}},
  write(k,v){try{localStorage.setItem(k,JSON.stringify(v));return true}catch{return false}},
  remove(k){try{localStorage.removeItem(k)}catch{}}
}
const plan=(request,fields)=>pageRules('arcade','shell',{request,...fields})
const settingsKey='arcade.preferences.1'
const environment=()=>({width:innerWidth,height:innerHeight,dpr:devicePixelRatio,cores:navigator.hardwareConcurrency,
  touch:navigator.maxTouchPoints,phone:phone(),motion:matchMedia('(prefers-reduced-motion:reduce)').matches})
const startup={env:environment(),saved:storage.read(settingsKey)}
let defaults,prefs,slots,levels,quality,width,height,scale,compact
const profile=()=>plan('viewport',{env:environment(),quality:prefs.quality}).quality
let worker,game,config,ui={},hud,sim,input,display,audio,menuCamera
let cameraArm,progress
let mode='loading',ready=false,frameJob,pendingRecord,replay,sequence=0
let opening=false,busy=false,active=false
let stamp=0,deadline=0,tick=0,cut=true,lastAuto=0,capture,noticeTimeout,run=0,neutral=false
const records=new Map()
const metrics={shell:now(),frames:0,skips:0,visibility:0,resizes:0,recoveries:0,intervals:[],input:[],phases:[],levels:[]}
const s=(id,fallback)=>typeof ui.strings?.[id]==='string'?ui.strings[id]:fallback
const bounded=(list,item,capacity=72)=>{if(list.length===capacity)list.shift();list.push(item)}

function post(op,data={},transfer=[]){worker?.postMessage({op,...data},transfer)}
const videoBridge=(()=>{
  let mgr=null,loading=null
  const tracks=new Map()
  const loadMgr=()=>{
    if(mgr)return Promise.resolve(mgr)
    loading??=import(new URL('./video.mjs',import.meta.url).href)
      .then(m=>m?.VideoSurfaceManager?(mgr=new m.VideoSurfaceManager()):null)
      .catch(()=>null)
    return loading
  }
  const sendFrame=(trackId,video,ptsNs)=>{
    const tr=tracks.get(trackId)
    if(!tr||!video||video.readyState<2||!(video.videoWidth>0&&video.videoHeight>0))return
    if(typeof VideoFrame==='function'){
      try{
        const frame=new VideoFrame(video)
        post('video',{action:'frame',trackId,frame,width:frame.displayWidth||video.videoWidth,height:frame.displayHeight||video.videoHeight,ptsNs},[frame])
      }catch{}
      return
    }
    if(typeof createImageBitmap==='function'&&!tr.capturing){
      tr.capturing=true
      createImageBitmap(video).then(bmp=>{
        tr.capturing=false
        if(tracks.get(trackId)===tr&&worker){
          post('video',{action:'frame',trackId,frame:bmp,width:bmp.width,height:bmp.height,ptsNs},[bmp])
        }else{try{bmp.close?.()}catch{}}
      },()=>{tr.capturing=false})
    }
  }
  const syncFallback=(tr,tick,rate,paused,skipped)=>{
    const video=tr.video
    const targetSec=Math.max(0,(Math.trunc(Number(tick)||0)-tr.startTick))/Math.max(1,Math.trunc(Number(rate)||60))
    const dur=Number(video.duration),finite=Number.isFinite(dur)&&dur>0
    if(skipped){video.pause?.();if(finite)video.currentTime=dur;return}
    const clamped=finite?(tr.loop?(targetSec%dur):Math.min(targetSec,dur)):targetSec
    const drift=Math.abs((Number(video.currentTime)||0)-clamped)
    if(paused||(finite&&!tr.loop&&targetSec>=dur)){
      if(!video.paused)video.pause?.()
      if(drift>0.004)video.currentTime=clamped
    }else{
      if(drift>0.045)video.currentTime=clamped
      if(video.paused)video.play?.().catch(()=>{video.muted=true;video.play?.().catch(()=>{})})
    }
  }
  const closeTrack=trackId=>{
    const tr=tracks.get(trackId)
    if(!tr)return
    tracks.delete(trackId)
    if(tr.managed)mgr?.close(trackId)
    else if(tr.video){try{tr.video.pause?.();tr.video.removeAttribute?.('src');tr.video.load?.()}catch{}}
  }
  return {
    handle(msg){
      if(!msg||typeof document==='undefined')return
      const {action,trackId}=msg
      if(action==='autoOpen'&&trackId&&msg.url){
        closeTrack(trackId)
        const tr={trackId,video:null,managed:false,capturing:false,startTick:Math.max(0,Math.trunc(Number(msg.startTick)||0)),loop:Boolean(msg.loop),lastPtsNs:0}
        tracks.set(trackId,tr)
        loadMgr().then(m=>{
          if(tracks.get(trackId)!==tr)return
          let video=null
          if(m){
            try{
              const entry=m.openVideoElement(trackId,msg.url,{targetMode:msg.targetMode,widgetId:msg.widgetId,entityId:msg.entityId,materialSlot:msg.materialSlot,targetTextureId:msg.targetTextureId,loop:msg.loop,startTick:msg.startTick})
              video=entry.video;tr.managed=true
            }catch{}
          }
          if(!video){
            video=document.createElement('video')
            video.crossOrigin='anonymous';video.playsInline=true;video.preload='auto'
            video.loop=Boolean(msg.loop);video.src=msg.url
          }
          tr.video=video
          video.addEventListener?.('loadeddata',()=>sendFrame(trackId,video,tr.lastPtsNs),{once:true})
        })
      }else if(action==='sync'&&trackId){
        const tr=tracks.get(trackId)
        if(!tr||!tr.video)return
        tr.lastPtsNs=Number(msg.ptsNs)||0
        if(tr.managed&&mgr)mgr.syncToTick(trackId,msg.tick,msg.tickRateHz||60,Boolean(msg.paused),Boolean(msg.skipped))
        else syncFallback(tr,msg.tick,msg.tickRateHz||60,Boolean(msg.paused),Boolean(msg.skipped))
        if(!msg.skipped)sendFrame(trackId,tr.video,tr.lastPtsNs)
      }else if(action==='autoClose'&&trackId){
        closeTrack(trackId)
      }else if(action==='dispose'){
        this.dispose()
      }
    },
    dispose(){
      for(const id of Array.from(tracks.keys()))closeTrack(id)
      mgr?.dispose()
    }
  }
})()
function notice(message,ms=2650){
  clearTimeout(noticeTimeout)
  const target=panel.open?'panelStatus':'status'
  announce(target,message)
  noticeTimeout=setTimeout(()=>announce(target,''),ms)
}
function phase(next){
  const view=plan('phase',{phase:next,previous:mode})
  mode=document.body.dataset.phase=next
  bounded(metrics.phases,{mode,at:Math.round(now()),tick})
  if(!view.playing)input?.deactivate()
  if(panel.open&&view.close)panel.close()
  $('cover').hidden=view.world
  $('hud').hidden=!view.world
  $('tools').hidden=!view.tools
  $('transport').hidden=!view.transport
  $('pause').hidden=view.transport
  if(!view.world)display?.clearMessage()
  if(view.clearStatus)announce('status','')
  audio?.scene(next,tick)
  stamp=deadline=0
}
function title(value){
  const lines=String(value||game?.name||document.title).split('\n')
  $('title').replaceChildren()
  for(const [i,part]of lines.entries()){
    const span=document.createElement('span')
    span.textContent=part
    if(i&&i===lines.length-1)span.className='accent'
    $('title').append(span)
  }
  $('title').setAttribute('aria-label',lines.join(' '))
  fitTitle()
}
// Preserve an authored line break and whole words across font fallbacks.
// Measure only when the title, display size or viewport changes.
function fitTitle(){
  const el=$('title')
  if($('cover').hidden||!el.childElementCount)return
  el.style.fontSize=''
  const base=parseFloat(getComputedStyle(el).fontSize)
  el.dataset.measure=el.childElementCount===1?'word':'line'
  const longest=Math.max(...[...el.children].map(s=>s.offsetWidth))
  delete el.dataset.measure
  if(!prefs)return
  const font=plan('title',{width:el.clientWidth,bold:document.body.dataset.style==='bold',base,longest})
  if(font!=null)el.style.fontSize=font+'px'
}
function cover(eyebrow,name,body,actions,progress){
  $('cover').scrollTop=0
  $('kicker').hidden=!eyebrow
  announce('kicker',eyebrow)
  title(name)
  announce('blurb',body)
  $('loading').hidden=!progress
  $('actions').hidden=!actions.length
  for(const el of $('actions').children)el.hidden=!actions.includes(el.id)
  $('links').hidden=$('tools').hidden
  announce('tips',mode==='menu'?ui.tips:'')
  if(progress)announce('progress',progress)
}
function screen(name){
  return plan('screen',{screen:name,phase:mode,tick,saved:!!resumeSlot(),name:game.name,description:game.description,
    outcome:hud.outcome,result:hud.play?.result,ui:{eyebrow:ui.eyebrow,title:ui.title,description:ui.description,
      strings:ui.strings,tips:ui.tips,start:ui.start,win:ui.win,lose:ui.lose}})
}
function show(view){
  if(view.begin!=null)$('begin').querySelector('span').textContent=view.begin
  if(view.resume!=null)$('resume').querySelector('span').textContent=view.resume
  if(view.primary!=null)$('begin').classList.toggle('primary',view.primary)
  cover(view.eyebrow,view.heading,view.body,view.actions)
  if(view.focus)focus(view.focus)
}
// The input surface owns run boundaries, save tokens and the replay cursor.
// Only this adapter handles the recording bytes, gestures and actual worker.
function transition(event,fields,item){
  if(!input)return
  const v=input.decide('flow',{event,tick,observed:hud.tick,ended:!!hud.outcome,hidden:document.hidden,...fields})
  if(!v)return
  ;({ready,run,active,busy,opening,replay}=v.state)
  if(v.dropFrame)frameJob=null
  if(v.lost)metrics.recoveries++
  if(v.leave)post('leaveSave')
  if(v.failed)progress.failed()
  if(v.invalid==='foreign'){refuse(pendingRecord);foreignTold=true}
  if(v.invalid==='record')pendingRecord.invalid=true
  if(!opening)pendingRecord=null
  if(v.resume!=null)progress.start(true,v.resume)
  if(v.begun)progress.begun()
  if(v.neutral!=null)neutral=v.neutral
  if(v.opened)tick=lastAuto=hud.tick
  if(v.sync)tick=hud.tick
  if(v.cut)cut=true
  if(v.opened||v.resetDisplay)display.reset()
  if(v.phase)phase(v.phase)
  if(v.screen)show(screen(v.screen))
  if(v.foreign)tellForeign()
  if(v.heading||v.graphics){
    $('load').removeAttribute('value')
    cover('',v.graphics?game?.name:ui.title,'',[],v.heading||v.graphics)
  }
  if(v.progress!=null)$('load').value=v.progress
  if(v.reveal){$('actions').hidden=$('turnBack').hidden=false;focus('turnBack')}
  if(v.gesture!=null)gesture(v.gesture)
  if(v.restore){
    pendingRecord=item
    post('restore',{id:v.restore,request:v.restore,record:item.record,state:item.state})
  }
  if(v.reset){post('reset',{id:v.reset,seed:game.seed,seat:0});progress.start()}
  if(v.save)post('save',{id:v.save})
  if(v.activate)input.activate()
  if(v.update)display.update(hud.play)
  if(v.sound||v.playback){
    stamp=deadline=0
    audio.scene(v.playback?.sound||v.sound,tick)
  }
  if(v.playback){
    icon('playback',v.playback.icon,v.playback.label)
    $('scrub').max=replay.end
  }
  if(v.seek)post('seek',v.seek)
  if(v.time){
    $('scrub').value=tick
    announce('elapsed',clock(v.time.elapsed)+' / '+clock(v.time.duration))
  }
  if(v.notice)notice(v.notice,v.duration)
}
const menu=()=>transition('menu')
const pause=()=>transition('pause')
const turnBack=e=>transition('cancel',{pointer:!!e,now:now()})
const toggleReplay=()=>transition('toggle')
const start=(item,watch=false)=>transition('start',{saved:!!item,slot:item?.slot,ticks:item?.ticks,watch},item)
function fail(reason){
  if(mode==='failure')return
  videoBridge.dispose()
  if(input)transition('failure')
  else mode=document.body.dataset.phase='failure' // Startup can fail before a module is available.
  const text=failureText(reason,'Unable to continue',360)
  cover(game?.name||document.title,text.title,text.message,prefs&&latest()?['again','recover']:['again'])
  $('blurb').setAttribute('role','alert');document.body.dataset.reason=text.code
  focus('again')
}

// Saves retain the worker's original checksummed recording, including all inputs.
// The simulation fingerprint selects compatible slots across presentation builds.
let saveKeys
// Keep recording bytes and browser storage handles out of the menu query.
function library(){
  const local=[...records.values()]
  const metadata=({slot,date,ended,invalid,other,ticks})=>({slot,date,ended,invalid,other,ticks})
  const request={items:local.map(metadata),foreign:foreign.map(metadata),phase:mode,told:foreignTold}
  const report=plan('records',request)
  const item=row=>row&&(row.foreign?foreign:local)[row.index]
  return {latest:local[report.latest],resume:item(report.resume),rows:report.rows,tell:report.tell,item}
}
const latest=()=>library().latest
const resumeSlot=()=>library().resume
// A long analog recording can exceed the synchronous storage quota. Use an
// asynchronous local archive and fall back to key/value storage or this tab.
let archive
function database(){
  return archive??=new Promise(resolve=>{
    try{
      const open=indexedDB.open('arcade.records',1)
      open.onupgradeneeded=()=>open.result.createObjectStore('slots')
      open.onsuccess=()=>resolve(open.result)
      open.onerror=open.onblocked=()=>resolve(null)
    }catch{resolve(null)}
  })
}
async function transact(key,item){
  const db=await database()
  if(!db)return null
  return new Promise(resolve=>{
    try{
      const tx=db.transaction('slots',item===undefined?'readonly':'readwrite')
      const store=tx.objectStore('slots')
      const req=item===undefined?store.get(key):item===null?store.delete(key):store.put(item,key)
      tx.oncomplete=()=>resolve(item===undefined?req.result:true)
      tx.onabort=tx.onerror=()=>resolve(null)
    }catch{resolve(null)}
  })
}
function updateSlots(){
  if(mode==='failure')$('recover').hidden=!latest()
  if(mode==='menu'){
    $('resume').hidden=!resumeSlot()
    $('begin').classList.toggle('primary',!resumeSlot())
  }
  if(panel.open&&!$('records').hidden)showSlots()
}
function parseRecord(record){
  const meta=JSON.parse(record)
  if(!plan('record',{simulation:meta?.simulation,expected:sim,ticks:meta?.ticks}))throw Error('This save requires a different game or version.')
  return meta
}
// Saves that another version of the game wrote. They stay stored under its fingerprint.
let foreign=[],foreignTold=false
function tellForeign(){
  if(!library().tell)return
  foreignTold=true
  notice(saveKeys.notice,saveKeys.duration)
}
// Only the metadata crosses into the input surface. Dates come from a
// browser store and may be legacy strings, so retain their original keys.
function catalog(item,history,fields){
  const date=new Date(item?.date).getTime()
  return plan('catalog',{...fields,build,simulation:sim,history,record:typeof item?.record==='string',
    validDate:Number.isFinite(date),date,dateKey:String(item?.date)})
}
function refuse(item){
  item.invalid=item.other=true
  const history=storage.read(saveKeys.refused)
  storage.write(saveKeys.refused,plan('remember',{build,simulation:sim,history,
    from:item.from,slot:item.slot,dateKey:String(item.date)}))
}
async function readForeign(){
  const {family}=saveKeys,items=new Map(),history=storage.read(saveKeys.refused)
  const add=(key,item)=>{
    const previous=new Date(items.get(key)?.date).getTime()
    const match=catalog(item,history,{foreign:true,key:key.slice(family.length),previous})
    if(match)items.set(key,{...item,...match})
  }
  const db=await database()
  const keys=db?await new Promise(resolve=>{
    try{
      const read=db.transaction('slots').objectStore('slots').getAllKeys(IDBKeyRange.bound(family,family+'\uffff'))
      read.onsuccess=()=>resolve(read.result);read.onerror=()=>resolve([])
    }catch{resolve([])}
  }):[]
  for(const key of keys)add(key,await transact(key))
  try{
    for(let i=0;i<localStorage.length;i++){
      const key=localStorage.key(i)
      if(key.startsWith(family))add(key,storage.read(key))
    }
  }catch{}
  foreign=[...items.values()]
  updateSlots();tellForeign()
}
async function readSlots(){
  const savedSlots=slots.filter(s=>s.stored).map(s=>s.id)
  const saved=await Promise.all(savedSlots.map(slot=>transact(saveKeys.prefix+slot)))
  const history=storage.read(saveKeys.refused)
  for(const [i,slot]of savedSlots.entries()){
    const fallback=storage.read(saveKeys.prefix+slot)
    const local=plan('readSlot',{fallback:!!fallback,persistent:!!saved[i],date:fallback?.date,previous:saved[i]?.date})
    const item=local?fallback:saved[i]
    const match=catalog(item,history,{slot,known:records.has(slot)})
    if(!match)continue
    try{const {ticks}=parseRecord(item.record);records.set(slot,{...item,...match,ticks})}catch{}
  }
  updateSlots()
  await readForeign()
}
async function store({id:slot,record,state:kept,hud:state}){
  if(!game||!slots.some(item=>item.id===slot))return
  const item={record,ticks:state.tick,ended:!!state.outcome,date:Date.now(),slot,state:kept},key=saveKeys.prefix+slot
  records.set(slot,item)
  updateSlots()
  // The state only spares a replay. Without room for both, the recording goes alone.
  const {state:_,...plain}=item
  const persisted=await transact(key,item)||await transact(key,plain)
  if(records.get(slot)!==item)return
  if(persisted)storage.remove(key)
  const saved=persisted||storage.write(key,plain)
  const final=plan('saved',{slot,saved,auto:records.get('auto')?.date,date:item.date})
  if(final.notice)notice(final.notice,4000)
  if(final.removeAuto){
    records.delete('auto')
    storage.remove(saveKeys.prefix+'auto')
    await transact(saveKeys.prefix+'auto',null)
    updateSlots()
  }
}
function download(item){
  if(!item)return
  const file=document.createElement('a')
  file.href=URL.createObjectURL(new Blob([item.record],{type:'application/json'}))
  file.download=game.id+'-'+item.ticks+'.json'
  file.click()
  setTimeout(()=>URL.revokeObjectURL(file.href),1500)
}
function showSlots(){
  const list=$('slots')
  list.replaceChildren()
  const view=library()
  if(!view.rows.length)list.textContent='No saved games yet.'
  for(const row of view.rows){
    const item=view.item(row)
    const group=document.createElement('section'),name=document.createElement('strong')
    group.className='slot'
    group.dataset.slot=row.slot
    name.textContent=row.label+' · '+clock(item.ticks/60)+'  '
    const date=document.createElement('time')
    date.dateTime=new Date(item.date).toISOString()
    date.textContent=new Date(item.date).toLocaleString(undefined,{dateStyle:'medium',timeStyle:'short'})
    name.append(date);group.append(name)
    const button=(title,fn)=>{
      const b=document.createElement('button');b.textContent=title;b.onclick=fn;group.append(b)
    }
    if(row.description)group.append(row.description)
    if(row.resume)button('Continue',()=>start(item))
    if(row.replay)button('Replay',()=>start(item,true))
    button('Download',()=>download(item))
    list.append(group)
  }
}
async function openFile(file){
  if(!file)return
  try{
    if(!plan('file',{size:file.size}))throw Error('Choose a recording smaller than 128 MiB.')
    const record=await file.text(),{ticks}=parseRecord(record)
    records.set('imported',{record,ticks,date:Date.now(),slot:'imported'})
    showSlots()
  }catch(e){notice('Could not open save. '+e.message)}
}

function gesture(play=false){
  audio.unlock()
  if(play)input.requestLock()
}

function settings(){
  const {keys,...values}=prefs
  storage.write(settingsKey,values)
  storage.write('arcade.keys.'+game.id,keys)
  const view=plan('settings',{size:prefs.textSize,motion:prefs.motion,sound:prefs.sound})
  document.documentElement.style.fontSize=view.font+'px'
  document.body.dataset.contrast=String(prefs.contrast)
  document.body.dataset.motion=view.motion
  icon('audio',view.icon,view.label)
  $('audio').setAttribute('aria-pressed',String(prefs.sound))
  $('sound').checked=prefs.sound
  audio.settings()
  if(!prefs.captions)announce('captions','')
  fitTitle()
}
function bindSettings(){
  for(const [name,label] of levels){
    const row=document.createElement('label'),slider=document.createElement('input'),output=document.createElement('output')
    Object.assign(slider,{id:name==='ui'?'interface':name,type:'range',min:0,max:1,step:.05})
    output.htmlFor.add(slider.id)
    row.append(label,slider,output)
    $('levels').append(row)
  }
  for(const key of Object.keys(defaults)){
    const el=$(({captions:'captionsOn',ui:'interface'})[key]||key)
    if(el.type==='checkbox')el.checked=prefs[key]
    else el.value=prefs[key]
    const read=()=>{
      if(el.type==='range'){
        prefs[key]=el.valueAsNumber
        el.nextElementSibling.value=Math.round(100*prefs[key])+'%'
      }else if(el.type==='checkbox')prefs[key]=el.checked
      else prefs[key]=el.value
    }
    read()
    el.addEventListener(el.type==='range'?'input':'change',()=>{
      read();settings()
      if(key==='sound')audio.unlock()
    })
  }
  $('lookOptions').hidden=!config.controls?.look
  $('lockLabel').hidden=!canvas.requestPointerLock
  $('expand').hidden=!document.fullscreenEnabled
  settings()
}
function keys(){
  capture=null
  announce('captureHint','Select a key to change it. Escape cancels.')
  $('keys').replaceChildren()
  const view=plan('keys',{bindings:input.bindings,names:input.padNames,tips:ui.tips,look:!!config.controls?.look})
  for(const b of view.controls){
    const row=document.createElement('div')
    row.className='binding'
    const button=document.createElement('button')
    button.dataset.ref=b.ref
    button.textContent=b.name
    button.setAttribute('aria-label',b.access)
    button.onclick=()=>{
      if(capture)capture.dataset.capture='false'
      input.queue.rules.clearCapture()
      button.dataset.capture='true';capture=button
      announce('captureHint',b.instruction)
    }
    const other=document.createElement('small')
    other.textContent=b.other
    row.append(b.label,other,button)
    $('keys').append(row)
  }
  announce('how',view.help)
}
// Another controller is in use, and its buttons may have other names.
function padChanged(){
  if(!panel.open||$('bindings').hidden||capture)return
  const ref=document.activeElement?.dataset.ref
  keys()
  if(ref)[...$('keys').querySelectorAll('button')].find(b=>b.dataset.ref===ref)?.focus()
}
function showPanel(page){
  const pages={options:'Settings',bindings:'Controls',records:'Saves & replays'}
  for(const id of Object.keys(pages))$(id).hidden=page!==id
  announce('panelTitle',s(page,pages[page]))
  announce('panelStatus','')
  if(page==='bindings'){
    keys()
  }else if(page==='records')showSlots()
  panel.showModal()
  panel.scrollTop=0
}
function navigate(intent){
  if(!prefs)return
  const action=plan('navigate',{input:intent,phase:mode,panel:panel.open,capture:!!capture,opening,saved:!!resumeSlot()})
  switch(action){
    case 'cancel':
      capture.dataset.capture='false'
      capture=null
      announce('captureHint','Change cancelled.')
      break
    case 'close':panel.close();break
    case 'leave':turnBack();break
    case 'menu':menu();break
    case 'resume':$('resume').click();break
    case 'pause':pause();break
    case 'begin':$('begin').click();break
    case 'playback':toggleReplay();break
    case 'enter':transition('enter');break
    case 'restore':start(resumeSlot());break
  }
}
function back(){navigate('back')}
function accept(){navigate('accept')}
function keyboard(e){
  const event=plan('keyboard',{...keyFlags(e),key:e.code,repeat:e.repeat,capture:!!capture,panel:panel.open,phase:mode,editing:!!gui(e.target)})
  if(event.prevent)e.preventDefault()
  if(event.back)back()
  if(event.accept)accept()
  if(event.capture){
    const key=input.queue.capture(e,e.type!=='keyup',e.type==='pointerdown'?'Mouse'+e.button:e.code)
    if(key===undefined)return true
    if(key==='Escape'){back();return true}
    const ref=capture.dataset.ref
    const error=input.remap(ref,key)
    if(error)announce('captureHint',error)
    else{
      settings();keys()
      ;[...$('keys').querySelectorAll('button')].find(b=>b.dataset.ref===ref)?.focus()
      announce('captureHint','Key changed.')
    }
  }
  return !!event.handled
}
function bindPage(){
  window.addEventListener('keyup',e=>{if(capture)keyboard(e)})
  window.addEventListener('pointerdown',e=>{
    if(capture&&e.pointerType==='mouse'&&(e.shiftKey||e.ctrlKey||e.altKey||e.metaKey))keyboard(e)
  })
  window.addEventListener('blur',()=>{if(capture)back()})
  for(const svg of document.querySelectorAll('button svg')){
    svg.setAttribute('viewBox','0 0 24 24')
    svg.setAttribute('aria-hidden','true')
  }
  $('again').onclick=()=>location.reload()
  $('recover').onclick=()=>download(latest())
  $('begin').onclick=$('restart').onclick=()=>start()
  $('resume').onclick=()=>navigate('resume')
  $('pause').onclick=pause
  $('turnBack').onclick=turnBack
  $('turnBack').onkeydown=e=>{if(e.repeat&&e.key==='Enter')e.preventDefault()} // Held since Continue.
  $('home').onclick=$('leaveReplay').onclick=menu
  $('save').onclick=()=>post('save',{id:'manual'})
  $('audio').onclick=()=>{
    prefs.sound=!prefs.sound
    settings();audio.unlock()
    if(prefs.sound)audio.play('click',{bus:'ui'})
  }
  $('settings').onclick=()=>showPanel('options')
  $('guide').onclick=()=>showPanel('bindings')
  $('saves').onclick=()=>showPanel('records')
  $('defaults').onclick=()=>{prefs.keys={};input.refresh();settings();keys()}
  $('close').onclick=()=>panel.close()
  panel.onclose=()=>{
    capture=null
    if(ready&&profile()!==quality)changeQuality()
  }
  $('import').onclick=()=>$('file').click()
  $('file').onchange=e=>{openFile(e.target.files[0]);e.target.value=''}
  $('expand').onclick=async()=>{
    try{
      if(document.fullscreenElement)await document.exitFullscreen()
      else await document.documentElement.requestFullscreen()
    }catch{notice('Full screen is unavailable.')}
  }
  document.addEventListener('fullscreenchange',()=>icon('expand',document.fullscreenElement?'collapse':'expand',
    document.fullscreenElement?'Exit full screen':'Full screen'))
  $('playback').onclick=toggleReplay
  $('scrub').oninput=e=>transition('scrub',{target:e.target.valueAsNumber})
  document.addEventListener('visibilitychange',()=>{
    stamp=deadline=0;metrics.visibility++
    if(document.hidden){pause();progress?.flush();audio?.suspend()}
  })
  // A controller can start play before the browser permits Web Audio. The
  // first trusted interaction on the page can unlock it without a restart.
  for(const name of ['pointerdown','keydown'])document.addEventListener(name,e=>{
    if(e.isTrusted&&active&&prefs?.sound&&audio?.ctx?.state!=='running')audio?.unlock()
  })
  window.addEventListener('blur',pause)
  window.addEventListener('pagehide',()=>{pause();progress?.flush();videoBridge.dispose()})
  watchViewport(resize)
}

function configure(data){
  const initial=plan('boot',startup)
  ;({prefs,defaults,levels,slots}=initial)
  quality=initial.display.quality
  game=data.game;hud=data.initial;sim=data.simulation
  progress=new Keeper(new Progress(game.id,build),document=>post('progress',{document}))
  progress.start()
  config=game.play||{}
  ui=config.ui||{}
  const landmarks=data.landmarks?.filter(l=>l.components?.Camera)
  menuCamera=plan('camera',{id:ui.menuCamera,camera:data.initial.play?.camera,landmarks})
  const saved=storage.read('arcade.keys.'+game.id)
  if(saved&&typeof saved==='object'&&!Array.isArray(saved))prefs.keys=saved
  saveKeys=plan('saveKeys',{game:game.id,simulation:sim})
  readSlots()
  input=new PlayerInput(canvas,config.controls||{},prefs,{pause,notice,back,accept,key:keyboard,pad:padChanged})
  transition('boot')
  display=new Display(ui,prefs,input)
  audio=new Mixer({base:config.audio},prefs,build,(caption,ms)=>display.caption(caption,ms),data.audioModule,game.budgets)
  const mixer=audio
  mixer.graphLoad?.then(()=>{if(mixer.occlusion)post('acoustics',{config:mixer.occlusion})})
  bindSettings()
  for(const id of ['save','home','restart','again','recover','defaults','import','guide','saves']){
    const target=$(id).querySelector('span')||$(id)
    target.textContent=s(id,target.textContent)
  }
  canvas.setAttribute('aria-label',[game.name,ui.tips,s('pauseHint','Press Escape to pause.')].filter(Boolean).join('. '))
  title(ui.title)
  resize()
}
function resize(){
  if(!prefs)return
  const viewport=plan('viewport',{env:environment(),quality})
  ;({width,height,scale,compact}=viewport)
  display?.resize(viewport.w,viewport.h,compact)
  fitTitle()
  cut=true;metrics.resizes++
}
function changeQuality(){
  transition('suspend',{changing:true})
  quality=profile()
  resize()
  post('quality',{quality})
}

function changed(data){
  hud=data.hud
  const event=plan('status',{phase:mode,paused:replay?.paused,all:data.all,busy,
    hidden:document.hidden,tick:hud.tick,last:lastAuto,ended:!!hud.outcome})
  if(event.jump){cameraArm=undefined;audio?.state(hud.tick,data.listener?{...hud.play,camera:data.listener}:hud.play,data.events,true,data.acoustics)}
  if(!event.update)return
  display.update(hud.play)
  if(event.sound){
    audio.state(hud.tick,data.listener?{...hud.play,camera:data.listener}:hud.play,data.events,false,data.acoustics)
    input?.haptics.events(data.events,hud.tick,{live:event.haptics})
  }
  if(event.result)transition('result')
  else if(event.autosave){
    lastAuto=hud.tick
    post('save',{id:'auto'})
  }
}
function receivedFrame(data){
  const job=frameJob
  if(!job)return
  const previous=metrics.input.at(-1)
  const action=plan('receipt',{
    expected:job.sequence,sequence:data.sequence,run,owner:job.run,busy,
    phase:mode,input:!!job.input,elapsed:job.elapsed,tick:data.tick,last:job.tick,
    neutral:job.neutral,changed:job.changed,held:!!(previous&&Object.keys(previous.values).length),
  })
  if(!action)return
  frameJob=null
  metrics.frames++
  metrics.workerMs=data.worker
  metrics.memory=data.memory
  if(!action.current)return
  cameraArm=data.cameraArm
  if(action.release)neutral=false
  else if(action.commit)input.commit()
  if(action.trace){
    if(!metrics.firstAcknowledged)metrics.firstAcknowledged=now()
    const receipt=hud.receipt?.tick===job.tick+1?hud.receipt:null
    if(receipt?.accepted&&!metrics.firstAccepted)metrics.firstAccepted=now()
    if(!previous||previous.run!==run||JSON.stringify(previous.values)!==JSON.stringify(job.input)){
      bounded(metrics.input,{run,tick:job.tick+1,values:job.input,device:job.device,accepted:receipt?.accepted})
    }
  }
  tick=data.tick
  if(action.first){
    metrics.firstFrame=now()
    menu()
  }
  if(action.draw){
    display.draw(data.matrix)
    if(replay)transition('time')
  }
}
function receive({data:d}){
  if(mode==='failure'&&d.type!=='snapshot')return
  switch(d.type){
    case 'load':
      $('load').value=d.amount
      // Early loader progress arrives before the page has the Wasm module.
      announce('progress',prefs?plan('load',{slow:d.slow,amount:d.amount,caption:d.caption}):d.caption)
      break
    case 'world':configure(d);break
    case 'ready':
      shown.show()
      transition('ready');metrics.ready=now();metrics.load=d.metrics
      $('load').value=.92;announce('progress','Drawing the first frame');break
    case 'frame':receivedFrame(d);break
    case 'state':changed(d);break
    case 'progress':progress.take(d.write);break
    case 'opening':transition('opening',{id:d.request,done:d.tick,ticks:d.ticks,now:now()});break
    case 'restored':case 'reset':case 'seeked':case 'invalid':
      transition(d.type,{id:d.id,reason:d.reason});break
    case 'snapshot':store(d);break
    case 'statistics':metrics.graphics={frame:d.frame,internal:d.internal,bytes:d.bytes,gi:d.gi,profile:d.profile};break
    case 'recovering':transition('suspend');break
    case 'recovered':shown.show();transition('recover');break
    case 'canvas':{const surface=shown.renew();post('canvas',{canvas:surface},[surface]);break}
    case 'skip':frameJob=null;metrics.skips++;break
    case 'level':bounded(metrics.levels,d,48);break
    case 'video':videoBridge.handle(d);break
    case 'acoustics':if(d.snapshot)audio?.applyAcousticsSnapshot?.(d.snapshot);break
    case 'notice':notice(d.text);break
    case 'rejected':notice(d.reason);break
    case 'error':fail(d.reason);break
  }
}
function frame(t){
  if(mode==='failure')return
  requestAnimationFrame(frame)
  if(document.hidden)return
  input?.poll()
  if(!ready||frameJob||busy)return
  const timing=plan('frame',{phase:mode,paused:replay?.paused,compact,now:t,deadline,stamp,tick,end:replay?.end,
    camera:menuCamera,motion:prefs.motion,drift:ui.drift,portrait:innerHeight>innerWidth,portraitScale:ui.portraitFovScale})
  if(!timing)return
  ;({deadline,stamp}=timing)
  if(timing.delta)bounded(metrics.intervals,timing.delta,180)
  const {elapsed,speed,menu,time,camera}=timing
  const args={sequence:++sequence,width,height,scale,elapsed,speed,cut,rebuild:cut,
    menu,time,reducedMotion:prefs.motion,fovScale:prefs.fovScale}
  const job={sequence,run,tick,elapsed}
  if(camera)args.camera=camera
  if(mode==='playing'){
    job.neutral=neutral
    args.input=job.input=neutral?{}:input.sample(elapsed)
    job.device=input.device
    job.changed=Object.keys(args.input).length>0
    if(job.changed&&!metrics.firstInput)metrics.firstInput=now()
  }
  if(speed)audio.update(tick,cameraArm?.resolved?{...hud.play,camera:cameraArm.resolved}:hud.play)
  frameJob=job
  post('frame',args)
  cut=false
}

// A read-only, detached report for browser tests. There is no command or
// authoring endpoint in the exported build.
export function inspect(){
  const visible=panel.open?panel:document
  const nodes=[...visible.querySelectorAll('button,select,input,h1,h2,.stat,#meter,#callout,#hint,#captions')]
    .filter(n=>n.offsetWidth&&n.offsetHeight)
    .map((n,order)=>{
      const {x,y,width,height}=n.getBoundingClientRect()
      return {id:n.id||n.dataset.id||n.dataset.ref,label:n.getAttribute('aria-label')||n.labels?.[0]?.innerText||n.innerText,
        order,rect:{x,y,width,height},focused:n===document.activeElement}
    })
  const intervals=[...metrics.intervals].sort((a,b)=>a-b)
  const p=q=>intervals[Math.max(0,Math.ceil(intervals.length*q)-1)]
  return structuredClone({build,game:game?.id,phase:mode,tick,quality,width,height,scale,simulation:sim,
    camera:cameraArm?.resolved||hud?.play?.camera,...(cameraArm&&{cameraArm}),level:hud?.play?.level,outcome:hud?.outcome,replay,input:input?.inspect(),hud:display?.inspect(),audio:audio?.inspect(),
    settings:prefs,nodes,metrics:{...metrics,frameMs:{p50:p(.5),p95:p(.95)}}})
}

bindPage()
resize()
try{
  const unsupported=webgpuIssue(canvas)
  if(unsupported)throw unsupported
  const surface=canvas.transferControlToOffscreen()
  worker=new Worker(new URL('./runtime.mjs',import.meta.url),{type:'module'})
  worker.onmessage=afterRules(e=>{try{receive(e)}catch(error){fail(error.message)}},fail)
  worker.onerror=e=>fail(e.message)
  worker.onmessageerror=()=>fail('The game returned an unreadable frame.')
  post('init',{canvas:surface,renews:true,build,world,arcade:startup,renderer:outputOptions(),simulationThreads:simulationThreads()},[surface])
  requestAnimationFrame(frame)
}catch(e){fail(e)}
