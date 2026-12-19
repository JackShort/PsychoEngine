import {CameraRig} from './camera.mjs'
import {shield,icon,hydrateIcons,stamp} from './marks.mjs'
import {Sound} from './sound.mjs'
import {Controls} from './controls.mjs'
import {Overlay} from './overlay.mjs'
import {Panels} from './panels.mjs'

const $ = id => document.getElementById(id)
const build = document.querySelector('meta[name=build]').content
const query = new URLSearchParams(location.search)
const local = {
  get(key,fallback=null) { try{return JSON.parse(localStorage.getItem(key)??'null')??fallback} catch{return fallback} },
  set(key,value) { try{localStorage.setItem(key,JSON.stringify(value));return true}catch{return false} }
}
const preferences = {
  sound:false,volume:.76,music:.47,fx:.8,captions:true,motion:matchMedia('(prefers-reduced-motion:reduce)').matches,
  scale:'auto',profile:'auto',frameLimit:'auto',fov:49,sensitivity:1,marks:true,keys:{},deadzone:.2,
  ...local.get('banner-preferences',{})
}
const time = t => Math.floor(t/3600)+':'+String(Math.floor(t/60)%60).padStart(2,'0')
// A phone: Android reports userAgentData.mobile. iOS has no such field, so a
// small screen whose primary pointer is coarse and cannot hover counts too.
// Tablets, touch laptops and desktops keep the earlier automatic choice.
const phone=()=>navigator.userAgentData?.mobile===true||matchMedia('(pointer:coarse) and (hover:none)').matches&&Math.min(screen.width,screen.height)<600
const automatic=()=>phone()?'mobile':navigator.hardwareConcurrency<=4||innerWidth<748?'compact':'standard'
// Mobile shares Compact's content, frame rate and display size, renders
// fewer internal pixels and leaves out the lens passes.
const reduced=quality=>quality==='compact'||quality==='mobile'
const scaleFor=quality=>quality==='mobile'?.8:quality==='compact'?.85:.90
const profile = preferences.profile==='auto' ? automatic():preferences.profile
const canvas=$('valley')
const modal=$('modal')
const world={
  mode:'loading',hud:null,positions:null,seat:0,choice:0,watchSide:0,speed:1,paused:false,selected:[],queued:false,
  sequences:0,latest:0,build,quality:profile,settings:preferences,scale:scaleFor(profile),
  recovering:false,suspended:false,events:[],seen:new Set(),pending:new Set(),game:null,tip:'',identify:null,
  camera:new CameraRig(),sound:new Sound(preferences),history:[],records:{},recording:null,review:null,resultsShown:false,
  get human(){return this.hud&&this.hud.seat!==255&&this.mode==='game'},
  get playing(){return this.mode==='game'||this.mode==='replay'},
  get canMove(){return this.playing&&!modal.open&&!this.suspended&&!this.recovering},
  get rate(){return this.canMove&&!this.paused&&!this.hud?.outcome?this.speed:0},
  get squad(){return this.hud?.seat===255?this.watchSide:this.hud?.seat},
  get prefix(){return 'four-banners.'+this.game?.id+'.'},
}
let worker,ready=false,activeFrame=false,frameId=0,lastSubmitted=0,lastUi=0,first=false,slow=0,fast=0
let menuTime=0,toastTimer,modeTimer,rebuild=false,lastCheckpoint=0,opening=true,waitingForOrder=0
let resetSequence=0
// Prefer whole display intervals. On a high-refresh display use extra frames
// only while the GPU also has room to present them. Tick rate stays at 60 Hz.
let displayMs=16.67, gpuMs=null, highRefresh=false
function observeGraphics(samples){
   if(!samples?.length)return
   const ms=[]
   for(let i=1;i<samples.length;i+=12)if(samples[i]>0&&samples[i]<1000)ms.push(samples[i])
   if(ms.length<12)return
   ms.sort((a,b)=>a-b)
   const recent=ms[Math.floor(ms.length*.8)]
   gpuMs=gpuMs==null?recent:.65*gpuMs+.35*recent
}
function cadence(active){
   if(!active)return 30
   const compact=reduced(world.quality)
   if(preferences.frameLimit!=='auto')return [30,60,90,120].includes(Number(preferences.frameLimit))?Number(preferences.frameLimit):60
   const budget=compact?24:Math.max(7.3,displayMs)
   if(displayMs>11.7||gpuMs==null||gpuMs>budget*1.05)highRefresh=false
   else if(displayMs<11&&gpuMs<budget*.87)highRefresh=true
   if(highRefresh)return compact?40:120
   return compact?30:60
}
const pendingSaves = new Map()
const fresh = () => 'p'+(Date.now()).toString(36)+'-'+(++world.sequences)
function post(op,values={},transfer=[]) { worker?.postMessage({op,...values},transfer) }
function toast(text,ms=2350) {
   if(!text)return
   $('toast').textContent=text
   $('toast').hidden=false
   clearTimeout(toastTimer)
   toastTimer=setTimeout(()=>$('toast').hidden=true,ms)
}
function tip(text,ms=4400) {
  $('tip').textContent=text||''
  $('tip').hidden=!text
  clearTimeout(modeTimer)
  if(ms&&text)modeTimer=setTimeout(()=>$('tip').hidden=true,ms)
}
function fail(reason) {
   if(world.mode==='failure')return
   const unsupported=/webgpu|adapter|gpu device|offscreen|secure context/i.test(reason)
   ready=false;world.mode='failure';activeFrame=false
   if(modal.open)modal.close()
   for(const id of ['loading','utility','title','hud'])$(id).hidden=true
   $('failure-title').textContent=unsupported?'WebGPU required':'Unable to continue'
   $('failure-message').textContent=unsupported?'Open this game in a browser with WebGPU and hardware acceleration enabled. Use a secure address or localhost.':String(reason).slice(0,500)
   $('failure').hidden=false
   $('recover-save').hidden=!world.records.recovery
   document.body.dataset.phase='failure'
}
function resize(){
  const w=innerWidth,h=innerHeight
  world.camera.resize(w,h)
  const max=world.quality==='standard'?2048:1366
  const ratio=Math.min(devicePixelRatio,max/w,1280/h)
  world.width=Math.round(w*ratio);world.height=Math.round(h*ratio)
  overlay.resize(w,h)
  world.camera.cut=true
}
function prefs(){
  local.set('banner-preferences',preferences)
  world.camera.reduced=preferences.motion
  world.camera.fov=preferences.fov
  world.camera.sensitivity=preferences.sensitivity
  if(preferences.scale!=='auto')world.scale=Number(preferences.scale)
  world.sound.settings(preferences)
  stamp($('audio'),preferences.sound?'sound':'muted')
  $('audio').title=preferences.sound?'Mute sound':'Enable sound'
  $('audio').setAttribute('aria-label',$('audio').title)
}
function setQuality(profile){
  preferences.profile=profile
  const next=profile==='auto'?automatic():profile
  if(next!==world.quality){
    world.quality=next;world.recovering=true
    world.scale=scaleFor(next)
    toast('Changing graphics quality…',6500)
    resize()
    post('quality',{quality:next})
  }
  prefs()
}
function enabled(){
   const first=world.game.armies[world.choice]
   $('command').querySelector('span').textContent='Lead '+first.name
   for(const [i,el] of [...$('armies').children].entries())el.setAttribute('aria-pressed',i===world.choice)
   const item=world.records.autosave||world.records.manual||world.records.last
   $('continue').hidden=!item
   if(item)$('continue').querySelector('span').textContent=(item.hud.outcome?'View last battle':'Resume battle')+' · '+time(item.hud.tick)
}
function choose(i){
   if(i<0||i>=world.game.armies.length)return
   world.choice=i;world.camera.cut=true
   enabled();world.sound.ui('pick')
}
function menu(){
  if(modal.open)modal.close()
  if(world.playing){
     if(world.mode==='game'&&!world.hud.outcome&&world.hud.tick>0)save('autosave')
     post('reset',{seed:world.game.seed,seat:255,id:++resetSequence})
  }
  world.mode='menu';world.selected=[];world.paused=false;world.review=null;world.queued=false
  world.camera.cut=true
  world.sound.scene('menu')
  $('title').hidden=false;$('hud').hidden=true;$('utility').hidden=false
  $('toast').hidden=true
  $('captions').replaceChildren()
  document.body.dataset.phase='menu'
  enabled()
  overlay.clear()
}
function start(seat=world.choice,seed=world.game.seed) {
   world.speed=1;world.review=null;world.history=[];world.selected=[];world.seen.clear()
   world.pending.clear();world.queued=false;world.resultsShown=false;world.watchSide=world.choice
   world.suspended=true;world.paused=seat!==255;world.mode='game';world.latest=0
   world.received=null;world.events=[];world.hud={...world.initial,seat,seed}
   world.camera.overview(seat===255?world.choice:seat,seed,true)
   world.sound.ui('start')
   post('reset',{seed,seat,id:++resetSequence})
   lastCheckpoint=0
   enterPlay()
   if(seat===255)tip('All armies are under local command. Select a banner to follow it.',5400)
   else{
      const ids=owned()
      world.selected=ids.slice(0,1)
      tip('Choose a formation, then a destination. Press Play to begin.',0)
   }
}
function enterPlay(){
  if(modal.open)modal.close()
  $('loading').hidden=true;$('title').hidden=true;$('hud').hidden=false;$('utility').hidden=true
  $('captions').replaceChildren()
  document.body.dataset.phase='game'
  world.camera.cut=true
  world.sound.scene(world.mode)
  world.sound.rebase()
  controls.clear()
  overlay.reset()
  overlay.sync()
  canvas.focus({preventScroll:true})
  lastSubmitted=0
}
function owned(side=world.squad) {
  const ids=[]
  for(const [i,g] of world.hud.groups.entries())if(g.t===side&&g.n>0)ids.push(i)
  return ids
}
function pause(value=!world.paused) {
   if(world.hud?.outcome||world.suspended)return
   world.paused=value
   if(!value)tip('')
   world.sound.ui('pick')
   world.sound.rebase()
   overlay.sync()
}
function select(ids,append=false,focus=false){
   if(!world.playing)return
   let picked=[...new Set(ids)].filter(i=>world.hud.groups[i]?.n>0)
   if(picked.length){
     const first=world.hud.groups[picked[0]]
     if(world.human&&first.t!==world.hud.seat){
        if(world.selected.length)return order('engage',{target:picked[0]})
        toast(world.game.armies[first.t].name+' formation · choose your own banner')
        return
     }
     if(!world.human){world.watchSide=first.t;append=false}
     picked=picked.filter(i=>world.hud.groups[i].t===first.t)
   }
   if(append){
      const out=new Set(world.selected)
      for(const id of picked)if(out.has(id))out.delete(id);else out.add(id)
      world.selected=[...out]
   }else world.selected=picked
   if(world.camera.follow>=0&&!world.selected.includes(world.camera.follow))world.camera.follow=-1
   world.sound.ui('pick')
   if(focus&&picked.length)world.camera.focus(picked[0],world.hud)
   overlay.sync()
}
function order(action,params={}){
   if(!world.human||world.hud.outcome)return
   if(action==='all'){select(owned());return}
   if(action==='queue'){world.queued=!world.queued;overlay.sync();return}
   let ids=world.selected.filter(i=>world.hud.groups[i].n>0)
   if(!ids.length){toast('Select a formation first'); return}
   const id=fresh()
   const append=action!=='hold'&&(params.append||world.queued)
   const c={id,seat:world.hud.seat,groups:ids,action,...params,append}
   const already=world.pending.size
   const offset=world.paused?++waitingForOrder:0
   if(offset>0)c.tick=world.hud.tick+offset
   world.pending.add(id)
   post('order',{command:c,id})
   if(params.point)overlay.mark(params.point[0]/100,params.point[1]/100)
   if(world.paused){
      tip((append?'Queued':'Planned')+' · '+(already+1)+' '+(already?'orders':'order')+' · Press Play to begin',0)
   }
   world.sound.ui('order')
}
function take(seat){
   if(world.mode==='replay')return fork(seat)
   const id=fresh()
   const c={id,action:'take_seat',seat,groups:[]}
   world.selected=[]
   world.pending.add(id)
   post('order',{command:c,id})
   if(seat!==255)world.watchSide=seat
   if(modal.open)modal.close()
   pause(false)
   tip(seat===255?'Watching the commanders':'You now lead '+world.game.armies[seat].name)
}
function follow(){
   const id=world.selected[0]??owned()[0]
   if(id===undefined)return
   if(!world.selected.length)select([id])
   world.camera.focus(id,world.hud,true)
   overlay.sync()
}
function home(){
   world.camera.overview(world.squad,world.hud.seed)
   overlay.sync()
}
function seek(tick,show=true){
   if(!world.playing)return
   if(modal.open)modal.close()
   world.paused=true;world.resultsShown=false;world.suspended=true
   world.mode='replay';world.selected=[]
   post('seek',{tick:Math.round(tick),id:fresh()})
   world.sound.rebase()
   $('captions').replaceChildren()
   if(show)tip('Replay · choose a moment to take command',3300)
   lastSubmitted=0
}
function fork(seat=world.watchSide){
   if(!world.review){toast('This replay is still loading');return}
   if(world.hud.outcome){toast('Choose a moment before the battle ended');return}
   world.mode='game'
   world.selected=[];world.resultsShown=false
   world.history.push(world.review)
   world.records.original=world.review
   local.set(world.prefix+'original',world.review)
   world.review=null
   take(seat)
}
function replay(item,tick=0){
   if(!item)return
   world.review=item;world.mode='replay';world.suspended=true;world.paused=false;world.resultsShown=false;world.speed=1
   world.selected=[];world.watchSide=item.hud.seat===255?world.choice:item.hud.seat
   world.camera.overview(world.watchSide,item.hud.seed,true)
   world.playFrom={tick}
   world.pending.clear()
   post('restore',{record:item.record,id:fresh()})
   enterPlay()
}
function save(slot='manual',callback){
   const id=fresh()
   pendingSaves.set(id,{slot,callback})
   post('save',{id})
}
function restore(item){
   if(!item)return
   if(item.hud.outcome)return replay(item)
   world.mode='game';world.playFrom=null;world.review=null;world.selected=[];world.resultsShown=false;world.paused=true
   world.pending.clear();world.speed=1;world.suspended=true;world.received=null
   world.watchSide=item.hud.seat===255?world.choice:item.hud.seat
   world.camera.overview(world.watchSide,item.hud.seed,true)
   post('restore',{record:item.record,id:fresh()})
   enterPlay();tip('Battle restored · paused')
}
function storeRecord({id,record,hud}){
   const job=pendingSaves.get(id)||{slot:id}
   pendingSaves.delete(id)
   const item={record,hud,date:Date.now(),build}
   if(job.slot){
     world.records[job.slot]=item
     const stored=local.set(world.prefix+job.slot,item)
     if(!stored&&!world.storageNotice){
        world.storageNotice=true;toast('Browser storage unavailable. Download your save before leaving.',6500)
     }else if(job.slot==='manual'){toast(stored?'Battle saved':'Save kept in this tab')}
     if(job.slot==='last'){
       world.records.autosave=null;local.set(world.prefix+'autosave',null)
     }
     if(job.slot==='recovery')$('recover-save').hidden=false
     if(world.mode==='menu')enabled()
   }
   job.callback?.(item)
}
function download(item) {
   if(!item)return
   const url=URL.createObjectURL(new Blob([item.record],{type:'application/json'}))
   const a=document.createElement('a');a.href=url;a.download=world.game.id+'-'+item.hud.seed+'-'+item.hud.tick+'.json'
   a.click();setTimeout(()=>URL.revokeObjectURL(url),1000)
}
function loadReplay(file){
   if(!file)return
   if(file.size>2560000)return toast('Recording too large')
   file.text().then(record=>{
      const {simulation,seed,ticks,seat}=JSON.parse(record)
      if(world.simulation!==simulation)throw Error('Saved for another version of this battle.')
      replay({record,hud:{seed,tick:ticks,seat},date:Date.now(),build})
   }).catch(e=>toast('Cannot open replay · '+e.message))
}
function receiveState(data){
   const previous=world.hud
   world.hud=data.hud;world.positions=data.positions
   if(data.all){
      world.events=data.events
      waitingForOrder=0
      world.pending.clear()
   }else{
      world.events.push(...data.events)
      if(world.playing)overlay.events(data.events)
      if(world.playing)world.sound.events(data.events,world)
   }
   if(!world.playing)return
   if(!world.paused)waitingForOrder=0
   for(const r of data.receipts){
      if(!world.pending.delete(r.id))continue
      if(!r.accepted)overlay.reject(r.reason)
      else if(r.groups?.length)overlay.accept(r)
   }
   world.selected=world.selected.filter(i=>world.hud.groups[i]?.n&&(!world.human||world.hud.groups[i].t===world.squad))
   if(world.mode==='game'&&previous?.seat!==world.hud.seat&&world.human)world.selected=owned().slice(0,1)
   if(!world.suspended&&world.mode==='game'&&!data.hud.outcome&&data.hud.tick>=lastCheckpoint+900){
      lastCheckpoint=data.hud.tick
      save('autosave')
   }
   overlay.sync()
   if(world.hud.outcome&&!world.resultsShown&&!world.suspended){
      world.resultsShown=true
      if(world.mode==='game'){
          save('last',item=>{if(world.playing&&world.hud.outcome)panels.outcome(item)})
      }else{panels.outcome(world.review)}
   }
}
function initWorld(data){
    world.game=data.game;world.groups=data.groups;world.initial=data.initial;world.hud=data.initial
    world.simulation=data.simulation
    world.camera.setup(data)
    overlay.setup(data)
    world.choice=Math.max(0,data.game.armies.findIndex(a=>a.id===query.get('banner')))
    $('armies').replaceChildren()
    for(const [i,army] of data.game.armies.entries()){
       const b=document.createElement('button')
       b.className='banner-choice';b.dataset.index=i
       b.innerHTML=shield(army,60)
       const span=document.createElement('span')
       span.textContent=army.name;b.append(span)
       b.onclick=()=>choose(i)
       $('armies').append(b)
    }
    if(data.game.name!=='Four Banners'){
       $('wordmark').textContent=data.game.name
       $('wordmark').classList.add('alt')
    }
    for(const slot of ['manual','autosave','last','original','recovery']){
        const save=local.get(world.prefix+slot)
        try{if(save?.record&&JSON.parse(save.record).simulation===data.simulation)world.records[slot]=save}catch{}
    }
    enabled()
}
let timings=[],frameSent=0,frameInterval=0,frameStamp=0
function sample(name,detail){
   performance.clearMarks(name)
   performance.mark(name,{detail})
}
function firstImage() {
  first=true
  $('loading').hidden=true
  menu()
  performance.mark('first-playable')
  if(query.get('mode')==='watch')start(255)
  else if(query.get('mode')==='play')start(world.choice)
}
function message({data}){
  switch(data.type){
    case 'load':$('load-progress').value=data.amount;$('load-text').textContent=data.caption;break
    case 'world':initWorld(data);break
    case 'ready':
      ready=true;world.mode='opening'
      world.metrics=data.metrics
      sample('game-load',data)
      $('load-progress').value=.95
      break
    case 'statistics':
      observeGraphics(data.gpu)
      sample('game-passes',data)
      break
    case 'frame':{
      const arriving=performance.now()
      if(data.sequence!==frameId)return
      activeFrame=false;world.camera.matrix=data.matrix
      world.latest=data.tick
      world.memory=data.memory
      if(!first)firstImage()
      if(world.playing)overlay.draw()
      timings.push([data.sequence,frameStamp,data.tick,frameInterval,data.simulation,data.encode,data.stream,
        ...data.breakdown,data.worker,arriving-frameSent,performance.now()-arriving,world.memory,world.scale,world.rate])
      if(timings.length===32){sample('game-frames',timings);timings=[]}
      break
    }
    case 'skip':activeFrame=false;break
    case 'state':receiveState(data);break
    case 'snapshot':storeRecord(data);break
    case 'reset':
      if(data.id!==resetSequence)return
      world.suspended=false
      waitingForOrder=0
      lastSubmitted=0
      rebuild=true
      break
    case 'restored':
      rebuild=true
      lastCheckpoint=data.tick||world.hud.tick
      if(world.playFrom){
        const t=world.playFrom.tick;world.playFrom=null
        post('seek',{id:'watch',tick:t})
      }else{world.suspended=false}
      break
    case 'seeked':
      world.suspended=false
      rebuild=true
      if(data.id==='watch')world.paused=false
      world.camera.cut=true;overlay.sync()
      lastSubmitted=0
      break
    case 'notice':toast(data.text);break
    case 'requested':performance.mark('order-enqueued');break
    case 'invalid':world.suspended=false;menu();toast('Incompatible save · '+data.reason,5200);break
    case 'rejected':world.pending.delete(data.id);overlay.reject(data.reason);break
    case 'recovering':world.recovering=true;toast('Restoring graphics…',10000);break
    case 'recovered':
      activeFrame=false;world.camera.cut=true;world.recovering=false;rebuild=true
      lastSubmitted=0;toast('Graphics ready');break
    case 'error':fail(data.reason);break
  }
}
function frame(now) {
  requestAnimationFrame(frame)
  if(document.hidden||!ready||world.recovering||world.mode==='failure')return
  const span=now-lastUi
  if(span>4&&span<28)displayMs=displayMs*.94+span*.06
  const dt=Math.min(.1,span*.001||.016)
  lastUi=now
  controls.update(dt)
  if(activeFrame)return
  const delta=lastSubmitted?(now-lastSubmitted)*.001:0
  const menuView=!world.playing
  const targetFps=cadence(!menuView&&!modal.open&&!world.paused)
  const stride=Math.max(1,Math.round(1000/targetFps/displayMs))
  if(delta>0&&delta*1000<(stride-.48)*displayMs)return
  if(menuView&&!preferences.motion)menuTime+=Math.min(.1,delta)
  if(!menuView&&world.rate&&delta>0){
     if(preferences.scale==='auto'){
        const goal=Math.min(targetFps,reduced(world.quality)?30:60)
        slow=delta>1.45/goal||gpuMs>864/goal?slow+1:Math.max(0,slow-1)
        fast=delta<1.14/goal&&gpuMs!=null&&gpuMs<493/goal?fast+1:0
        if(slow>16&&world.scale>.59){world.scale=Math.max(.58,world.scale-.093);slow=0}
        const ceiling=1
        if(fast>210&&world.scale<ceiling-.001){world.scale=Math.min(ceiling,world.scale+.05);fast=0}
     }
     world.sound.tick(world,now)
  }
  const camera=world.camera.update(delta||.016,world,world.choice,menuTime,menuView)
  if(preferences.motion&&menuView)camera.wind=.36
  lastSubmitted=now
  frameStamp=now;frameSent=performance.now();frameInterval=delta*1000
  activeFrame=true
  post('frame',{sequence:++frameId,camera,speed:world.rate,elapsed:Math.min(.24,delta),
     selected:world.selected,menu:menuView,time:menuTime,cut:world.camera.cut,rebuild,
     width:world.width,height:world.height,scale:world.scale})
  world.camera.cut=false
  rebuild=false
}
const api={world,$,post,tip,toast,prefs,setQuality,menu,start,pause,select,order,take,follow,home,seek,fork,replay,save,restore,download,owned,choose,time,modal}
const overlay=new Overlay(api)
const panels=new Panels(api)
const controls=new Controls({...api,overlay,panels})
function boot(){
  hydrateIcons()
  prefs()
  $('retry').onclick=()=>location.reload()
  $('recover-save').onclick=()=>download(world.records.recovery)
  $('audio').onclick=()=>{preferences.sound=!preferences.sound;prefs();world.sound.unlock();world.sound.ui('pick')}
  $('expand').onclick=async()=>{
    try{
      if(document.fullscreenElement)await document.exitFullscreen()
      else await $('player').requestFullscreen()
    }catch{toast('Full screen is unavailable in this browser')}
  }
  $('expand').hidden=!document.fullscreenEnabled
  $('settings').onclick=()=>panels.settings()
  $('guide').onclick=$('help').onclick=()=>panels.guide()
  $('saves').onclick=()=>panels.saves()
  $('command').onclick=()=>start()
  $('observe').onclick=()=>start(255)
  $('continue').onclick=()=>restore(world.records.autosave||world.records.manual||world.records.last)
  $('menu').onclick=()=>panels.battle()
  $('pause').onclick=()=>pause()
  $('speed').onclick=()=>{
     world.speed=world.speed===.5?1:world.speed===1?2:.5
     if(world.paused)pause(false)
     overlay.sync()
  }
  $('take-seat').onclick=()=>panels.seats()
  $('focus').onclick=follow
  $('overhead').onclick=home
  $('nearer').onclick=()=>world.camera.zoom(-320)
  $('farther').onclick=()=>world.camera.zoom(320)
  $('fork').onclick=()=>panels.seats()
  $('leave-replay').onclick=menu
  $('open-record').onchange=e=>{loadReplay(e.target.files?.[0]);e.target.value=''}
  $('scrub').oninput=e=>{world.paused=true;$('scrub-time').value=time(Number(e.target.value))}
  $('scrub').onchange=e=>seek(Number(e.target.value),false)
  for(const b of $('tools').children)b.onclick=()=>order(b.dataset.action)
  addEventListener('pointerdown',()=>world.sound.unlock(),{capture:true})
  addEventListener('keydown',()=>world.sound.unlock(),{capture:true})
  addEventListener('resize',resize)
  const suspend=()=>{
    controls.clear()
    if(world.playing&&!world.hud?.outcome){
      if(world.mode==='game'&&world.hud?.tick>0)save('autosave')
      world.paused=true;overlay.sync()
    }
    world.sound.suspend()
    lastSubmitted=0
  }
  document.addEventListener('visibilitychange',()=>{
    if(document.hidden)suspend()
    else{world.camera.cut=true;activeFrame=false;lastSubmitted=0}
  })
  addEventListener('blur',suspend)
  addEventListener('pagehide',suspend)
  if(!window.isSecureContext||!navigator.gpu||!canvas.transferControlToOffscreen)return fail('WebGPU or OffscreenCanvas unavailable')
  resize()
  canvas.width=world.width;canvas.height=world.height
  const offscreen=canvas.transferControlToOffscreen()
  worker=new Worker(new URL('runtime.mjs',import.meta.url),{type:'module',name:'Battle'})
  worker.onmessage=message
  worker.onerror=e=>fail(e.message||'The game worker failed to start. Reload and try again.')
  post('init',{canvas:offscreen,width:world.width,height:world.height,scale:world.scale,quality:world.quality,build},[offscreen])
  requestAnimationFrame(frame)
}
try{boot()}catch(e){fail(e.message)}
