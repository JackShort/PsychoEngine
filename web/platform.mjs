// Browser adapters only. The portable engine tree owns focus, hit testing,
// layout, typography, animation, semantic actions and all visible game UI.
import {PadHub,Haptics,ActionQueue,PlayCursor,XrInput,afterRules,playerBindings,keyFlags,pointerFlags,wheelDelta,lookUnderMouse} from './input.mjs'
import {Mixer,audioConfig} from './audio.mjs'
import {Saves,States,Loading,told} from './storage.mjs'
import {Progress,Keeper} from './progress.mjs'
import {connectDisplay,deviceProfile,Resolution,Cadence,GraphicsSettings,GRAPHICS_OPTIONS,QUALITY_MODES,shadowCacheBudget,sceneSize,displayPreferences,startupPreferences,ANTI_ALIASING_MODES} from './resolution.mjs'
import {phone,webgpuIssue,ShownCanvas,failureText,watchViewport,outputOptions,simulationThreads,storeOutput,watchRange} from './support.mjs'
import {Stereo,support as headsetSupport,anchorDiegetic,buildXrHandsPreview} from './xr.mjs'
const byId=s=>document.getElementById(s)
const surface=byId('world'),shown=new ShownCanvas(surface),startup=byId('startup'),mirror=byId('semantics')
const sign=startup.firstElementChild,loadingText=sign.textContent
// The line of the opening screen goes on slowly towards the next stage, for
// no stage tells how far it is.
const stages=[.12,.48,.66,.9,1]
let loaded=0
function arrived(amount){
  if(amount<=loaded)return
  loaded=amount
  const next=stages.find(s=>s>amount)??1
  startup.style.setProperty('--pace',amount<1?'7s':'.3s')
  startup.style.setProperty('--done',amount+(next-amount)*.8)
}
lookUnderMouse(globalThis,mirror.parentElement)
const entry=document.querySelector('textarea'),{content:build,dataset:{world}}=document.querySelector('meta[name=build]')
const prefs={sound:true,volume:.76,ambient:.78,music:.55,effects:.94,ui:.7,dialogue:1,captions:true}
function preference(key){
  try{return localStorage.getItem(key)}catch{return null}
}
const shadowKey='game.renderer.shadowCacheMiB'
const graphicsKey='game.renderer.graphics'
// What the game opens with where its player has chosen nothing. A phone keeps the choice for its own kind.
const authored=phone()?{}:JSON.parse(document.querySelector('meta[name=display]')?.content||'{}')
const savedResolution=preference('game.renderer.resolution')??authored.resolution??null
// Keep one raw snapshot for the worker and the page. A resize while the
// worker starts changes the viewport, never the profile it connected with.
const displayInputs={
  w:Math.max(64,innerWidth),h:Math.max(48,innerHeight),dpr:devicePixelRatio,
  mobile:phone(),cores:navigator.hardwareConcurrency,
  preferences:{
    quality:preference('game.renderer.profile')??authored.quality??null,
    resolution:savedResolution==='auto'?'auto':Number(savedResolution),
    outputResolution:preference('game.renderer.outputResolution')??authored.outputResolution??null,
    antiAliasing:preference('game.renderer.antiAliasing')??authored.antiAliasing??null,
    frameLimit:Number(preference('game.renderer.cadence')??authored.frameLimit),
    shadowCacheMiB:preference(shadowKey)??authored.shadowCacheMiB??null,
    graphics:preference(graphicsKey)??JSON.stringify(authored),
  }
}
const resolveProfile=choice=>deviceProfile(choice,phone(),innerWidth,navigator.hardwareConcurrency)
const resolution=new Resolution()
const cadence=new Cadence()
const graphicsSettings=GraphicsSettings.fromStored(displayInputs.preferences.graphics)
let qualityChoice,profile,outputResolution,antiAliasing,shadowLimit
let renderFeatures={},reportDisplay=false
function restoreDisplay(config){
  const saved=startupPreferences(displayInputs,config)
  qualityChoice=saved.quality
  outputResolution=saved.outputResolution
  antiAliasing=saved.antiAliasing
  shadowLimit=saved.shadowCacheMiB??'auto'
  profile=deviceProfile(qualityChoice,displayInputs.mobile,displayInputs.w,displayInputs.cores)
  resolution.retarget(profile,0,0,saved.resolution)
  cadence.retarget(profile,0,saved.frameLimit)
  traced=graphicsSettings.traces()
}
// The renderer builds the scene that reflections are traced in when it opens, and only if they are wanted. When the
// player asks for them later it opens anew. Nothing waits for the scene to go: the next renderer is without it.
let traced=true
function followTraces(){
  if(traced||resolution.low||!graphicsSettings.traces())return false
  traced=busy=true
  send('output',{output:{traces:true}})
  return true
}
export function setShadowCacheBudget(value,persist=true){
  const next=shadowCacheBudget(value)
  if(next===undefined)return false
  shadowLimit=next
  if(persist)try{localStorage.setItem(shadowKey,String(next))}catch{}
  return true
}
const currentFrame=()=>presented.at(-1)?.frame??0
let outputChoice=outputOptions().output
function resetPresentation(frame=currentFrame()){resolution.reset(frame);cadence.reset(frame)}
let worker,game,hud,ready=false,busy=false,tick=0,sequence=0,frame,phase='menu',camera,menuCamera,view
let cameraArm
let presentation={},controls={},cameras={},baseCamera,previousMode='playing',replayUntil=0,fixedReplay=false,saveView={hasSave:false}
const loads=new Loading()
let saves,states,progress,otherSaves=[],persistence={mode:"none"},recoveries=[],recovering=false
let audio,axes=[],previous=0,lastTickTimeMs=null,cut=true,caption='',captionUntil=0
let speed=1,nextId=1
let settings={locale:'',theme:'',scale:1,textScale:1,variables:{},reducedMotion:matchMedia('(prefers-reduced-motion:reduce)').matches,
  contrast:matchMedia('(prefers-contrast:more)').matches}
let feedback={},semantics=[],presented=[],intervals=[],lastError,events=[],latestMetrics={},telemetry={},lastInput={},errors=[]
// The input rules and the devices that feed them, from the first message on.
let rules,input,pads,haptics
const xrInput=new XrInput(),levelMetrics=[]
// Camera names belong to the resident level. Resolve both lenses again
// whenever it changes, including a restart that returns to the menu.
function refreshCameras(followDefault){
  const chosen=intent('lifecycle',{mode:'cameras',opening:presentation.openingCamera,
    camera:presentation.camera,names:Object.keys(cameras)})
  menuCamera=cameras[chosen.opening]
  baseCamera=cameras[chosen.camera]
  if(followDefault)camera=baseCamera
}
function openDevices(){
  input=new ActionQueue((source,binding,down,value)=>{
    device({source,kind:down?'down':'up',binding:binding.ref,action:binding.id,value,owner:'game'})
  })
  rules=input.rules;pads=new PadHub(input);haptics=new Haptics(pads)
  const headset=intent('lifecycle',{mode:'headset'})
  xrDiegeticConfig=headset.panel
  xrComfort=headset.comfort
  haptics.enabled=preference('game.input.haptics')!=='off'
}
// A finger that lands on an interactive part of the game's interface does not
// turn the view.
const onControl=(x,y)=>intent('actions',{mode:'hit',x,y,nodes:semantics})
let bindingState={mode:'default'},focused=true
// A WebXR session, while one is open. Its frames replace the page's.
let stereo=null,stereoWait=null,xr={supported:false,active:false}
let xrDiegeticConfig={}
let xrDiegeticAnchor=null
let xrHandActors=[]
let xrComfort={}
let xrPendingGesture=null,xrClearPending=false
const xrTriggerNodes=new Set()
function diegeticActive(){
  return !!stereo&&deviceState({eyes:true}).panel
}
function consumeXrGesture(e){
  if(!rules)return
  const pending=xrPendingGesture
  const decision=intent('actions',{mode:'gesture',trusted:e?.isTrusted,ready,
    age:pending?now()-pending.armedAt:undefined,stereo:!!stereo,starting:!!xr.starting,supported:!!xr.supported,
    type:e?.type,code:e?.code,x:e?.clientX,y:e?.clientY,focus:feedback.focus,
    nodes:xr.supported?semantics:undefined,triggers:[...xrTriggerNodes]})
  if(decision.clear){xrPendingGesture=null;xr={...xr,pendingGesture:false}}
  if(decision.pending)enterXR(pending.options).catch(()=>{})
  else if(decision.enter)enterXR().catch(()=>{})
}
const actionTrace=[],deviceTrace=[]
let sentControls='',cursorDefault='visible',cursorPreference
let releasedAt=-Infinity
const cursor=new PlayCursor(surface,{
  lost(policy){
    const plan=deviceState({loss:'pointer',...policy})
    if(plan.pause){
      releasedAt=performance.now()
      events.length=0
      change('paused')
    }else if(plan.cancelDrag){
      // Drop held device state and cancel the interface gesture. A late
      // physical button-up must not complete the interrupted drag.
      events.length=0
      resetInput()
      route({type:'cancel'})
    }
  },
  report:state=>device({source:'mouse',kind:'cursor',owner:'platform',...state})
})
// The worker's player decides who owns input. Polling, DOM focus and
// transient activation stay synchronous on the device's event loop.
function deviceState(fields){
  return intent('actions',{mode:'session',phase,ready,focused,hidden:document.hidden,
    // The game stands still while a save opens and behind the curtain.
    opening:!!loads.now||(!playable&&!!firstView?.waiting),
    modal:!!feedback.modal,editing:!!feedback.editing,listening:!!bindingState.listening,
    locked:cursor.locked,panel:xrDiegeticConfig.mode,...fields})
}
function inGame(){return !!rules&&deviceState().game}
function cursorSync(){cursor.sync(inGame())}
const now=()=>performance.now()
const send=(op,fields={},buffers)=>worker.postMessage({op,...fields},buffers||[])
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
        send('video',{action:'frame',trackId,frame,width:frame.displayWidth||video.videoWidth,height:frame.displayHeight||video.videoHeight,ptsNs},[frame])
      }catch{}
      return
    }
    if(typeof createImageBitmap==='function'&&!tr.capturing){
      tr.capturing=true
      createImageBitmap(video).then(bmp=>{
        tr.capturing=false
        if(tracks.get(trackId)===tr&&worker){
          send('video',{action:'frame',trackId,frame:bmp,width:bmp.width,height:bmp.height,ptsNs},[bmp])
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
// Keep only the last batch in the Performance timeline. A passive observer
// can collect longer traces without a development endpoint or a readback.
let timings=[],lastDisplay=0,firstMenuAt
let startupGate,firstView,playable=false
// The portable loading screen runs on the opening camera, with no gameplay
// ticks. Its clock begins on the first presented frame, after pipeline setup.
function materialGate(config,initial){
  if(!initial)return
  const gpu=playerBindings().GpuPolicy
  const timeout=typeof config?.timeoutMs==='number'?config.timeoutMs:NaN
  const poll=({ready,total,failed=0},elapsed)=>gpu.materials(config?.waitForEarlyMaterials===true,ready,total,failed,elapsed,timeout)
  let first,decision=poll(initial,0)
  if(decision===-2)return
  return {
    status:{...initial,elapsedMs:0,timedOut:false},
    get waiting(){return decision>0},
    update(counts,arrival){
      first??=arrival
      const elapsedMs=arrival-first
      decision=poll(counts,elapsedMs)
      this.status={...counts,elapsedMs,timedOut:decision===-1}
    }
  }
}
// The curtain stays until the first view is whole. The pictures behind it are
// drawn all the same, as they tell what is still missing: models that show
// coarser than they should, textures and light. A slow connection does not
// hold the menu up for longer than the project allows.
function viewGate(config){
  const gpu=playerBindings().GpuPolicy
  const timeout=typeof config?.viewTimeoutMs==='number'?config.viewTimeoutMs:NaN
  let first,decision=gpu.view(-1,0,false,0,timeout)
  if(decision===-2)return
  return {
    status:{pages:-1,maps:0,light:false,elapsedMs:0,timedOut:false},
    get waiting(){return decision>0},
    update(seen,arrival){
      first??=arrival
      const view=seen||{pages:0,maps:0,light:false},elapsedMs=arrival-first
      decision=gpu.view(view.pages,view.maps,view.light,elapsedMs,timeout)
      this.status={...view,elapsedMs,timedOut:decision===-1}
    }
  }
}
function mark(name,detail){
  performance.clearMarks(name)
  performance.mark(name,{detail})
}
const sample=(a,v,limit=120)=>{a.push(v);if(a.length>limit)a.shift()}
function device(event){
  sample(deviceTrace,{frame:currentFrame(),tick,phase,focus:feedback.focus,...event},64)
}
function fatal(message){
  videoBridge.dispose()
  const text=failureText(message,'Unable to continue')
  cursor.release();ready=false;phase='failure';lastError=text.gpu?text.title+': '+String(message?.message??message):text.message
  document.body.dataset.phase=phase;document.body.dataset.reason=text.code;startup.hidden=false
  const title=document.createElement('strong');title.textContent=text.title
  const detail=document.createElement('p');detail.textContent=text.message
  startup.replaceChildren(title,detail);startup.setAttribute('role','alert')
  const line=document.createElement('div')
  line.textContent='Build '+build
  const restart=document.createElement('button')
  restart.textContent='Try again';restart.onclick=()=>location.reload()
  startup.append(line,restart)
  if(saves?.open('recovery')){
     const recover=document.createElement('button')
     recover.textContent='Download recording';recover.onclick=()=>download('recovery')
     startup.append(recover)
  }
  console.error(lastError)
}
function size(){
  const w=Math.max(64,innerWidth),h=Math.max(48,innerHeight)
  const {ratio,...grid}=sceneSize(w,h,devicePixelRatio,profile,outputResolution)
  resolution.setResolveSize(grid.resolveWidth,grid.resolveHeight)
  const css=getComputedStyle(byId('platform'))
  const safeArea=['Top','Right','Bottom','Left'].map(k=>parseFloat(css['padding'+k])||0)
  return {...grid,scale:resolution.scale,viewport:{...settings,size:[w,h],pixelRatio:Math.max(.25,ratio),safeArea}}
}
function graphicsDisplay(){
  if(!renderFeatures.spatial||stereo)return {}
  const extra=typeof graphicsSettings==='object'&&graphicsSettings?{
    quality:typeof qualityChoice==='string'?qualityChoice:profile,
    qualityModes:QUALITY_MODES,
    graphics:graphicsSettings.model(),
    graphicsOptions:GRAPHICS_OPTIONS,
    shadowCacheMiB:typeof shadowLimit!=='undefined'?shadowLimit:'auto',
    vsync:'on',
    vsyncModes:['on'],
  }:{}
  return {outputResolution,outputResolutions:view.outputResolutions.slice(),outputSize:[view.resolveWidth,view.resolveHeight],
    ...(renderFeatures.antiAliasing&&{antiAliasing,antiAliasingModes:ANTI_ALIASING_MODES}),...extra}
}
function setGraphics(name,mode,persist=true){
  const choices=graphicsDisplay()[name==='outputResolution'?'outputResolutions':'antiAliasingModes']
  if(!choices?.includes(mode)){sample(errors,'Unavailable '+name+' mode',24);return false}
  if(name==='outputResolution'){
    outputResolution=mode
    view=size()
  }else antiAliasing=mode
  resetPresentation()
  reportDisplay=true
  if(persist)try{localStorage.setItem('game.renderer.'+name,mode)}catch{}
  return true
}
function saveGraphics(persist=true){
  if(!persist||typeof graphicsSettings!=='object'||!graphicsSettings)return
  const stored=graphicsSettings.toStored()
  try{
    if(stored)localStorage.setItem(graphicsKey,stored)
    else localStorage.removeItem(graphicsKey)
  }catch{}
}
function setQuality(mode,persist=true,keepOverrides=false){
  if(typeof QUALITY_MODES==='undefined'||!QUALITY_MODES.includes(mode)){
    sample(errors,'Expected quality auto, mobile, compact, standard, high or ultra',24)
    return {ok:false,reconnected:false}
  }
  qualityChoice=mode
  if(persist)try{localStorage.setItem('game.renderer.profile',mode)}catch{}
  if(!keepOverrides&&typeof graphicsSettings==='object'&&graphicsSettings){
    graphicsSettings.reset()
    saveGraphics(persist)
  }
  const next=resolveProfile(mode)
  if(next===profile){
    reportDisplay=true
    return {ok:true,reconnected:followTraces()}
  }
  profile=next
  resolution.retarget(profile,currentFrame())
  if(typeof cadence==='object'&&cadence?.retarget)cadence.retarget(profile,currentFrame())
  view=size()
  reportDisplay=true
  if(typeof send==='function'){
    busy=true
    traced=graphicsSettings.traces()
    send('quality',{quality:profile,traces:traced})
    return {ok:true,reconnected:true}
  }
  return {ok:true,reconnected:false}
}
// Drop device state and one-shot actions, but keep the interface's queued
// records. A run boundary clears the menu queue first.
function resetInput(){
  rules?.reset();xrInput.reset();sentControls=''
}
function bind(mapping){
   controls=mapping;axes=controls.bindings
   if(rules.bind(JSON.stringify(mapping)))haptics.stop()
   input.report();resetInput()
   const saved=intent('lifecycle',{mode:'bind',cursor:controls.cursor,stored:preference(storageKey('cursor-v1'))})
   cursorDefault=saved.normal
   cursorPreference=saved.preference
   cursor.set(cursorPreference??cursorDefault)
}
// Keep the trusted DOM gesture on the main thread. A command returned by the
// worker can use that activation only in the frame that routed the gesture.
const windowGestures=new WeakSet()
let windowPending=false,windowError=null
function windowDisplay(){
  const root=document.documentElement,active=document.fullscreenElement
  const fullscreen=!!active&&active===root
  const enabled=!active&&document.fullscreenEnabled&&typeof root?.requestFullscreen==='function'
  const available=(fullscreen||enabled)&&typeof document.exitFullscreen==='function'
  return {windowMode:fullscreen?'fullscreen':'windowed',windowModes:available?['windowed','fullscreen']:['windowed'],
          windowPending,windowError}
}
async function setWindowMode(mode,list){
  const {windowMode,windowModes}=windowDisplay()
  const gesture=list?.find(event=>windowGestures.has(event))
  const action=intent('lifecycle',{mode:'window',target:mode,current:windowMode,choices:windowModes,
    pending:windowPending,trusted:!!gesture,active:navigator.userActivation?.isActive,hidden:document.hidden,focused})
  if(action.ignore)return
  if(action.consume)windowGestures.delete(gesture)
  windowError=action.error??null
  if(!action.target)return
  windowPending=true
  try{
    // Request the whole game, including the accessibility mirror and editor.
    if(action.target==='fullscreen')await document.documentElement.requestFullscreen()
    else await document.exitFullscreen()
  }catch{
    windowError='Fullscreen request denied'
  }finally{
    windowPending=false
  }
}
function route(event,gesture){
  if(!ready||((startupGate||firstView)&&!playable))return
  const last=events.at(-1)
  // A queued object may carry a trusted activation in windowGestures.
  // Keep its identity on this side of the engine boundary.
  switch(rules.queueAction(events.length,event.type==='pointermove',last?.type==='pointermove'&&last.id===event.id)){
    case 1:return
    case 2:events.shift();break
    case 3:events.pop();break
  }
  const routed={source:'device',...event}
  if(gesture?.isTrusted)windowGestures.add(routed)
  events.push(routed)
}
function change(next){
  const action=intent('lifecycle',{mode:'transition',phase,next})
  if(action.apply){
    if(action.release){cursor.release();haptics?.stop()}
    // Keep any open WebXR session alive across pause, menu and result phases;
    // re-anchor the diegetic 3D headset panel when entering an interactive UI phase.
    if(stereo)xrDiegeticAnchor=null
    resetPresentation();bindingState.listening=null;if(action.remember)previousMode=phase;phase=next;audio?.scene(phase,tick)
    // Start clears the old run before posting its asynchronous reset. Keep
    // data sent after that command, or by a paused menu, until a tick commits.
    // Held controls, one-shot actions and look deltas always reset.
    if(action.release)rules.clearMenu()
    resetInput()
    if(action.cut)cut=true
    previous=0
  }
}
// Audio initialization can take hundreds of milliseconds on the first click.
// Where supported, prepare a silent context during renderer creation. No
// output sink or mixer is attached until a keyboard, pointer or UI gesture.
let quietOutput,quieting,activatingOutput,gestured=false
function closeQuietOutput(){
  const ctx=quietOutput;quietOutput=undefined;quieting=undefined
  if(ctx&&ctx.state!=='closed')ctx.close().catch(()=>{})
}
function prepareOutput(){
  if(!prefs.sound||document.hidden||!globalThis.AudioContext?.prototype.setSinkId)return
  closeQuietOutput()
  try{
    const ctx=quietOutput=new AudioContext({sampleRate:48000,latencyHint:'interactive',sinkId:{type:'none'}})
    if(ctx.sinkId?.type!=='none'){closeQuietOutput();return}
    if(ctx.state==='running')quieting=ctx.suspend().catch(()=>{if(quietOutput===ctx)closeQuietOutput()})
  }catch{closeQuietOutput()} // Some devices require activation before creation.
}
// The browser may start audio at any time after the page's first gesture. A
// menu's own sound switch relies on that, as its command arrives from the
// worker once the click is over.
function sound(gesture=true){
  gestured||=gesture
  if(!gestured||!audio||!prefs.sound||document.hidden||activatingOutput||audio.ctx?.state==='running')return
  if(quietOutput&&!audio.ctx){
    const ctx=quietOutput
    try{
      audio.install(ctx)
      // Finish switching the silent sink before resuming. Chromium can
      // report "running" with a stalled output clock when both overlap.
      const ready=quieting
      quietOutput=quieting=undefined
      activatingOutput=ctx
      Promise.resolve(ready).then(()=>ctx.setSinkId('')).catch(()=>{
        if(audio.ctx!==ctx)return
        audio.disconnect();audio.ctx=null
        ctx.close().catch(()=>{})
      }).finally(()=>{
        if(activatingOutput!==ctx)return
        activatingOutput=undefined
        audio.unlock() // Also handles a failed switch via the default device.
      })
      return
    }
    catch{audio.ctx=null;closeQuietOutput()}
  }
  audio.unlock()
}
let composing=false,lastEditor=''
function aria(el,name,value){
  if(value==null||value==='')el.removeAttribute('aria-'+name)
  else if(el.getAttribute('aria-'+name)!==String(value))el.setAttribute('aria-'+name,String(value))
}
const mirrorId=id=>'a11y-'+encodeURIComponent(id)
// Whether an element says the same as in the list before. Where it lies is not said.
const restated=(a,b)=>{
  let more=0
  for(const k in a)more++
  for(const k in b){
    more--
    if(a[k]!==b[k]&&k!=='bounds'&&(typeof b[k]!=='object'||JSON.stringify(a[k])!==JSON.stringify(b[k])))return false
  }
  return more===0
}
// The elements of the last list with what they said.
let mirrored=new Map()
function accessibility(packet){
  if(packet.locale&&document.documentElement.lang!==packet.locale)document.documentElement.lang=packet.locale
  if(packet.semantics){
    semantics=packet.semantics
    const existing=mirrored
    const next=[]
    mirrored=new Map()
    for(const n of semantics){
       let {el,said}=existing.get(n.id)??{}
       if(!el||(el.tagName==='BUTTON')!==!!n.interactive){
         said=null
         el=document.createElement(n.interactive?'button':'div')
         el.id='a11y-'+encodeURIComponent(n.id)
         el.dataset.node=n.id
         if(n.interactive){
           el.tabIndex=-1
           el.type='button'
           el.addEventListener('click',ev=>{
             if(el.disabled)return
             sound()
             if(ev.isTrusted&&!stereo&&!xr.starting&&xr.supported){
               const cur=semantics.find(s=>s.id===el.dataset.node)
               if(cur&&(cur.xr==='enter'||xrTriggerNodes.has(cur.id)))enterXR().catch(()=>{})
             }
             route({type:'activate',node:el.dataset.node,source:'accessibility'},ev)
           })
         }
       }
       mirrored.set(n.id,{el,said:n})
       next.push(el)
       const hidden=!!packet.editing&&n.id===packet.focus
       if(el.hidden!==hidden)el.hidden=hidden
       if(said&&restated(said,n))continue
       const role=['text','label'].includes(n.role)?'group':n.role
       el.setAttribute('role',role)
       el.dir=n.rtl?'rtl':'ltr'
       if(n.interactive)el.disabled=!!n.disabled
       aria(el,'live',n.live)
       aria(el,'label',n.name)
       aria(el,'description',n.description)
       aria(el,'disabled',n.disabled||n.interactive?!!n.disabled:null)
       aria(el,'checked',n.checked)
       aria(el,'pressed',n.pressed)
       aria(el,'expanded',n.expanded)
       aria(el,'selected',['option','tab','row','treeitem','gridcell'].includes(role)?!!n.selected:null)
       aria(el,'modal',n.modal)
       aria(el,'level',n.level)
       aria(el,'posinset',n.position)
       aria(el,'setsize',n.setSize)
       aria(el,'valuemin',n.min)
       aria(el,'valuemax',n.max)
       aria(el,'valuenow',typeof n.value==='number'?n.value:null)
       aria(el,'valuetext',n.valueText)
       aria(el,'orientation',n.orientation)
       aria(el,'multiline',n.multiline)
       aria(el,'haspopup',n.popup)
       aria(el,'controls',n.controls?mirrorId(n.controls):null)
       aria(el,'owns',n.owns?.length?n.owns.map(mirrorId).join(' '):null)
       // ARIA has no newer equivalent for these two. Screen readers that
       // know them announce a lifted item and where it may go.
       aria(el,'grabbed',n.draggable?!!n.grabbed:null)
       aria(el,'dropeffect',n.dropEffect)
       // A closed select reads as its current choice, like a native one.
       const text=n.role==='combobox'&&n.valueText?n.valueText:n.name
       if(el.textContent!==text)el.textContent=text
    }
    if(next.length!==mirror.children.length||next.some((e,i)=>mirror.children[i]!==e))mirror.replaceChildren(...next)
  }
  const target=semantics.find(n=>n.id===packet.focus)
  // An open select keeps focus and points at its highlighted option.
  aria(surface,'activedescendant',target&&!packet.editing?mirrorId(target.activeDescendant||target.id):null)
  const editor=packet.editing&&target?target.id:''
  if(editor!==lastEditor){entryEvent('editor',{editor});entry.value='';lastEditor=editor}
  if(editor){
    entry.hidden=false
    entry.dir=target.rtl?'rtl':'ltr'
    aria(entry,'label',target.name||'Text entry')
    aria(entry,'description',target.description)
    aria(entry,'multiline',!!target.multiline)
    if(!composing&&entry.value!==(target.value??''))entry.value=target.value??''
    if(focused&&document.activeElement!==entry)entry.focus({preventScroll:true})
    // Rust owns grapheme navigation. The IME and accessibility adapter
    // mirror the same directed range in the platform's UTF-16 units.
    const range=target.selection?.utf16
    if(!composing&&range){
      const lo=Math.min(range.anchor,range.caret),hi=Math.max(range.anchor,range.caret)
      const direction=range.caret<range.anchor?'backward':'forward'
      if(entry.selectionStart!==lo||entry.selectionEnd!==hi||(lo!==hi&&entry.selectionDirection!==direction))
        entry.setSelectionRange(lo,hi,direction)
    }
  }else{
    if(document.activeElement===entry)surface.focus({preventScroll:true})
    entry.hidden=true
  }
}
// Keep the actual recording, file handles and binary snapshot on the host.
// Compute availability once per save change, outside the frame loop.
function savePlan(action,fields){return intent('lifecycle',{mode:'saves',action,...fields})}
function storageKey(slot){return savePlan('key',{game:game.id,slot})}
function saveSlot(slot){return savePlan('slot',{slot})}
function readSaveView(){
  const item=saves.openable('local')
  const {from,tick,generation,recovered,legacy}=item||{}
  otherSaves=saves.others()
  ;({view:saveView,persistence}=savePlan('initial',{others:otherSaves,
    entry:item&&{from,tick,generation,recovered,legacy}}))
}
function download(name){
  try{
    const data=saves.recording(name)
    const a=document.createElement('a')
    a.download=savePlan('filename',{game:game.id,ticks:JSON.parse(data).ticks})
    a.href=URL.createObjectURL(new Blob([data],{type:'application/json'}))
    a.click()
    setTimeout(()=>URL.revokeObjectURL(a.href),30000)
  }catch(e){persistence={...persistence,error:e.message}}
}
function restore(item,mode,external=false,slot='',fixedStep=false,fromTick=1){
  const load=item&&loads.begin(mode,slot,item,external)
  if(!load)return
  // A load initiated in the menu may still carry its trusted click. An
  // active surface must relinquish ownership before replacing the world.
  const plan=intent('lifecycle',{mode:'restore',operation:mode,captured:cursor.active,sourceBuild:item.build,build})
  if(plan.release)cursor.release()
  persistence.error=null
  const restoredView={nextId:item.nextId,camera:plan.camera?item.camera:undefined,external,fixedStep}
  if(fromTick>1)load.fromTick=restoredView.fromTick=fromTick
  const open=state=>{
    if(loads.now!==load)return
    send('restore',{id:mode,request:load.request,record:item.record,state,rewind:plan.replay,restoredView,
      interface:plan.interface?item.interface:undefined})
  }
  if(external)open()
  else states.read(slot,item).then(open)
}
// The player turns back, or another run begins. The game goes on as it stood. If the save was open
// by the time the worker hears of it, `restored` is on its way and the game goes on with that.
function leaveSave(){
  if(!loads.leave())return
  send('leaveSave');resetInput();previous=0;cursorSync()
}
// The file picker and automation open the same validated external recording.
// Fixed-step replay advances the player clock only. Frame timing stays real.
// fromTick names the first fixed picture. Open at its predecessor.
export async function openRecording(file,{replay=false,fixedStep=false,fromTick=1}={}){
  const filePlan=savePlan('import',{size:file.size,replay})
  if(filePlan.error)throw Error(filePlan.error)
  const item=saves.importRecording(await file.text())
  if(fromTick!==1&&(!replay||!fixedStep||!Number.isSafeInteger(fromTick)||fromTick<1||fromTick>item.tick))
    throw Error('Choose a tick in the fixed replay')
  restore(item,filePlan.operation,true,'',replay&&fixedStep,fromTick)
}
function importRecording(replay){
  const picker=document.createElement('input')
  picker.type='file';picker.accept='application/json,.json'
  picker.onchange=async()=>{
    const file=picker.files[0]
    if(!file)return
    try{
       await openRecording(file,{replay})
    }catch(e){persistence={...persistence,error:e.message}}
  }
  picker.click()
}
// Only a session launch asks the host for entropy. Keep the same draw for
// every restart and pass the resolved numeric seed to the worker.
let launchSeed
let menuResets=0
// Browser handles stay on the page. The player consumes device data and
// returns the UI and game actions to dispatch in this same user gesture.
function intent(kind,fields){
  return JSON.parse(rules.surfaceIntent(JSON.stringify({op:'surface',kind,...fields})))
}
function entryEvent(mode,fields){
  if(!rules){composing=false;return {}}
  const action=intent('entry',{mode,...fields})
  composing=!!action.composing
  if(action.route)route(action.route)
  if(action.expire)setTimeout(()=>{entryEvent('expire',{token:action.expire})},0)
  return action
}
function command(c,list){
  if(c.kind==='input'){rules.menuInput(c.name,JSON.stringify(c.value??null));return}
  if(c.kind==='event'){rules.menuEvent(JSON.stringify(c.event??null));return}
  if(c.kind!=='platform')return
  const d=c.data||{}
  switch(c.name){
    case 'start':case 'restart':{
      const launch=()=>intent('lifecycle',{mode:'launch',request:d,seed:game.seed,seat:hud.seat,
        restart:c.name==='restart',session:launchSeed})
      let action=launch()
      if(action.draw){launchSeed=crypto.getRandomValues(new Uint32Array(1))[0];action=launch()}
      leaveSave()
      cursor.set(cursorPreference??cursorDefault)
      rules.clearMenu();resetInput();events.length=0
      camera=action.camera?cameras[action.camera]:baseCamera
      speed=action.speed;nextId=action.nextId
      send('reset',{id:'start',seed:action.seed,seat:action.seat,level:d.level})
      progress.start();break
    }
    case 'pause':case 'resume':{
      const next=intent('phase',{command:c.name,phase,previous:previousMode,tick,until:replayUntil})
      if(next.phase)change(next.phase)
      break
    }
    case 'menu':
      leaveSave()
      send('reset',{id:'menu',seed:game.seed,seat:0,level:d.level})
      menuResets++
      progress.start()
      break
    case 'quit':sample(errors,'Quit is not available in a browser',24);break
    case 'speed':speed=intent('speed',{rate:Number(d.rate)}).speed;break
    case 'audio':Object.assign(prefs,d);if(!prefs.sound)closeQuietOutput();audio?.settings();sound(false);break
    case 'windowMode':setWindowMode(d.mode,list);break
    case 'outputResolution':case 'antiAliasing':setGraphics(c.name,d.mode);break
    case 'quality':setQuality(d.mode,true,d.keepOverrides===true);break
    case 'graphics':
      if(!renderFeatures.spatial){sample(errors,'Spatial graphics settings unavailable',24);break}
      try{
        graphicsSettings.applyPatch(d)
        saveGraphics(true)
        reportDisplay=true
        followTraces()
      }catch(e){sample(errors,e.message,24)}
      break
    case 'vsync':
      if(d.mode!=='on')sample(errors,'VSync is controlled by the browser',24)
      break
    case 'frameLimit':
      if(cadence.configure(d.hz,currentFrame())){
        try{localStorage.setItem('game.renderer.cadence',String(d.hz))}catch{}
      }else sample(errors,'Expected frame limit auto, 30, 40, 60, 90, 120, 144, 165, 240 or 360',24)
      break
    case 'output':
      // A new surface format: the worker reconnects and replies 'recovered'.
      if(storeOutput(d.mode)){outputChoice=d.mode;busy=true;send('output',{output:outputOptions()})}
      else sample(errors,'Expected output auto, sdr or hdr',24)
      break
    case 'shadowCache':
      if(!setShadowCacheBudget(d.mib))sample(errors,'Expected shadow cache auto or a whole MiB value',24)
      break
    case 'resolution':
      if(resolution.configure(d.scale,currentFrame())){
        view.scale=resolution.scale
        reportDisplay=true
        try{localStorage.setItem('game.renderer.resolution',String(d.scale))}catch{}
      }
      break
    case 'cursor':{
      const action=intent('actions',{mode:'cursor',request:d,normal:cursorDefault,locked:cursor.locked})
      if(action.error){sample(errors,action.error,24);break}
      if(action.drag!==undefined){if(inGame())cursor.drag(action.drag,action.cancelOnLoss);break}
      cursor.set(action.cursor)
      if(action.reset)resetInput()
      if(action.store){
        cursorPreference=action.preference
        try{if(cursorPreference)localStorage.setItem(storageKey('cursor-v1'),cursorPreference)
          else localStorage.removeItem(storageKey('cursor-v1'))}catch{}
      }
      break
    }
    case 'settings':settings={...settings,...d};view=size();break
    case 'sound':audio?.play(d.cue,d);break
    // Copy and cut raised by the UI itself, for example from a test or a
    // host shortcut. Native copy in the text entry needs no command.
    case 'clipboard':navigator.clipboard?.writeText(String(d.text??'')).catch(()=>{});break
    case 'haptics':
      haptics.enabled=d.enabled!==false
      if(!haptics.enabled)haptics.stop()
      try{localStorage.setItem('game.input.haptics',haptics.enabled?'on':'off')}catch{}
      break
    case 'save':{
      const id=saveSlot(d.slot)
      if(!loads.hold('save',{id}))send('save',{id})
      break
    }
    case 'load':case 'replay':{
      const slot=saveSlot(d.slot)
      restore(saves.openable(slot),c.name,false,slot)
      break
    }
    case 'cancelLoad':leaveSave();break
    case 'exportRecording':download(saveSlot(d.slot));break
    case 'importRecording':importRecording(d.replay===true);break
    case 'seek':if(!loads.hold('seek',{tick:d.tick,id:'seek'}))send('seek',{tick:d.tick,id:'seek'});break
    case 'rebind':{
      const result=intent('rebind',{request:d,refs:axes.map(b=>b.ref)})
      bindingState.listening=null
      if(result.listening){
        resetInput()
        bindingState={...bindingState,listening:result.listening,error:null}
      }else if(result.send)send('rebind',{reset:d.reset,remap:d.remap,ref:d.ref,key:d.key})
      else bindingState={...bindingState,error:result.error}
      break
    }
    case 'axis':{
      if(intent('axis',{name:d.name,value:Number(d.value)}).report)input.report()
      break
    }
    case 'camera':{
      const result=intent('camera',{id:d.id,lens:d.lens,cameras,cut:d.cut})
      if(result.error){sample(errors,result.error,24);break}
      camera=result.default?baseCamera:result.camera
      cut=result.cut
      break
    }
    case 'xr':{
       const action=intent('actions',{mode:'xr',request:d,angle:xrComfort.snapAngleDeg,
         stereo:!!stereo,starting:!!xr.starting,focus:feedback.focus})
       if(action.action==='exit'){xrPendingGesture=null;stereo?.stop().catch(e=>{xr={...xr,error:e.message}})}
       else if(action.action==='recenter')recenterXR()
       else if(action.action==='turn')stereo?.snapTurn(action.direction,action.radians)
       else{
         if(action.panel){Object.assign(xrDiegeticConfig,d.diegetic);xrDiegeticAnchor=null}
         if(action.comfort)Object.assign(xrComfort,d.comfort)
         if(action.hands)xrHandActors=d.hands
         if(action.remember)xrTriggerNodes.add(feedback.focus)
         if(action.enter){
           enterXR(d).catch(err=>{
             const msg=String(err?.message||err||'')
             if(err?.name==='SecurityError'||err?.name==='NotAllowedError'||/user gesture|activation/i.test(msg)){
               xrPendingGesture={options:d,armedAt:now()}
               xr={...xr,pendingGesture:true,error:msg}
             }
           })
         }
       }
       break
    }
    default:sample(errors,'Unknown platform command '+c.name,24)
  }
}
function pollDevices(xrMeta,time,state){
   // Every connected controller is polled. An unfocused page sees none,
   // which releases whatever they held.
   let list=[]
   if(focused)try{list=[...(navigator.getGamepads?.()||[])]}catch{}
   const {menu,xrInput:uiActive}=state
   pads.read(list,menu,route)
   const xrSample=xrInput.poll(xrMeta,controls,{
     menu,uiActive,time,comfort:xrComfort,
     onSnapTurn:(dir,angle)=>stereo?.snapTurn(dir,angle),
   },input,route)
   for(const k in xrSample.analog)rules.raise(k,xrSample.analog[k])
   const sampled=rules.sample(state.live,menu,focused,cursor.locked,cursor.locked&&state.game)
   let {values={},pulse}=sampled?JSON.parse(sampled):{}
   if(state.live){
     if(xrSample.xr){values.xr=xrSample.xr;xrClearPending=false}
     else if(xrClearPending){values.xr=null}
     if(xrSample.pulse)pulse={...pulse,...xrSample.pulse}
   }
   return {values,pulse}
}
function actions(){
  const binding=result=>{
    if(result.cancel||Object.hasOwn(result,'bind')){
      const ref=bindingState.listening
      bindingState.listening=null
      if(!result.cancel)send('rebind',{ref,key:result.bind})
    }
  }

  addEventListener('keydown',e=>{
     sound()
     if(e.isComposing||composing||!ready)return
     const result=intent('key',{
       code:e.code,character:e.key,repeat:e.repeat,...keyFlags(e),
       time:e.timeStamp||now(),lastTick:lastTickTimeMs,sinceRelease:now()-releasedAt,
       listening:!!bindingState.listening,editor:!!lastEditor,editing:!!feedback.editing,
       playing:inGame(),locked:cursor.locked
     })
     if(result.prevent)e.preventDefault()
     if(result.report)input.report()
     binding(result)
     if(result.pause){events.length=0;change('paused');return}
     if(result.arm){cursor.arm(e);consumeXrGesture(e)}
     if(result.editor)route({type:'key',key:result.editor,node:lastEditor,...keyFlags(e),control:result.control})
     if(result.key)route({type:'key',key:result.key,...keyFlags(e),text:result.text},result.gesture?e:null)
  })
  addEventListener('keyup',e=>{
     if(input)input.keyUp(e)
     if(bindingState.listening)binding(intent('capture',{code:e.code,down:false,...keyFlags(e)}))
  })
  entry.addEventListener('input',e=>{
    entryEvent('input',{isComposing:!!e.isComposing,inputType:e.inputType,text:e.data})
  })
  // A textarea reports a paste without its text, so read the clipboard here.
  entry.addEventListener('paste',e=>{
    e.preventDefault()
    entryEvent('paste',{text:e.clipboardData?.getData('text/plain')})
  })
  entry.addEventListener('compositionstart',()=>{entryEvent('compositionstart')})
  entry.addEventListener('compositionupdate',e=>{entryEvent('compositionupdate',{text:e.data})})
  entry.addEventListener('compositionend',e=>{entryEvent('compositionend',{text:e.data})})
  surface.addEventListener('contextmenu',e=>e.preventDefault())
  surface.addEventListener('wheel',e=>{
    e.preventDefault()
    if(!rules)return
    const delta=wheelDelta(e,rules)
    route({type:'wheel',x:e.clientX,y:e.clientY,delta,...pointerFlags(e)})
  },{passive:false})
  const look=e=>rules.look(e.movementX,e.movementY,cursor.locked)
  // Pointer lock delivers mouse deltas even at a display boundary. Raw
  // mouse events also include every button in a chord. Never route the
  // frozen screen position into the active UI under the cursor.
  document.addEventListener('mousemove',e=>{
    if(!cursor.locked||!inGame())return
    const drag=cursor.dragBy(e.movementX,e.movementY)
    if(drag)route({type:'pointermove',device:'mouse',...drag,...pointerFlags(e)})
    else if(controls.look)look(e)
  })
  for(const name of ['mousedown','mouseup'])document.addEventListener(name,e=>{
    if(!cursor.locked||!inGame())return
    if(name==='mouseup'){
      const up=cursor.endDrag(e.button)
      if(up){route({type:'pointerup',device:'mouse',...up,...pointerFlags(e)});return}
    }
    if(name==='mousedown')sound()
    intent('button',{button:e.button,down:name==='mousedown',time:e.timeStamp||now(),lastTick:lastTickTimeMs,...keyFlags(e)})
    input.report()
  })
  function point(e){
     const {clientX:x,clientY:y,button,pointerType:device,type}=e
     if(device==='mouse'&&cursor.locked)return
     const up=cursor.press?.(e)
     if(up){route({type:'pointerup',device,...up,...pointerFlags(e)});return}
     let clicks
     if(type==='pointerdown'){
       if(bindingState.listening&&device==='mouse'){
         const result=intent('mouseBinding',{button,...keyFlags(e)})
         if(result){e.preventDefault();binding(result);return}
       }
       cursor.arm(e)
       try{surface.setPointerCapture(e.pointerId)}catch{}
       if(device==='touch')rules?.land(e.pointerId,x,y,onControl(x,y))
       sound()
       if(rules)clicks=intent('click',{time:now(),x,y,button}).clicks
     }
     if(type==='pointermove'){
       if(device==='touch')rules?.slide(e.pointerId,x,y,inGame(),cursor.locked)
       else if(inGame()&&controls.look)look(e)
     }
     if(type==='pointercancel')resetInput()
     if(type==='pointerup'){rules?.lift(e.pointerId);consumeXrGesture(e)}
     const modifiers=type==='pointerdown'?input?.modifiers(e):undefined
     route({type,x,y,button,device,id:e.pointerId,...pointerFlags(e),modifiers,clicks},
       type==='pointerup'&&button===0?e:null)
  }
  for(const name of ['pointerdown','pointermove','pointerup','pointercancel'])surface.addEventListener(name,point)
  addEventListener('blur',()=>{
    entryEvent('blur')
    if(rules&&deviceState({loss:'blur',capturing:!!(cursor.acquired||cursor.locked||cursor.pending),...cursor.lossPolicy()}).pause)change('paused')
    cursor.release();haptics?.stop();focused=false;bindingState.listening=null;device({kind:'blur',owner:'platform'});resetInput();route({type:'cancel'})})
  addEventListener('focus',()=>{focused=true})
  // The next poll would notice too. Release a pulled controller's input now.
  addEventListener('gamepaddisconnected',e=>{device({kind:'disconnect',source:'pad',owner:'platform',index:e.gamepad?.index});if(pads?.drop(e.gamepad?.index)&&deviceState({loss:'pad'}).pause)change('paused')})
  addEventListener('gamepadconnected',e=>device({kind:'connect',source:'pad',owner:'platform',index:e.gamepad?.index}))
  watchViewport(()=>{resetPresentation();view=size()})
  document.addEventListener('fullscreenchange',()=>{
    windowError=null;cut=true;resetPresentation();view=size()
  })
  addEventListener('pagehide',()=>{cursor.release();closeQuietOutput();progress?.flush();videoBridge.dispose()})
  document.addEventListener('visibilitychange',()=>{
     previous=0
     loadUnseen()
     if(document.hidden){progress?.flush();cursor.release();haptics?.stop();bindingState.listening=null;resetInput();if(rules&&deviceState({loss:'hidden'}).pause)change('paused');audio?.suspend()}
  })
}
// A hidden tab draws no loading screen, but goes on loading behind it.
function loadUnseen(){if(ready&&phase==='loading')send('unseen',{on:document.hidden})}
function feedbackReceived(packet,list){
   if(!packet)return
   const priorFocus=feedback.focus
   if(packet.modal&&!feedback.modal)haptics.stop()
   if((packet.modal&&!feedback.modal)||(packet.editing&&!feedback.editing))resetInput()
   feedback=packet
   for(const reason of packet.errors||[])sample(errors,reason,24)
   for(const [i,e] of list.entries()){
      if(e.type==='pointermove'||e.type==='composition')continue
      device({source:e.device||e.source||'device',kind:e.type,key:e.key,button:e.button,pointer:e.id,
        focus:priorFocus,nextFocus:packet.focus,
        consumed:!!packet.input?.[i],owner:packet.input?.[i]?'interface':'unclaimed'})
   }
   accessibility(packet)
   for(const [i,event] of list.entries()){
     if(event.type!=='pointerdown'&&event.type!=='pointerup')continue
     const down=event.type==='pointerdown'
     if(!intent('actions',{mode:'click',phase,modal:!!feedback.modal,game:down&&inGame(),type:event.type,
       device:event.device,consumed:!!packet.input?.[i]}))continue
     input.button(event.button,event.device==='mouse'?undefined:String(event.id),down,event.modifiers??0)
   }
   if(phase!=='loading')for(const c of packet.commands||[])command(c,list)
   cursor.point(packet.cursor)
   cursorSync()
}
function receive({data:d}){
 if(d.id==='menu'&&(d.type==='reset'||d.type==='invalid')&&menuResets)menuResets--
 switch(d.type){
   case 'world':{
      restoreDisplay(d.presentation?.startup)
      view=size()
      actions()
      openDevices()
      game=d.game;hud=d.initial
      presentation=d.presentation||{}
      bind(d.mapping)
      const stored=preference(storageKey('bindings-v1'))
      if(stored){
        try{send('rebind',{remap:JSON.parse(stored),loading:true})}
        catch{bindingState={mode:'default',error:'Saved controls could not be read'}}
      }
      for(const {id,components:c} of d.landmarks)if(c.Camera)cameras[id]={eye:c.Transform.translation,...c.Camera}
      refreshCameras(true)
      saves=new Saves(game.id,build,d.simulation)
      states=new States(saves)
      progress=new Keeper(new Progress(game.id,build),document=>send('progress',{document}))
      progress.start()
      readSaveView()
      audio=new Mixer(audioConfig(game.play?.audio,presentation.audio),prefs,build,(str,ms)=>{caption=str;captionUntil=now()+(ms||2000)},d.audioModule,game.budgets)
      {const mixer=audio;mixer.graphLoad?.then(()=>{if(mixer.occlusion)send('acoustics',{config:mixer.occlusion})})}
      prepareOutput()
      break
   }
   case 'bindings':{
      bind(d.mapping)
      try{
        if(!d.loading)localStorage.setItem(storageKey('bindings-v1'),JSON.stringify(d.remap))
        bindingState={mode:'persistent',remap:d.remap}
      }catch{bindingState={mode:'memory',remap:d.remap}}
      break
   }
   case 'bindingError':bindingState={...bindingState,error:d.reason};break
   case 'ready':
      shown.show()
      renderFeatures=d.renderFeatures||{}
      startupGate=materialGate(presentation.startup,d.earlyMaterials)
      if(startupGate?.waiting)phase='loading'
      firstView=viewGate(presentation.startup)
      ready=true;latestMetrics=d.metrics;mark('game-load',{...d,seed:game?.seed});arrived(.9)
      if(document.hidden)loadUnseen();break
   case 'recovered':
      shown.show()
      if(recovering)sample(recoveries,{event:'recovered',tick:d.tick,frame:sequence,quality:d.quality},8)
      resetPresentation(0);recovering=false;ready=true;busy=false;cut=true;previous=0;break
   case 'recovering':
      recovering=true;sample(recoveries,{event:'lost',tick:d.tick,frame:sequence},8)
      // The lost frame's tick may have committed and delivered its records.
      if(d.tick>tick)rules.clearMenu()
      cursor.release();resetInput();ready=false;busy=false;break
   case 'canvas':{const canvas=shown.renew();send('canvas',{canvas},[canvas]);break}
   case 'error':fatal(d.reason);break
   case 'level':sample(levelMetrics,d,48);break
   case 'video':videoBridge.handle(d);break
   case 'acoustics':if(d.snapshot)audio?.applyAcousticsSnapshot?.(d.snapshot);break
   case 'levelCameras':{
      const followDefault=!camera||camera===baseCamera
      cameras=Object.fromEntries(d.cameras.map(({id,...lens})=>[id,lens]))
      refreshCameras(followDefault)
      cut=true
      break
   }
   // The first screen has no progress, so it only says why it takes long.
   case 'load':
      arrived(d.amount)
      if(d.slow!==undefined)sign.textContent=d.slow?d.caption:loadingText
      break
   case 'notice':sample(errors,d.reason||d.text);break
   case 'state':
      hud=d.hud
      if(d.all)cameraArm=undefined
      audio?.state(hud.tick,d.listener?{...hud.play,camera:d.listener}:hud.play,d.events,!!d.all,d.acoustics)
      haptics.events(d.events,hud.tick,{live:deviceState().haptic,all:!!d.all});break
   case 'statistics':{
      if(phase==='playing'||phase==='replay'){
         const pace=cadence.feedback(d)
         if(pace)mark('game-cadence',pace)
         const change=resolution.update(d,cadence.selected)
         if(change){view.scale=resolution.scale;mark('game-resolution',change)}
      }
      if(d.gpuFault&&telemetry.gpuFault!==d.gpuFault)sample(errors,d.gpuFault,24)
      mark('game-passes',d);telemetry={output:d.output,virtualTexture:d.virtualTexture,level:d.level,inheritedMaterials:d.inheritedMaterials,renderer:d.renderer,plane:d.plane,interface:d.interface,internal:d.internal,upscaling:d.upscaling,shading:d.shading,jitter:d.jitter,profile:d.profile,memory:d.bytes,sky:d.sky,lighting:d.gi,lights:d.lights,...(d.omittedLights&&{omittedLights:d.omittedLights}),grade:d.grade,optics:d.optics,localShadows:d.localShadows,localLightShadowModes:d.localLightShadowModes,sunCascadeRefresh:d.sunCascadeRefresh,sunShadows:d.sunShadows,sunShadowAttribution:d.sunShadowAttribution,opaqueTriangles:d.opaqueTriangles,overdraw:d.overdraw,timing:d.timing,probes:d.probes,terrainLayers:d.terrainLayers,effects:d.effects,budgets:d.budgets,surfaceFamilies:d.visibility?.visuals?.surfaceFamilies,presentationSim:d.visibility?.presentationSim,programs:d.programs,atmosphere:d.atmosphere,frame:d.frame,tick:d.tick}
      if(d.gpuFault)telemetry.gpuFault=d.gpuFault
      break
   }
   case 'replayAudit':mark('game-replay-audit',d);break
   case 'snapshot':{
      d.tick??=d.hud.tick;d.camera=camera;d.nextId=nextId
      try{
        const status=saves.commit(d.id,d)
        states.keep(d.id,status,d.state)
        persistence=told(persistence,d.id,status)
        saveView=savePlan('snapshot',{slot:d.id,view:saveView,tick:d.tick})
      }catch(e){persistence={...persistence,error:e.message}}
      break
   }
   case 'progress':progress.take(d.write);break
   case 'opening':loads.told(d);break
   case 'reset':case 'restored':{
      // Whether somebody still waits for it or not, the worker goes on with this run now.
      const load=d.restoredView&&loads.end(d.request)
      if(d.restoredView)progress.start(true,d.restoredView.external)
      progress.begun()
      sentControls='';actionTrace.length=0;deviceTrace.length=0
      const plan=intent('lifecycle',{mode:'restored',id:d.id,restored:!!d.restoredView,camera:!!d.restoredView?.camera,
        savedId:d.restoredView?.nextId,workerId:d.nextId,priorId:nextId})
      fixedReplay=!!d.restoredView?.fixedStep
      if(d.restoredView){
        replayUntil=d.restoredView.until
        camera=plan.view?d.restoredView.camera:baseCamera
        nextId=plan.nextId
        speed=plan.speed
        rules.clearMenu();resetInput()
      }
      tick=hud.tick;previous=0;cut=true
      if(load?.fromTick)mark('game-replay-ready',{tick,until:replayUntil,seekMs:d.restoredView.seekMs,ui:hud.ui})
      change(plan.phase)
      for(const message of load?.after??[])send(...message)
      break
   }
   case 'invalid':case 'rejected':{
      if(d.id==='start'||d.id==='menu')progress.failed()
      const failure=savePlan('failure',{id:d.id,reason:d.reason,external:loads.now?.external})
      if(failure.report){sample(errors,d.reason);break}
      const load=loads.end(d.request)
      if(!load)break
      previous=0
      if(failure.refuse){
        saves.refuse(load.slot,load.item)
        otherSaves=saves.others()
        saveView=savePlan('refused',{slot:load.slot,view:saveView,others:otherSaves})
      }else persistence={...persistence,error:failure.error}
      break
   }
   // A skipped draw can still acknowledge simulation ticks. A skip before
   // simulation carries no sequence and leaves the sampled input pending.
   case 'skip':
   case 'frame':{
      // An older picture can still be answered after a reconnect. If that made
      // the page free, every answer from then on would be the one before.
      if(d.sequence===undefined||d.sequence===frame?.sequence)busy=false
      settleStereo(d.sequence??stereoWait?.sequence,d.stereo)
      if(!frame||d.sequence!==frame.sequence)break
      const arrival=now()
      tick=d.tick
      if(d.inputTick&&frame.phase==='playing'){
        const signature=JSON.stringify(frame.values)
        if(frame.values?.xr===null)xrClearPending=false
        if(frame.pulse||signature!==sentControls){
          sample(actionTrace,{tick:d.inputTick,frame:d.frame,levels:frame.values,pulse:frame.pulse},64)
          sentControls=frame.pulse?'':signature
        }
        rules.commit()
      }
      if(d.type==='skip')break
      cameraArm=d.cameraArm
      if(frame.phase===phase&&!loads.now&&(phase==='playing'||phase==='replay'))resolution.present(d.frame,frame.ms,cadence.refresh)
      if(frame.phase===phase)feedbackReceived(d.interface,frame.events)
      if(hud?.outcome&&(phase==='playing'||phase==='replay'))change('result')
      const paint=intent('actions',{mode:'paint',phase:frame.phase,current:phase,time:frame.time,alpha:d.alpha,tick,
        until:replayUntil,pending:!!d.interface?.autofocusPending,waited:arrival-(firstMenuAt??arrival),
        busy:!!busyCallbacks,stereo:!!stereo})
      if(paint.pause)change('paused')
      if(frame.phase==='loading'){
        // Replace the HTML boot indicator with the game's portable loading UI.
        // Publish menu readiness only after a subsequent menu frame has drawn.
        startup.hidden=true
        if(startupGate.waiting)startupGate.update(d.earlyMaterials,arrival)
        else firstView?.update(d.view,arrival)
        if(!startupGate.waiting&&!firstView?.waiting)phase='menu'
      }else if(!playable){
        firstMenuAt??=arrival
        if(firstView?.waiting)firstView.update(d.view,arrival)
        // Keep the initial loading indicator until animated autofocus can
        // receive the first key. An invisible button cannot strand a player.
        if(paint.playable&&!firstView?.waiting){
          playable=startup.hidden=true;arrived(1);surface.focus({preventScroll:true})
          mark('first-playable',{tick,frame:d.frame,waitingForFocus:!!d.interface?.autofocusPending,...(firstView&&{view:firstView.status})})
          audio?.preload().catch(e=>sample(errors,e.message))
        }
      }
      if(playable)document.body.dataset.phase=frame.phase
      lastTickTimeMs=paint.lastTick
      sample(presented,{frame:d.frame,sequence:d.sequence,tick,alpha:d.alpha,worker:d.worker,elapsed:d.encode,...(d.views&&{views:d.views})},120)
      timings.push([d.frame,frame.time,tick,frame.ms,d.simulation,d.encode,d.stream,...d.breakdown,
        d.worker,arrival-frame.submitted,now()-arrival,d.memory,frame.scale,frame.speed,d.alpha,d.sequence,frame.hz,frame.displayMs,frame.busyCallbacks,frame.heldCallbacks,frame.submitted-frame.time])
      if(timings.length===16||frame.phase==='replay'&&phase!=='replay'){mark('game-frames',timings);timings=[]}
      // Coalesce all missed callbacks into at most one opportunity. Sample
      // fresh input and the actual submission time. The cadence gate still
      // applies, even when a worker completes just before the next refresh.
      if(paint.again)step(now(),null,true)
      break
   }
 }
}
// Counts are callback opportunities, not displayed frames. The worker can be
// busy on a callback that the pacing policy would have skipped anyway.
let busyCallbacks=0,heldCallbacks=0
function loop(time){
 requestAnimationFrame(loop)
 // An open headset session paces frames itself.
 if(!stereo)step(time)
}
// One frame request, with headset eyes when `eyes` is given. Returns its
// sequence number, or 0 when no frame was requested.
function step(time,eyes,after=false){
 if(!after){
   const scan=time-lastDisplay;lastDisplay=time
   cadence.callback(scan)
   if(!eyes&&time<=previous)return 0
 }
 if(!ready||!eyes&&document.hidden){busyCallbacks=heldCallbacks=0;return 0}
 // The worker serializes a menu reset before the next frame. Wait for
 // its camera list and acknowledgement before taking any queued input.
 if(busy||menuResets){busyCallbacks++;return 0}
 // The game stands still while a save opens.
 const state=deviceState({time,previous,speed,hz:cadence.selected,eyes:!!eyes,count:eyes?.meta?.inputs?.count})
 const {active,ms,panel:diegeticOn,loading,openingCamera:menu}=state
 if(!eyes&&!cadence.due(time,active,events.length>0)){heldCallbacks++;return 0}
 if(previous&&active)sample(intervals,ms,180)
 previous=time
 if(diegeticOn){
   if(!xrDiegeticAnchor||xrDiegeticConfig.follow==='head'){
     xrDiegeticAnchor=anchorDiegetic(eyes.meta?.head,xrDiegeticConfig,view.viewport.size)
   }
 }else{
   xrDiegeticAnchor=null
 }
 const {values,pulse}=pollDevices(eyes?.meta,time,state),ui=events
 events=[];busy=true;lastInput=values
 frame={sequence:++sequence,tick,phase,events:ui,pulse,values,time,ms,submitted:now(),scale:view.scale,speed:state.speed,
   hz:state.hz,displayMs:cadence.refresh,busyCallbacks,heldCallbacks}
 busyCallbacks=heldCallbacks=0
 const activeInput=state.live?values:undefined
 const xrDisplay={
   supported:xr.supported,active:xr.active,
   ...(stereo&&{space:stereo.spaceType,diegetic:diegeticOn,hands:{left:!!stereo.inputs?.left,right:!!stereo.inputs?.right}}),
   ...(xrPendingGesture&&{pending:true}),
 }
 const compiled=graphicsSettings.compile(resolution.shading)
 const shading=compiled.shading
 const model={phase,input:state.showBindings?{...controls,...bindingState}:undefined,title:game.name,description:game.description,cameras,view:camera,
    ...(loading&&{loading:{ready:startupGate.status.ready,total:startupGate.status.total}}),
    cursor:cursor.read(),controller:pads?.controller??null,display:{...windowDisplay(),...graphicsDisplay(),profile,resolution:resolution.mode,scale:view.scale,relief:resolution.relief.active?{tier:resolution.relief.tier,label:resolution.relief.label,disabled:resolution.relief.disabled.slice()}:null,frameLimit:cadence.mode,targetHz:cadence.selected,output:{requested:outputChoice,mode:telemetry.output?.mode??'sdr'},xr:xrDisplay},settings:prefs,caption:now()<captionUntil?caption:'',...saveView,otherSaves,persistence,opening:loads.model(),progress:progress?.model(phase==='replay')??{mode:'none'},touch:navigator.maxTouchPoints>0,
    // A page cannot close its own tab, so a menu hides the entry.
    quit:{supported:false,requested:false}}
 const shape=eyes?headsetShape(eyes.size):view
 const uiPacket={model,viewport:view.viewport,timeMs:time,events:ui,...(diegeticOn&&xrDiegeticAnchor&&{diegetic:xrDiegeticAnchor})}
 const lookPreview=state.look?controls?.lookPreview:undefined
 const xrHands=buildXrHandsPreview(eyes?.meta?.inputs,xrHandActors)
 const args={width:shape.width,height:shape.height,resolveWidth:shape.resolveWidth,resolveHeight:shape.resolveHeight,scale:view.scale,elapsed:state.elapsed,
    ...(state.game&&{liveIntervalMs:ms}),
    speed:state.speed,cut,time:time*.001,sequence,menu,...(menu&&presentation.openingMotion===false&&{resting:true}),
    // Behind the curtain all goes into the first view. Only the maps that a
    // project marks go before it.
    ...(!playable&&firstView&&!(loading&&startupGate.waiting)?{curtain:true}:{deferDetail:!playable&&!loading,earlyOnly:loading}),
    interface:uiPacket,...(loads.now&&{opening:true}),
    shadowCacheMiB:shadowLimit,antiAliasing:eyes?'tsr':antiAliasing,reportDisplay,
    ...(shading&&{shading}),
    ...(lookPreview&&{lookPreview}),
    ...(xrHands&&{xrHands}),
    ...(compiled.clusterErrorScale!==null&&{clusterErrorScale:compiled.clusterErrorScale}),
    input:activeInput,pulse,camera:menu?menuCamera:camera,reducedMotion:settings.reducedMotion,...(eyes&&{stereo:eyes.eyes})}
 if(phase==='replay'){
   args.stopAtTick=replayUntil
   if(fixedReplay)args.measurePasses=true
   if(fixedReplay&&state.elapsed>0){
     // A level can otherwise hand a due tick to the next draw. Each fixed
     // picture is a stop boundary, including the penultimate picture.
     args.elapsed=1/60
     args.stopAtTick=Math.min(replayUntil,tick+1)
     if(args.stopAtTick===replayUntil)args.auditReplay=true
   }
 }
 send('frame',args);cut=false;reportDisplay=false
 return sequence
}
// The worker draws at the headset layer's size, within the texture limit,
// and resolves the scene within a budget like the page's.
function headsetShape([w,h]){
 return sceneSize(w,h,1,profile,'auto',undefined,true)
}
function settleStereo(sequence,image){
 if(stereoWait&&stereoWait.sequence===sequence){stereoWait.resolve(image||null);stereoWait=null}
 else image?.close()
}
// Open an immersive session. Browsers require a user gesture, so call it from
// an input handler or the `xr` platform command of a button. Sessions stay open
// across menu, play, pause and result phases via the diegetic 3D headset panel.
export async function enterXR(options={}){
 if(stereo||xr.starting)return xr
 if(options.diegetic&&typeof options.diegetic==='object')Object.assign(xrDiegeticConfig,options.diegetic)
 if(options.comfort&&typeof options.comfort==='object')Object.assign(xrComfort,options.comfort)
 if(Array.isArray(options.hands))xrHandActors=options.hands
 const session=new Stereo({
   render:(eyes,size,time,meta)=>{
     const sent=step(time,{eyes,size,meta})
     return sent?new Promise(resolve=>{stereoWait={sequence:sent,resolve}}):null
   },
   onRecenter:head=>{
     if(diegeticActive())xrDiegeticAnchor=anchorDiegetic(head,xrDiegeticConfig,view.viewport.size)
   },
   onEnd:()=>{
     stereo=null;cut=true;previous=0
     xrDiegeticAnchor=null;xrHandActors=[];xrClearPending=true
     haptics.attachXR(null)
     xrInput.detach(input)
     stereoWait?.resolve(null);stereoWait=null
     xr={...xr,active:false,last:session.inspect()}
   }})
 try{
   if(!ready)throw Error('The player is not ready for a headset session.')
   // The page keeps drawing while the browser asks the player for consent.
   xr={...xr,starting:true,pendingGesture:false}
   xrPendingGesture=null
   await session.start(navigator.xr,options)
   stereo=session;cut=true;previous=0;xrDiegeticAnchor=null
   haptics.attachXR(session)
   xr={...xr,starting:false,active:true,space:session.spaceType,error:undefined}
 }catch(e){
   xr={...xr,starting:false,active:false,error:e.message}
   throw e
 }
 return xr
}
export async function exitXR(){xrPendingGesture=null;await stereo?.stop()}
export function recenterXR(){return stereo?.recenter()??null}
export function setXRHands(actors){xrHandActors=Array.isArray(actors)?actors:[]}
export function displayControl(){
 return {
   read(){
     return {
       ...windowDisplay(),
       ...graphicsDisplay(),
       profile,
       quality:qualityChoice,
       qualityModes:QUALITY_MODES,
       resolution:resolution.mode,
       scale:view?.scale,
       relief:resolution.relief.active?{tier:resolution.relief.tier,label:resolution.relief.label,disabled:resolution.relief.disabled.slice()}:null,
       frameLimit:cadence.mode,
       targetHz:cadence.selected,
       output:{requested:outputChoice,mode:telemetry.output?.mode??'sdr'},
       shadowCacheMiB:shadowLimit,
       vsync:'on',
       vsyncModes:['on'],
       ready,
       busy,
     }
   },
   apply(patch,{persist=false}={}){
     if(!patch||typeof patch!=='object'||Array.isArray(patch))throw Error('Expected a display settings object')
     if(!renderFeatures.spatial)throw Error('Spatial graphics settings unavailable')
     const applied=[]
     let reconnected=false
     const resetAll=patch.resetAll===true
     const gfxKeys=Object.keys(GRAPHICS_OPTIONS)
     const gfxPatch={}
     if(patch.reset===true||resetAll)gfxPatch.reset=true
     for(const k of gfxKeys)if(patch[k]!==undefined)gfxPatch[k]=patch[k]
     // Validate graphics patch first before mutating display state.
     if(Object.keys(gfxPatch).length){
       const probe=new GraphicsSettings(graphicsSettings.model())
       probe.applyPatch(gfxPatch)
       // What reopens the renderer below shall know them.
       graphicsSettings.applyPatch(gfxPatch)
       saveGraphics(persist)
       reportDisplay=true
     }
     if(resetAll){
       if(patch.quality===undefined){
         const r=setQuality('auto',persist,true)
         if(r.reconnected)reconnected=true
         applied.push('quality')
       }
       if(patch.outputResolution===undefined&&setGraphics('outputResolution','auto',persist))applied.push('outputResolution')
       if(patch.antiAliasing===undefined&&setGraphics('antiAliasing','tsr',persist))applied.push('antiAliasing')
       if(patch.resolution===undefined&&resolution.configure(displayPreferences({}).resolution,currentFrame())){
         view.scale=resolution.scale;reportDisplay=true
         if(persist)try{localStorage.removeItem('game.renderer.resolution')}catch{}
         applied.push('resolution')
       }
       if(patch.frameLimit===undefined&&cadence.configure('auto',currentFrame())){
         if(persist)try{localStorage.setItem('game.renderer.cadence','auto')}catch{}
         applied.push('frameLimit')
       }
       if(patch.shadowCacheMiB===undefined&&setShadowCacheBudget('auto',persist))applied.push('shadowCacheMiB')
       if(patch.output===undefined&&outputChoice!=='auto'){
         const prev=outputChoice
         if(persist)storeOutput('auto')
         outputChoice='auto';busy=true;reconnected=true
         const opts={...outputOptions(),output:'auto'}
         send('output',{output:opts})
         if(prev!=='auto')applied.push('output')
       }
     }
     if(patch.quality!==undefined){
       if(!QUALITY_MODES.includes(patch.quality))throw Error('Expected quality auto, mobile, compact, standard, high or ultra')
       const keep=patch.keepOverrides===true||Object.keys(gfxPatch).length>0
       const r=setQuality(patch.quality,persist,keep)
       if(!r.ok)throw Error('Invalid quality mode')
       if(r.reconnected)reconnected=true
       applied.push('quality')
     }
     if(patch.outputResolution!==undefined){
       const choices=graphicsDisplay().outputResolutions||[]
       if(!choices.includes(patch.outputResolution))throw Error('Output resolution unavailable: '+patch.outputResolution)
       setGraphics('outputResolution',patch.outputResolution,persist)
       applied.push('outputResolution')
     }
     if(patch.antiAliasing!==undefined){
       const choices=graphicsDisplay().antiAliasingModes||[]
       if(!choices.includes(patch.antiAliasing))throw Error('Anti-aliasing mode unavailable: '+patch.antiAliasing)
       setGraphics('antiAliasing',patch.antiAliasing,persist)
       applied.push('antiAliasing')
     }
     if(patch.resolution!==undefined){
       if(!resolution.configure(patch.resolution,currentFrame()))throw Error('Expected resolution "auto" or a scale between 0.46 and 2')
       view.scale=resolution.scale
       reportDisplay=true
       if(persist)try{localStorage.setItem('game.renderer.resolution',String(patch.resolution))}catch{}
       applied.push('resolution')
     }
     if(patch.frameLimit!==undefined){
       if(!cadence.configure(patch.frameLimit,currentFrame()))throw Error('Expected frameLimit auto, 30, 40, 60, 90, 120, 144, 165, 240 or 360')
       if(persist)try{localStorage.setItem('game.renderer.cadence',String(patch.frameLimit))}catch{}
       applied.push('frameLimit')
     }
     if(patch.shadowCacheMiB!==undefined){
       if(!setShadowCacheBudget(patch.shadowCacheMiB,persist))throw Error('Expected shadowCacheMiB auto or a whole MiB value')
       reportDisplay=true
       applied.push('shadowCacheMiB')
     }
     if(patch.output!==undefined){
       if(!['auto','sdr','hdr'].includes(patch.output))throw Error('Expected output auto, sdr or hdr')
       if(persist)storeOutput(patch.output)
       if(patch.output!==outputChoice){
         outputChoice=patch.output
         const opts={...outputOptions(),output:outputChoice}
         busy=true;reconnected=true
         send('output',{output:opts})
       }
       applied.push('output')
     }
     if(patch.vsync!==undefined&&patch.vsync!=='on'){
       throw Error('VSync is controlled by the browser (only "on" is supported)')
     }
     for(const k of Object.keys(gfxPatch))applied.push(k)
     if(!reconnected&&followTraces())reconnected=true
     return {applied,reconnected,display:this.read()}
   }
 }
}
export function inspect(){
 const frames=intervals.slice().sort((a,b)=>a-b)
 const pct=p=>frames[Math.floor(p*frames.length)]||0
 return {game:game?.id,build,phase:document.body.dataset.phase,tick,hud,errors:[...errors],failure:lastError,
    display:{...windowDisplay(),...graphicsDisplay(),profile,quality:qualityChoice,resolution:resolution.mode,scale:view?.scale,frameLimit:cadence.mode,targetHz:cadence.selected,output:{requested:outputChoice,mode:telemetry.output?.mode??'sdr'}},
    ...(loads.now?.fromTick&&{opening:{fromTick:loads.now.fromTick,completed:loads.now.tick??0,total:loads.now.ticks}}),
    ...(startupGate&&{startup:{...startupGate.status}}),
    ...(firstView&&{firstView:{...firstView.status}}),
    persistence,progress:progress?.progress.status,metrics:{load:latestMetrics,shadowCacheMiB:shadowLimit,resolution:resolution.report(),qualityRelief:resolution.relief.report(),cadence:cadence.report(),graphics:telemetry,recoveries:recoveries.slice(),levels:levelMetrics.slice(),frameMs:{p50:pct(.5),p95:pct(.95),count:frames.length},frames:sequence,presented:presented.at(-1)},
    camera:phase==='menu'||phase==='loading'?menuCamera:cameraArm?.resolved||camera||hud?.play?.camera,
    ...(cameraArm&&phase!=='menu'&&{cameraArm}),
    xr:{...xr,pendingGesture:!!xrPendingGesture,diegetic:xrDiegeticAnchor,comfort:{...xrComfort},pointer:xrInput.lastPointer,...(stereo&&{session:stereo.inspect()})},
    ui:{backend:'wgpu',focus:feedback.focus,stack:feedback.stack,digest:feedback.digest,semantics},
    audio:audio?.inspect(),input:{...controls,...bindingState,cursor:cursor.read(),fingers:rules?JSON.parse(rules.inspectFingers()):[],padConnected:!!pads?.connected,pads:pads?.inspect(),haptics:haptics?.inspect(),trace:actionTrace.slice(),devices:deviceTrace.slice(),levels:lastInput,dropped:input?.dropped??0,active:phase==='playing'}}
}
try{
 const unsupported=webgpuIssue(surface)
 if(unsupported)throw unsupported
 const canvas=surface.transferControlToOffscreen()
 worker=new Worker(new URL('./runtime.mjs',import.meta.url),{type:'module'})
 worker.addEventListener('message',afterRules(receive,fatal,bindings=>connectDisplay(bindings)))
 worker.addEventListener('error',e=>fatal(e.message||'Runtime stopped'))
 headsetSupport().then(s=>{xr={...xr,supported:s.immersive,binding:s.webgpuBinding}})
 send('init',{canvas,renews:true,build,world,displayInputs,renderer:outputOptions(),simulationThreads:simulationThreads()},[canvas])
 // Moving to a display with another range changes what auto presents.
 watchRange(output=>{if(output.output==='auto'&&ready){busy=true;send('output',{output})}})
 requestAnimationFrame(loop)
}catch(e){fatal(e)}
