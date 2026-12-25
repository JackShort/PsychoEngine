// Static player for an authored game. Only the local worker can advance, save,
// restore or replay the simulation. DOM state never becomes part of a recording.
import {PlayerInput,keyName} from './dom-input.mjs'
import {afterRules} from './input.mjs'
import {Display,clock} from './hud.mjs'
import {Mixer} from './audio.mjs'
import {Progress,Keeper} from './progress.mjs'
import {phone,webgpuIssue,failureText,watchViewport,outputOptions} from './support.mjs'

const $=id=>document.getElementById(id)
const canvas=$('world'),panel=$('panel')
const build=document.querySelector('meta[name=build]').content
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
const defaults={
  quality:'auto',fovScale:1,textSize:1,contrast:false,motion:matchMedia('(prefers-reduced-motion:reduce)').matches,
  sound:true,captions:true,volume:.75,ambient:.74,music:.52,effects:.91,dialogue:1,ui:.65,
  deadzone:.18,sensitivity:1,invertY:false,pointerLock:false
}
const settingsKey='arcade.preferences.1'
const prefs={...defaults,keys:{}}
const savedPrefs=storage.read(settingsKey)
for(const [k,v] of Object.entries(defaults))if(typeof savedPrefs?.[k]===typeof v)prefs[k]=savedPrefs[k]
const profile=()=>['mobile','compact','standard','high','ultra'].includes(prefs.quality)?prefs.quality:phone()?'mobile':
  innerWidth<740||navigator.hardwareConcurrency<=4||navigator.maxTouchPoints>0&&innerHeight<680?'compact':'standard'
// Mobile shares Compact's content, frame rate and display size, renders
// fewer internal pixels and leaves out the lens passes.
const reduced=()=>quality==='compact'||quality==='mobile'
let quality=profile(),width,height,scale
let worker,game,config,ui={},hud,sim,input,display,audio,menuCamera
let cameraArm,progress
let mode='loading',ready=false,frameJob,operation,replay,recovery,sequence=0
let stamp=0,deadline=0,tick=0,cut=true,lastAuto=0,capture,noticeTimeout,run=0,neutral=false
const records=new Map()
const metrics={shell:now(),frames:0,skips:0,visibility:0,resizes:0,recoveries:0,intervals:[],input:[],phases:[],levels:[]}
const inWorld=()=>mode==='playing'||mode==='replay'
const playing=()=>mode==='playing'||mode==='replay'&&!replay.paused
const titleScreen=()=>mode==='menu'||mode==='loading'
const s=(id,fallback)=>typeof ui.strings?.[id]==='string'?ui.strings[id]:fallback
const bounded=(list,item,capacity=72)=>{if(list.length===capacity)list.shift();list.push(item)}

function post(op,data={},transfer=[]){worker?.postMessage({op,...data},transfer)}
function notice(message,ms=2650){
  clearTimeout(noticeTimeout)
  const target=panel.open?'panelStatus':'status'
  announce(target,message)
  noticeTimeout=setTimeout(()=>announce(target,''),ms)
}
function phase(next){
  const prev=mode
  mode=document.body.dataset.phase=next
  bounded(metrics.phases,{mode,at:Math.round(now()),tick})
  if(next!=='playing')input?.deactivate()
  if(panel.open&&next!=='recovering')panel.close()
  $('cover').hidden=inWorld()
  $('hud').hidden=!inWorld()
  $('tools').hidden=!['menu','paused','result'].includes(next)
  $('transport').hidden=next!=='replay'
  $('pause').hidden=next==='replay'
  if(next!=='playing'&&next!=='replay')display?.clearMessage()
  if(prev!==next)announce('status','')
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
  const max=el.clientWidth*(document.body.dataset.style==='bold'?.94:.985)
  el.dataset.measure=el.childElementCount===1?'word':'line'
  const longest=Math.max(...[...el.children].map(s=>s.offsetWidth))
  delete el.dataset.measure
  if(longest>max)el.style.fontSize=Math.max(26,Math.floor(base*max/longest))+'px'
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
function wait(heading){
  phase('starting')
  $('load').removeAttribute('value')
  cover('',ui.title,'',[],heading)
}
function menu(){
  const rewind=['paused','replay','result'].includes(mode)
  // After a lost graphics device its run would come up behind the menu.
  if(operation?.item)post('leaveSave')
  replay=null;operation=null
  phase('menu')
  if(rewind){
    run++
    post('reset',{id:'menu-'+(++sequence),seed:game.seed,seat:0})
    progress.start()
  }
  cut=true
  $('begin').querySelector('span').textContent=ui.start||s('play','Play')
  $('resume').querySelector('span').textContent=s('continue','Continue')
  $('begin').classList.toggle('primary',!resumeSlot())
  cover(ui.eyebrow,ui.title,ui.description??game.description,resumeSlot()?['resume','begin']:['begin'])
  tellForeign()
}
function pause(){
  if(mode==='replay')return replayPaused(true)
  if(mode!=='playing')return
  phase('paused')
  $('resume').querySelector('span').textContent=s('resume','Resume')
  cover(game.name,s('paused','Paused'),ui.tips||game.description,['resume','save','restart','home'])
  focus('resume')
  if(tick)post('save',{id:'auto'})
}
function enter(releaseHeld=mode==='paused'){
  if(mode==='paused')run++
  // The last committed tick before a pause or save can still hold a button.
  // Retire it before delivering new taps, even if both arrive between frames.
  neutral=releaseHeld
  tick=hud.tick
  phase('playing')
  if(hud.outcome)return result()
  if(document.hidden)return pause()
  input.activate()
  display.update(hud.play)
}
function result(){
  const win=hud.outcome?.winner===0
  const heading=win?ui.win||s('won','Complete'):ui.lose||s('lost','Game over')
  const message=hud.play?.result||String(hud.outcome?.reason||'').replaceAll('_',' ')
  phase('result')
  $('begin').classList.add('primary')
  $('begin').querySelector('span').textContent=s('again','Play again')
  cover(game.name,heading,message,['begin','home'])
  post('save',{id:'last'})
  focus('begin')
}
function fail(reason){
  if(mode==='failure')return
  ready=false;operation=null;frameJob=null
  phase('failure')
  const text=failureText(reason,'Unable to continue',360)
  cover(game?.name||document.title,text.title,text.message,latest()?['again','recover']:['again'])
  $('blurb').setAttribute('role','alert');document.body.dataset.reason=text.code
  focus('again')
}

// Saves retain the worker's original checksummed recording, including all inputs.
// The simulation fingerprint selects compatible slots across presentation builds.
const prefix=()=> 'arcade.'+game.id+'.'+sim+'.'
const slotNames={manual:'Saved game',auto:'Autosave',last:'Last run',recovery:'Recovery',imported:'Imported file'}
const sorted=()=>[...records.values()].sort((a,b)=>b.date-a.date)
const latest=()=>sorted()[0]
const resumes=r=>!['last','imported'].includes(r.slot)&&!r.ended&&!r.invalid
// Another version's save may fit. Only opening it shows that.
const resumeSlot=()=>sorted().find(resumes)??foreign.find(resumes)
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
  if(meta?.simulation!==sim||!Number.isInteger(meta.ticks)||meta.ticks<0)throw Error('This save requires a different game or version.')
  return meta
}
// Saves that another version of the game wrote. They stay stored under its fingerprint.
let foreign=[],foreignTold=false
function tellForeign(){
  if(foreignTold||!foreign.length||mode!=='menu'||resumeSlot())return
  foreignTold=true
  notice('A saved game from another version is still here. See Saves & replays.',8000)
}
// What this build tried and could not go on from. Another build tries again.
const mark=item=>(item.from??sim)+'.'+item.slot+'.'+item.date
function marks(){
  const kept=storage.read('arcade.'+game.id+'.refused')
  return kept?.build===build&&Array.isArray(kept.saves)?kept.saves:[]
}
function refuse(item){
  item.invalid=item.other=true
  storage.write('arcade.'+game.id+'.refused',{build,saves:[...marks(),mark(item)].slice(-64)})
}
async function readForeign(){
  const family='arcade.'+game.id+'.',items=new Map(),refused=marks()
  const add=(key,item)=>{
    const [from,slot,more]=key.slice(family.length).split('.')
    if(from===sim||more!==undefined||!Object.hasOwn(slotNames,slot)||typeof item?.record!=='string')return
    if(!Number.isFinite(new Date(item.date).getTime())||items.get(key)?.date>=item.date)return
    const row={...item,slot,from}
    row.invalid=row.other=refused.includes(mark(row))
    items.set(key,row)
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
  foreign=[...items.values()].sort((a,b)=>b.date-a.date)
  updateSlots();tellForeign()
}
async function readSlots(){
  const slots=Object.keys(slotNames).filter(s=>s!=='imported')
  const saved=await Promise.all(slots.map(slot=>transact(prefix()+slot)))
  for(const [i,slot]of slots.entries()){
    const fallback=storage.read(prefix()+slot)
    const item=fallback&&(!saved[i]||fallback.date>saved[i].date)?fallback:saved[i]
    if(!item?.record||!Number.isFinite(new Date(item.date).getTime())||records.has(slot))continue
    try{const {ticks}=parseRecord(item.record);const row={...item,ticks,slot};row.invalid=row.other=marks().includes(mark(row));records.set(slot,row)}catch{}
  }
  updateSlots()
  await readForeign()
}
async function store({id:slot,record,state:kept,hud:state}){
  if(!Object.hasOwn(slotNames,slot)||!game)return
  const item={record,ticks:state.tick,ended:!!state.outcome,date:Date.now(),slot,state:kept},key=prefix()+slot
  records.set(slot,item)
  updateSlots()
  // The state only spares a replay. Without room for both, the recording goes alone.
  const {state:_,...plain}=item
  const persisted=await transact(key,item)||await transact(key,plain)
  if(records.get(slot)!==item)return
  if(persisted)storage.remove(key)
  const saved=persisted||storage.write(key,plain)
  if(slot==='manual')notice(saved?'Game saved':'Storage unavailable. Download the save before leaving.',4000)
  if(slot==='last'&&saved&&(records.get('auto')?.date??0)<=item.date){
    records.delete('auto')
    storage.remove(prefix()+'auto')
    await transact(prefix()+'auto',null)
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
  if(!records.size&&!foreign.length)list.textContent='No saved games yet.'
  for(const item of sorted()){
    const group=document.createElement('section'),name=document.createElement('strong')
    group.className='slot'
    group.dataset.slot=item.slot
    name.textContent=slotNames[item.slot]+' · '+clock(item.ticks/60)+'  '
    const date=document.createElement('time')
    date.dateTime=new Date(item.date).toISOString()
    date.textContent=new Date(item.date).toLocaleString(undefined,{dateStyle:'medium',timeStyle:'short'})
    name.append(date);group.append(name)
    const button=(title,fn)=>{
      const b=document.createElement('button');b.textContent=title;b.onclick=fn;group.append(b)
    }
    if(!item.ended&&!item.invalid)button('Continue',()=>start(item))
    if(item.ticks&&!item.invalid)button('Replay',()=>start(item,true))
    if(item.invalid)group.append(item.other?'From another version of this game. It does not fit this one.':'Cannot restore this recording.')
    button('Download',()=>download(item))
    list.append(group)
  }
  for(const item of foreign){
    const group=document.createElement('section'),name=document.createElement('strong'),date=document.createElement('time')
    group.className='slot';group.dataset.slot='other'
    name.textContent=slotNames[item.slot]+' · '+clock(item.ticks/60)+'  '
    date.dateTime=new Date(item.date).toISOString()
    date.textContent=new Date(item.date).toLocaleString(undefined,{dateStyle:'medium',timeStyle:'short'})
    name.append(date);group.append(name,item.invalid?'From another version of this game. It does not fit this one.':'From another version of this game.')
    const button=(title,fn)=>{
      const b=document.createElement('button');b.textContent=title;b.onclick=fn;group.append(b)
    }
    if(!item.ended&&!item.invalid)button('Continue',()=>start(item))
    button('Download',()=>download(item))
    list.append(group)
  }
}
async function openFile(file){
  if(!file)return
  try{
    if(file.size>128*1024*1024)throw Error('Choose a recording smaller than 128 MiB.')
    const record=await file.text(),{ticks}=parseRecord(record)
    records.set('imported',{record,ticks,date:Date.now(),slot:'imported'})
    showSlots()
  }catch(e){notice('Could not open save. '+e.message)}
}

function gesture(play=false){
  audio.unlock()
  if(play)input.requestLock()
}
function start(item,watch=false){
  if(!ready||operation)return
  const id='open-'+(++sequence)
  operation={id,item,watch,previous:mode}
  wait(item?watch?'Opening replay':'Restoring game':'Starting')
  gesture(!watch)
  if(item)post('restore',{record:item.record,state:item.state,id})
  else post('reset',{id,seed:game.seed,seat:0})
  // A save opens in slices, and the run before it is there until `restored` comes.
  if(!item)progress.start()
}
// The game goes on as it stood, unless the save was open before the worker heard of this.
let left
let shown=0
function turnBack(e){
  // A second press on Continue does not mean the button that came up in between. Escape does.
  if(!operation?.item||e&&now()-shown<400)return
  post('leaveSave')
  left=operation;operation=null
  comeBack(left)
}
function comeBack({previous}){
  if(previous==='paused'){phase('playing');pause()}
  else menu()
}
function opened(id){
  const one=operation??left
  if(one?.id!==id)return
  const {item,watch}=one
  operation=left=null
  tick=lastAuto=hud.tick
  run++
  cut=true
  display.reset()
  if(watch){
    replay={end:item.ticks,paused:false,seek:null,desired:0}
    phase('replay')
    icon('playback','pause','Pause replay')
    $('scrub').max=item.ticks
    seek(0)
  }else enter(!!item)
}
function replayPaused(paused){
  if(mode!=='replay')return
  replay.paused=paused
  stamp=deadline=0
  icon('playback',paused?'play':'pause',paused?'Play replay':'Pause replay')
  audio.scene(paused?'paused':'replay',tick)
}
function seek(n){
  if(!replay)return
  replay.desired=Math.max(0,Math.min(replay.end,Math.round(n)))
  if(replay.seek)return
  replay.seek='seek-'+(++sequence)
  post('seek',{id:replay.seek,tick:replay.desired})
}
function replayTime(){
  if(!replay||replay.seek)return
  $('scrub').value=tick
  announce('elapsed',clock(Math.floor(tick/60))+' / '+clock(Math.floor(replay.end/60)))
  if(tick>=replay.end&&!replay.paused)replayPaused(true)
}
function seeked({id}){
  if(!replay||id!==replay.seek)return
  replay.seek=null
  if(replay.desired!==hud.tick)return seek(replay.desired)
  tick=hud.tick
  run++;cut=true;stamp=deadline=0
  display.reset();display.update(hud.play)
  audio.scene(replay.paused?'paused':'replay',tick)
  replayTime()
}
function toggleReplay(){
  if(!replay)return
  if(tick>=replay.end)seek(0)
  replayPaused(!replay.paused)
}

function settings(){
  const {keys,...values}=prefs
  storage.write(settingsKey,values)
  storage.write('arcade.keys.'+game.id,keys)
  document.documentElement.style.fontSize=16*prefs.textSize+'px'
  document.body.dataset.contrast=String(prefs.contrast)
  document.body.dataset.motion=prefs.motion?'reduced':'normal'
  icon('audio',prefs.sound?'audio':'muted',prefs.sound?'Mute sound':'Enable sound')
  $('audio').setAttribute('aria-pressed',String(prefs.sound))
  $('sound').checked=prefs.sound
  audio.settings()
  if(!prefs.captions)announce('captions','')
  fitTitle()
}
function bindSettings(){
  const levels={volume:'Master',music:'Music',ambient:'Ambience',effects:'Effects',dialogue:'Dialogue',ui:'Interface'}
  for(const [name,label] of Object.entries(levels)){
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
  for(const b of input.bindings){
    const row=document.createElement('div')
    row.className='binding'
    const button=document.createElement('button')
    const name=keyName(b.keys[0])||'Assign'
    button.dataset.ref=b.ref
    button.textContent=name
    button.setAttribute('aria-label',b.label+' · '+name)
    button.onclick=()=>{
      if(capture)capture.dataset.capture='false'
      input.queue.rules.clearCapture()
      button.dataset.capture='true';capture=button
      announce('captureHint','Press a key, tap a modifier or hold it with a key or click for '+b.label+'.')
    }
    const other=document.createElement('small')
    const pad=b.axis==null?input.padNames[b.button]:b.axis<2?'Left stick':'Right stick'
    const pointer=['Left click','Middle click','Right click'][b.mouse]
    other.textContent=[...b.keys.slice(1).map(keyName),pointer,pad].filter(Boolean).join(' · ')
    row.append(b.label,other,button)
    $('keys').append(row)
  }
}
function how(){
  announce('how',[ui.tips,config.controls?.look?'Drag to look around.':'','Escape or '+input.padNames[9]+' pauses the game.'].filter(Boolean).join(' '))
}
// Another controller is in use, and its buttons may have other names.
function padChanged(){
  if(!panel.open||$('bindings').hidden||capture)return
  const ref=document.activeElement?.dataset.ref
  keys();how()
  if(ref)[...$('keys').querySelectorAll('button')].find(b=>b.dataset.ref===ref)?.focus()
}
function showPanel(page){
  const pages={options:'Settings',bindings:'Controls',records:'Saves & replays'}
  for(const id of Object.keys(pages))$(id).hidden=page!==id
  announce('panelTitle',s(page,pages[page]))
  announce('panelStatus','')
  if(page==='bindings'){
    keys()
    how()
  }else if(page==='records')showSlots()
  panel.showModal()
  panel.scrollTop=0
}
function back(){
  if(capture){
    capture.dataset.capture='false'
    capture=null
    announce('captureHint','Change cancelled.')
  }else if(panel.open)panel.close()
  else if(operation)turnBack()
  else if(mode==='replay')menu()
  else if(mode==='paused')$('resume').click()
  else if(mode==='playing')pause()
}
function accept(){
  if(panel.open)return
  if(mode==='menu'&&resumeSlot()||mode==='paused')$('resume').click()
  else if(mode==='menu'||mode==='result')$('begin').click()
  else if(mode==='replay')toggleReplay()
}
function keyboard(e){
  if(capture){
    if(!(e.ctrlKey||e.metaKey||e.altKey))e.preventDefault()
    if(e.repeat)return true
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
    return true
  }
  if(e.ctrlKey||e.metaKey||e.altKey)return false
  if(e.code==='Escape'){
    e.preventDefault()
    if(!e.repeat)back()
    return true
  }
  if(panel.open)return true
  if(!gui(e.target)&&(e.code==='Enter'&&mode!=='playing'||e.code==='Space'&&mode==='replay')){
    e.preventDefault()
    if(!e.repeat)accept()
    return true
  }
  return false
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
  $('resume').onclick=()=>{
    if(mode==='paused'){gesture(true);enter()}
    else if(resumeSlot())start(resumeSlot())
  }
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
  $('scrub').oninput=e=>{replayPaused(true);seek(e.target.valueAsNumber)}
  document.addEventListener('visibilitychange',()=>{
    stamp=deadline=0;metrics.visibility++
    if(document.hidden){pause();progress?.flush();audio?.suspend()}
  })
  // A controller can start play before the browser permits Web Audio. The
  // first trusted interaction on the page can unlock it without a restart.
  for(const name of ['pointerdown','keydown'])document.addEventListener(name,e=>{
    if(e.isTrusted&&playing()&&prefs.sound&&audio?.ctx?.state!=='running')audio?.unlock()
  })
  window.addEventListener('blur',pause)
  window.addEventListener('pagehide',()=>{pause();progress?.flush()})
  watchViewport(resize)
}

function configure(data){
  game=data.game;hud=data.initial;sim=data.simulation
  progress=new Keeper(new Progress(game.id,build),document=>post('progress',{document}))
  progress.start()
  config=game.play||{}
  ui=config.ui||{}
  const cameras=data.landmarks?.filter(l=>l.components?.Camera)||[]
  const cam=(cameras.find(l=>l.id===ui.menuCamera)||cameras[0])?.components
  if(!ui.menuCamera&&data.initial.play?.camera)menuCamera=data.initial.play.camera
  else if(cam)menuCamera={eye:cam.Transform.translation,target:cam.Camera.target,fov:cam.Camera.fov}
  const saved=storage.read('arcade.keys.'+game.id)
  if(saved&&typeof saved==='object'&&!Array.isArray(saved))prefs.keys=saved
  readSlots()
  input=new PlayerInput(canvas,config.controls||{},prefs,{pause,notice,back,accept,key:keyboard,pad:padChanged})
  display=new Display(ui,prefs,input)
  audio=new Mixer(config.audio,prefs,build,(caption,ms)=>display.caption(caption,ms),data.audioModule)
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
  const w=Math.max(innerWidth,1),h=Math.max(innerHeight,1)
  const compact=reduced()
  const ratio=Math.min(devicePixelRatio,(compact?1280:16384)/Math.max(w,h),(compact?720:16384)/Math.min(w,h))
  width=Math.max(1,Math.round(w*ratio));height=Math.max(1,Math.round(h*ratio))
  scale=quality==='mobile'?.7:compact?.74:.84
  display?.resize(w,h,compact)
  fitTitle()
  cut=true;metrics.resizes++
}
function suspendGraphics(changing){
  if(recovery)return
  ready=false;frameJob=null
  if(!changing)metrics.recoveries++
  recovery={prior:mode,changing}
  phase('recovering')
  $('load').removeAttribute('value')
  cover('',game?.name,'',[],changing?'Updating graphics':'Restoring graphics')
}
function changeQuality(){
  suspendGraphics(true)
  quality=profile()
  resize()
  post('quality',{quality})
}
function recovered(){
  const prior=recovery?.prior
  ready=true;cut=true;recovery=null
  if(prior==='playing'||prior==='paused'){
    phase('playing');pause()
  }else if(prior==='replay'&&replay){
    phase('replay');replayPaused(true)
  }else if(prior==='result')result()
  else menu()
}

function changed(data){
  hud=data.hud
  if(data.all){cameraArm=undefined;audio?.jump(data.events||[],hud.tick,data.acoustics)}
  if(operation||replay?.seek||!inWorld())return
  display.update(hud.play)
  if(!data.all&&playing()){
    audio.update(hud.tick,data.listener?{...hud.play,camera:data.listener}:hud.play)
    audio.events(data.events||[],hud.tick,data.acoustics)
    input?.haptics.events(data.events,hud.tick,{live:mode==='playing'&&!document.hidden})
  }
  if(mode==='playing'&&hud.outcome)result()
  else if(mode==='playing'&&hud.tick-lastAuto>=1800){
    lastAuto=hud.tick
    post('save',{id:'auto'})
  }
}
function receivedFrame(data){
  const job=frameJob
  if(!job||job.sequence!==data.sequence)return
  frameJob=null
  metrics.frames++
  metrics.workerMs=data.worker
  metrics.memory=data.memory
  if(job.run!==run||operation||replay?.seek)return
  cameraArm=data.cameraArm
  if(job.input&&job.elapsed>0&&mode==='playing'&&data.tick>job.tick){
    if(job.neutral)neutral=false
    else input.commit()
    const previous=metrics.input.at(-1)
    if(job.changed||previous&&Object.keys(previous.values).length){
      if(!metrics.firstAcknowledged)metrics.firstAcknowledged=now()
      const receipt=hud.receipt?.tick===job.tick+1?hud.receipt:null
      if(receipt?.accepted&&!metrics.firstAccepted)metrics.firstAccepted=now()
      if(!previous||previous.run!==run||JSON.stringify(previous.values)!==JSON.stringify(job.input)){
        bounded(metrics.input,{run,tick:job.tick+1,values:job.input,device:job.device,accepted:receipt?.accepted})
      }
    }
  }
  tick=data.tick
  if(mode==='loading'){
    metrics.firstFrame=now()
    menu()
  }
  if(inWorld()){
    display.draw(data.matrix)
    replayTime()
  }
}
function receive({data:d}){
  if(mode==='failure'&&d.type!=='snapshot')return
  switch(d.type){
    case 'load':
      $('load').value=d.amount
      announce('progress',d.slow?d.caption:d.amount<.4?'Loading assets':d.amount<.6?'Preparing the simulation':'Preparing lighting')
      break
    case 'world':configure(d);break
    case 'ready':
      ready=true;metrics.ready=now();metrics.load=d.metrics
      $('load').value=.92;announce('progress','Drawing the first frame');break
    case 'frame':receivedFrame(d);break
    case 'state':changed(d);break
    case 'progress':progress.take(d.write);break
    case 'opening':
      $('load').value=d.tick/d.ticks
      if(operation&&$('turnBack').hidden){$('actions').hidden=$('turnBack').hidden=false;shown=now();$('turnBack').focus()}
      break
    case 'restored':progress.start(true,(operation??left)?.item?.slot==='imported') // And on as after a reset.
    case 'reset':progress.begun();opened(d.id);break
    case 'snapshot':store(d);break
    case 'seeked':seeked(d);break
    case 'invalid':{
      if(!operation&&left?.id===d.id)break
      progress.failed()
      const other=operation?.item&&String(d.reason).includes('other_version')
      if(other)refuse(operation.item)
      else if(operation?.item)operation.item.invalid=true
      if(other)foreignTold=true
      const from=operation
      operation=null
      comeBack(from??{})
      notice(other?'This save is from another version of the game and does not fit this one. It stays stored.':'This recording could not be restored. '+d.reason,other?8000:4400);break
    }
    case 'statistics':metrics.graphics={frame:d.frame,internal:d.internal,bytes:d.bytes,gi:d.gi,profile:d.profile};break
    case 'recovering':suspendGraphics(false);break
    case 'recovered':recovered();break
    case 'skip':frameJob=null;metrics.skips++;break
    case 'level':bounded(metrics.levels,d,48);break
    case 'notice':notice(d.text);break
    case 'rejected':notice(d.reason);break
    case 'error':fail(d.reason);break
  }
}
function menuShot(seconds){
  if(!menuCamera)return undefined
  const {eye,target,fov}=menuCamera
  const drift=prefs.motion?0:Math.min(10,Math.max(0,Number(ui.drift)||0))
  const offset=Math.sin(seconds*.21)*drift
  const lens=innerHeight>innerWidth?Math.min(105,fov*(ui.portraitFovScale||1.25)):fov
  return {eye:[eye[0]+offset,eye[1],eye[2]],target,fov:lens}
}
function frame(t){
  if(mode==='failure')return
  requestAnimationFrame(frame)
  if(document.hidden)return
  input?.poll()
  if(!ready||frameJob||operation||replay?.seek)return
  const active=playing()
  const fps=active?(reduced()?30:60):titleScreen()?30:12
  if(deadline&&t<deadline-.65)return
  // Align requests to the display interval without slowing 60 Hz simulation
  // on a non-multiple refresh rate. At most one frame is in flight.
  const interval=1000/fps
  deadline=!deadline||t-deadline>interval?t+interval:deadline+interval
  const delta=stamp?t-stamp:0
  stamp=t
  if(active&&delta>0)bounded(metrics.intervals,delta,180)
  const elapsed=active?Math.min(.2,delta*.001,replay?(replay.end-tick)/60:1):0
  const args={sequence:++sequence,width,height,scale,elapsed,speed:active?1:0,cut,rebuild:cut,
    menu:titleScreen(),time:t*.001,reducedMotion:prefs.motion,fovScale:prefs.fovScale}
  const job={sequence,run,tick,elapsed}
  if(args.menu&&menuCamera)args.camera=menuShot(args.time)
  if(mode==='playing'){
    job.neutral=neutral
    args.input=job.input=neutral?{}:input.sample(elapsed)
    job.device=input.device
    job.changed=Object.keys(args.input).length>0
    if(job.changed&&!metrics.firstInput)metrics.firstInput=now()
  }
  if(active)audio.update(tick,cameraArm?.resolved?{...hud.play,camera:cameraArm.resolved}:hud.play)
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
  post('init',{canvas:surface,build,width,height,quality,scale,renderer:outputOptions()},[surface])
  requestAnimationFrame(frame)
}catch(e){fail(e)}
