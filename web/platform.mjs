// Browser adapters only. The portable engine tree owns focus, hit testing,
// layout, typography, animation, semantic actions and all visible game UI.
import {PadHub,Haptics,ActionQueue,PlayCursor,XrInput,afterRules,keyFlags,pointerFlags,systemKey} from './input.mjs'
import {Mixer,audioConfig} from './audio.mjs'
import {Saves,States,Loading,told} from './storage.mjs'
import {Progress,Keeper} from './progress.mjs'
import {connectDisplay,Resolution,Cadence,GraphicsSettings,GRAPHICS_OPTIONS,QUALITY_MODES,shadowCacheBudget,sceneSize,outputPreference,ANTI_ALIASING_MODES} from './resolution.mjs'
import {phone,webgpuIssue,failureText,watchViewport,outputOptions,storeOutput,watchRange} from './support.mjs'
import {Stereo,support as headsetSupport,anchorDiegetic,buildXrHandsPreview} from './xr.mjs'
const byId=s=>document.getElementById(s)
const surface=byId('world'),startup=byId('startup'),mirror=byId('semantics')
const loadingText=startup.textContent
const entry=document.querySelector('textarea'),build=document.querySelector('meta[name=build]').content
const prefs={sound:true,volume:.76,ambient:.78,music:.55,effects:.94,ui:.7,dialogue:1,captions:true}
function preference(key){
  try{return localStorage.getItem(key)}catch{return null}
}
const preferred=preference('game.renderer.profile')
const resolveProfile=choice=>['mobile','compact','standard','high','ultra'].includes(choice)?choice:phone()?'mobile':innerWidth<740||navigator.hardwareConcurrency<=4?'compact':'standard'
let qualityChoice=['auto','mobile','compact','standard','high','ultra'].includes(preferred)?preferred:'auto'
let profile=resolveProfile(qualityChoice)
const resolution=new Resolution(profile,Number(preference('game.renderer.resolution')))
let outputResolution=outputPreference(preference('game.renderer.outputResolution'))
const savedAA=preference('game.renderer.antiAliasing')
let antiAliasing=ANTI_ALIASING_MODES.includes(savedAA)?savedAA:'tsr'
let renderFeatures={},reportDisplay=false
const shadowKey='game.renderer.shadowCacheMiB'
let shadowLimit=shadowCacheBudget(preference(shadowKey))??'auto'
const graphicsKey='game.renderer.graphics'
const graphicsSettings=GraphicsSettings.fromStored(preference(graphicsKey))
export function setShadowCacheBudget(value,persist=true){
  const next=shadowCacheBudget(value)
  if(next===undefined)return false
  shadowLimit=next
  if(persist)try{localStorage.setItem(shadowKey,String(next))}catch{}
  return true
}
const currentFrame=()=>presented.at(-1)?.frame??0
const cadence=new Cadence(profile,Number(preference('game.renderer.cadence')))
let outputChoice=outputOptions().output
function resetPresentation(frame=currentFrame()){resolution.reset(frame);cadence.reset(frame)}
let worker,game,hud,ready=false,busy=false,tick=0,sequence=0,frame,phase='menu',camera,menuCamera,view
let cameraArm
let presentation={},controls={},cameras={},baseCamera,previousMode='playing',replayUntil=0,lastSaved,slotAvailable=false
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
function openDevices(){
  input=new ActionQueue((source,binding,down,value)=>{
    device({source,kind:down?'down':'up',binding:binding.ref,action:binding.id,value,owner:'game'})
  })
  rules=input.rules;pads=new PadHub(input);haptics=new Haptics(pads)
  haptics.enabled=preference('game.input.haptics')!=='off'
}
// A finger that lands on an interactive part of the game's interface does not
// turn the view.
const onControl=(x,y)=>semantics.some(({interactive,disabled,bounds:b})=>interactive&&!disabled&&b&&
  x>=b.x&&y>=b.y&&x<b.x+b.width&&y<b.y+b.height)
let bindingState={mode:'default'},focused=true
// A WebXR session, while one is open. Its frames replace the page's.
let stereo=null,stereoWait=null,xr={supported:false,active:false}
let xrDiegeticConfig={mode:'auto',distance:1.5,width:1.5,curvatureRadius:2.0,segments:8,depth:'always',twoSided:true,follow:'anchor'}
let xrDiegeticAnchor=null
let xrHandActors=[]
let xrComfort={snapTurn:false,snapAngleDeg:30,snapDeadzone:0.65,snapCooldownMs:250}
let xrPendingGesture=null,xrClearPending=false
const xrTriggerNodes=new Set()
const xrButtonAt=(x,y)=>semantics.find(({id,interactive,disabled,xr:xrAttr,bounds:b})=>interactive&&!disabled&&b&&
  (xrAttr==='enter'||xrTriggerNodes.has(id))&&x>=b.x&&y>=b.y&&x<b.x+b.width&&y<b.y+b.height)
function diegeticActive(){
  if(!stereo)return false
  if(xrDiegeticConfig.mode==='off')return false
  if(xrDiegeticConfig.mode==='always')return true
  return phase!=='playing'||!!feedback.modal||!!feedback.editing
}
function consumeXrGesture(e){
  if(!e?.isTrusted||!ready)return
  if(xrPendingGesture){
    const pending=xrPendingGesture
    xrPendingGesture=null
    xr={...xr,pendingGesture:false}
    if(now()-pending.armedAt<5000){
      enterXR(pending.options).catch(()=>{})
      return
    }
  }
  if(stereo||xr.starting||!xr.supported)return
  if(e.type==='pointerup'&&xrButtonAt(e.clientX,e.clientY)){
    enterXR().catch(()=>{})
  }else if(e.type==='keydown'&&(e.code==='Enter'||e.code==='Space')){
    const focusedNode=semantics.find(n=>n.id===feedback.focus&&n.interactive&&!n.disabled)
    if(focusedNode&&(focusedNode.xr==='enter'||xrTriggerNodes.has(focusedNode.id))){
      enterXR().catch(()=>{})
    }
  }
}
const actionTrace=[],deviceTrace=[]
let sentControls='',cursorDefault='visible',cursorPreference
let releasedAt=-Infinity
const cursor=new PlayCursor(surface,{
  lost(){
    releasedAt=performance.now()
    if(phase==='playing'){events.length=0;change('paused')}
  },
  report:state=>device({source:'mouse',kind:'cursor',owner:'platform',...state})
})
function inGame(){return ready&&phase==='playing'&&focused&&!document.hidden&&!loads.now&&!feedback.modal&&!feedback.editing&&!bindingState.listening}
function cursorSync(){cursor.sync(inGame())}
const now=()=>performance.now()
const send=(op,fields={},buffers)=>worker.postMessage({op,...fields},buffers||[])
// Keep only the last batch in the Performance timeline. A passive observer
// can collect longer traces without a development endpoint or a readback.
let timings=[],lastDisplay=0,firstMenuAt
let startupGate,playable=false
// The portable loading screen runs on the opening camera, with no gameplay
// ticks. Its clock begins on the first presented frame, after pipeline setup.
function materialGate(config,initial){
  if(config?.waitForEarlyMaterials!==true||!initial)return
  const limit=Number.isFinite(config.timeoutMs)?Math.min(60000,Math.max(100,config.timeoutMs)):12000
  let first
  return {
    status:{...initial,elapsedMs:0,timedOut:false},
    get waiting(){
      const {ready,total,failed=0,timedOut}=this.status
      return !timedOut&&ready+failed<total
    },
    update(counts,arrival){
      first??=arrival
      this.status={...counts,elapsedMs:arrival-first,timedOut:false}
      this.status.timedOut=this.waiting&&this.status.elapsedMs>=limit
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
    return {ok:true,reconnected:false}
  }
  profile=next
  resolution.retarget(profile,currentFrame())
  if(typeof cadence==='object'&&cadence?.retarget)cadence.retarget(profile,currentFrame())
  view=size()
  reportDisplay=true
  if(typeof send==='function'){
    busy=true
    send('quality',{quality:profile})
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
   controls=mapping;axes=controls.bindings;if(rules.bind(JSON.stringify(mapping)))haptics.stop();input.report();resetInput()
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
  if(windowPending)return
  const {windowMode,windowModes}=windowDisplay()
  if(!windowModes.includes(mode)){windowError='Window mode unavailable';return}
  windowError=null
  if(mode===windowMode)return
  if(!list?.some(event=>windowGestures.delete(event))||navigator.userActivation?.isActive===false||document.hidden||!focused){
    windowError='Use a click or key press'
    return
  }
  windowPending=true
  try{
    // Request the whole game, including the accessibility mirror and editor.
    if(mode==='fullscreen')await document.documentElement.requestFullscreen()
    else await document.exitFullscreen()
  }catch{
    windowError='Fullscreen request denied'
  }finally{
    windowPending=false
  }
}
function route(event,gesture){
  if(!ready||(startupGate&&!playable))return
  if(events.length>=100){if(event.type==='pointermove')return;events.shift()}
  if(event.type==='pointermove'&&events.at(-1)?.type==='pointermove'&&events.at(-1).id===event.id)events.pop()
  const routed={source:'device',...event}
  if(gesture?.isTrusted)windowGestures.add(routed)
  events.push(routed)
}
function change(next){
  if(phase!==next){if(next!=='playing'){cursor.release();haptics?.stop()}
    // Keep any open WebXR session alive across pause, menu and result phases;
    // re-anchor the diegetic 3D headset panel when entering an interactive UI phase.
    if(stereo)xrDiegeticAnchor=null
    resetPresentation();bindingState.listening=null;if(next==='paused')previousMode=phase;phase=next;audio?.scene(phase,tick)
    // Start clears the old run before posting its asynchronous reset. Keep
    // data sent after that command, or by a paused menu, until a tick commits.
    // Held controls, one-shot actions and look deltas always reset.
    if(next!=='playing')rules.clearMenu()
    resetInput()
    cut=true;previous=0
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
    const ctx=quietOutput=new AudioContext({latencyHint:'interactive',sinkId:{type:'none'}})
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
        audio.stop();audio.ctx=null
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
let composing=false,justCommitted=null,lastEditor=''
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
  if(editor!==lastEditor){composing=false;justCommitted=null;entry.value='';lastEditor=editor}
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
// Another version's save may fit. Only opening it shows that.
function older(){return otherSaves.find(s=>s.slot==='local'&&s.refused===false)}
function storageKey(name){return 'game.'+game.id+'.'+(name||'local')}
function download(name){
  try{
    const data=saves.recording(name)
    const a=document.createElement('a')
    a.download=game.id+'-'+JSON.parse(data).ticks+'.recording.json'
    a.href=URL.createObjectURL(new Blob([data],{type:'application/json'}))
    a.click()
    setTimeout(()=>URL.revokeObjectURL(a.href),30000)
  }catch(e){persistence={...persistence,error:e.message}}
}
function restore(item,mode,external=false,slot=''){
  const load=item&&loads.begin(mode,slot,item,external)
  if(!load)return
  // A load initiated in the menu may still carry its trusted click. An
  // active surface must relinquish ownership before replacing the world.
  if(mode!=='load'||cursor.active)cursor.release()
  persistence.error=null
  const restoredView={nextId:item.nextId,camera:mode==='load'?item.camera:undefined,external}
  const open=state=>{
    if(loads.now!==load)return
    send('restore',{id:mode,request:load.request,record:item.record,state,rewind:mode==='replay',restoredView,
      interface:mode==='load'&&item.build===build?item.interface:undefined})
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
function importRecording(replay){
  const picker=document.createElement('input')
  picker.type='file';picker.accept='application/json,.json'
  picker.onchange=async()=>{
    const file=picker.files[0]
    if(!file)return
    try{
       if(file.size>128*1024*1024)throw Error('Recording must be under 128 MiB.')
       restore(saves.importRecording(await file.text()),replay?'replay':'load',true)
    }catch(e){persistence={...persistence,error:e.message}}
  }
  picker.click()
}
// Keep the host's choice outside fixed-step code. Saves and replays carry
// the same numeric seed as an explicit start, even after a page reload.
let launchSeed
function startSeed(value){
  if(value!=='session')return value??game.seed
  return launchSeed??=Math.max(1,crypto.getRandomValues(new Uint32Array(1))[0])
}
function command(c,list){
  if(c.kind==='input'){rules.menuInput(c.name,JSON.stringify(c.value??null));return}
  if(c.kind==='event'){rules.menuEvent(JSON.stringify(c.event??null));return}
  if(c.kind!=='platform')return
  const d=c.data||{}
  switch(c.name){
    case 'start':case 'restart':
      leaveSave()
      cursor.set(cursorPreference||cursorDefault)
      rules.clearMenu();resetInput();events.length=0;camera=d.camera?cameras[d.camera]:baseCamera;speed=1;nextId=1
      send('reset',{id:'start',seed:startSeed(d.seed),seat:d.seat??(c.name==='restart'?hud.seat:0)});progress.start();break
    case 'pause':if(phase==='playing'||phase==='replay')change('paused');break
    case 'resume':if(phase==='paused')change(previousMode==='replay'&&tick<replayUntil?'replay':'playing');break
    case 'menu':leaveSave();send('reset',{id:'menu',seed:game.seed,seat:0});progress.start();break
    case 'quit':sample(errors,'Quit is not available in a browser',24);break
    case 'speed':speed=Math.min(16,Math.max(.1,+d.rate||1));break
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
      const mode=d.mode==='default'?cursorDefault:d.mode
      if(d.untilRelease!==undefined){
        if(mode!=='captured'||d.persist||!Number.isInteger(d.untilRelease)||d.untilRelease<0||d.untilRelease>4){
          sample(errors,'Expected temporary mouse capture with button 0 through 4',24)
        }else if(inGame())cursor.drag(d.untilRelease)
        break
      }
      const leavingLock=cursor.locked&&mode!=='captured'
      if(!cursor.set(mode)){sample(errors,'Expected visible, hidden, captured or default cursor',24);break}
      if(leavingLock)resetInput()
      if(d.persist===true){
        cursorPreference=d.mode==='default'?null:mode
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
    case 'save':if(!loads.hold('save',{id:d.slot||'local'}))send('save',{id:d.slot||'local'});break
    case 'load':case 'replay':restore(saves.openable(d.slot||'local'),c.name,false,d.slot||'local');break
    case 'cancelLoad':leaveSave();break
    case 'exportRecording':download(d.slot||'local');break
    case 'importRecording':importRecording(d.replay===true);break
    case 'seek':if(!loads.hold('seek',{tick:d.tick,id:'seek'}))send('seek',{tick:d.tick,id:'seek'});break
    case 'rebind':
      rules.clearCapture()
      if(d.listen&&axes.some(b=>b.ref===d.ref)){
         resetInput()
         bindingState={...bindingState,listening:d.ref,error:null};break
      }
      bindingState.listening=null
      if(d.reset||d.remap||(d.ref&&d.key!==undefined))send('rebind',{reset:d.reset,remap:d.remap,ref:d.ref,key:d.key})
      else bindingState={...bindingState,error:'Expected a binding reference and key'}
      break
    case 'axis':{
       if(!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,95}$/.test(d.name))break
       const level=Math.max(-1,Math.min(1,+d.value||0))
       rules.axis(d.name,level);input.report()
       break
    }
    case 'camera':{
       const lens=d.id?cameras[d.id]:d.lens
       if(lens){
          const near=lens.nearMeters??0.07,far=lens.farMeters??490
          if(![lens.eye,lens.target].every(a=>Array.isArray(a)&&a.length===3&&a.every(Number.isFinite))||
             Math.hypot(...lens.target.map((x,i)=>x-lens.eye[i]))<1e-4||!(lens.fov>=5&&lens.fov<=155)||
             !(typeof near==='number'&&typeof far==='number'&&Number.isFinite(near)&&Number.isFinite(far)&&near>=0.001&&far<=1e7&&far>=near*1.0001)){
             sample(errors,'Invalid camera lens',24);break
          }
          const {eye,target,fov,focus=0,roll=0,grade,optics,nearMeters,farMeters}=lens
          camera={eye,target,fov,focus,roll,grade,optics}
          if(nearMeters!==undefined)camera.nearMeters=nearMeters
          if(farMeters!==undefined)camera.farMeters=farMeters
          if(lens.arm)camera.arm=lens.arm
       }else camera=baseCamera
       cut=!!d.cut;break
    }
    case 'xr':
       if(d.exit){xrPendingGesture=null;stereo?.stop().catch(e=>{xr={...xr,error:e.message}})}
       else if(d.recenter){recenterXR()}
       else if(d.snapTurn){stereo?.snapTurn(d.snapTurn,(Number(d.angleDeg??xrComfort.snapAngleDeg)||30)*Math.PI/180)}
       else{
         if(d.diegetic&&typeof d.diegetic==='object'){Object.assign(xrDiegeticConfig,d.diegetic);xrDiegeticAnchor=null}
         if(d.comfort&&typeof d.comfort==='object')Object.assign(xrComfort,d.comfort)
         if(Array.isArray(d.hands))xrHandActors=d.hands
         if(d.diegetic||d.comfort||Array.isArray(d.hands)){if(!d.enter&&stereo)break}
         if(feedback.focus)xrTriggerNodes.add(feedback.focus)
         if(!stereo&&!xr.starting){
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
    default:sample(errors,'Unknown platform command '+c.name,24)
  }
}
function pollDevices(xrMeta,time,diegeticOn){
   // Every connected controller is polled. An unfocused page sees none,
   // which releases whatever they held.
   let list=[]
   if(focused)try{list=[...(navigator.getGamepads?.()||[])]}catch{}
   const menu=phase!=='playing'||loads.now||feedback.modal||feedback.editing
   pads.read(list,!!menu,route)
   const uiActive=!!xrMeta&&(diegeticOn||(xrMeta.inputs?.count||0)>0)
   const xrSample=xrInput.poll(xrMeta,controls,{
     menu:!!menu,uiActive,time,comfort:xrComfort,
     onSnapTurn:(dir,angle)=>stereo?.snapTurn(dir,angle),
   },input,route)
   for(const k in xrSample.analog)rules.raise(k,xrSample.analog[k])
   const sampled=rules.sample(phase==='playing'&&!loads.now,!!menu,focused,cursor.locked,cursor.locked&&inGame())
   let {values={},pulse}=sampled?JSON.parse(sampled):{}
   if(phase==='playing'&&!loads.now){
     if(xrSample.xr){values.xr=xrSample.xr;xrClearPending=false}
     else if(xrClearPending){values.xr=null}
     if(xrSample.pulse)pulse={...pulse,...xrSample.pulse}
   }
   return {values,pulse}
}
function actions(){
  const capture=(e,down,code=e.code)=>{
     const key=input.capture(e,down,code)
     if(key===undefined)return
     const ref=bindingState.listening
     bindingState.listening=null
     if(key!=='Escape')send('rebind',{ref,key:key==='Backspace'?null:key})
  }
  addEventListener('keydown',e=>{
     sound()
     if(e.isComposing||composing||!ready)return
     if(bindingState.listening){
        if(!systemKey(e))e.preventDefault()
        if(!e.repeat)capture(e,true)
        return
     }
     if(feedback.editing&&lastEditor){
       const chord=e.metaKey||e.ctrlKey
       const select=chord&&!e.altKey&&e.code==='KeyA'
       const movement=['ArrowLeft','ArrowRight','ArrowUp','ArrowDown','Home','End','PageUp','PageDown','Backspace','Delete'].includes(e.code)
       // Control+Enter submits a multi-line field. Plain Enter breaks the line.
       const submit=chord&&e.code==='Enter'
       if(select||movement||submit){
         e.preventDefault()
         // Rust reads `control` as "by word", or "whole document" with
         // Home and End. Option is the word key on a Mac, and Command with
         // an arrow goes to the end of the line or of the text.
         let key=e.code,control=e.ctrlKey||e.altKey||e.metaKey
         const edge={ArrowLeft:['Home',false],ArrowRight:['End',false],ArrowUp:['Home',true],ArrowDown:['End',true]}[e.code]
         if(e.metaKey&&edge)[key,control]=edge
         route({type:'key',key,node:lastEditor,...keyFlags(e),control})
         return
       }
     }
     // Modified bindings can observe the press. Keep system shortcuts
     // available and do not route unrelated ones into menus or gameplay.
     const subtick=inGame()&&!e.repeat&&lastTickTimeMs!==null?Math.max(0,Math.min(0.999,((e.timeStamp||now())-lastTickTimeMs)/(1000/60))):undefined
     if(subtick!==undefined)rules?.setSubtick?.(subtick)
     const bound=inGame()&&input.keyDown(e)
     if(subtick!==undefined)rules?.setSubtick?.(undefined)
     const popup=e.altKey&&!e.metaKey&&!e.ctrlKey&&!feedback.editing&&(e.code==='ArrowDown'||e.code==='ArrowUp')
     if(systemKey(e)&&!popup&&!/^(Control|Alt|Meta|Shift)(Left|Right)$/.test(e.code))return
     if(e.code==='Escape'&&cursor.locked){
       e.preventDefault();events.length=0;change('paused');return
     }
     if(e.code==='Escape'&&now()-releasedAt<150)return
     if(!feedback.editing){cursor.arm(e);consumeXrGesture(e)}
     if(feedback.editing&&e.key.length===1)return
     if(e.code==='Tab'||e.code==='Space'||e.code.startsWith('Arrow')||e.code==='Enter'||e.code==='Backspace')e.preventDefault()
     if(e.repeat||bound)return
     // The typed character lets a select or list find an entry by name
     // on any keyboard layout.
     route({type:'key',key:e.code,...keyFlags(e),
       text:!feedback.editing&&e.key.length===1&&e.key!==' '?e.key:undefined},e.code==='Escape'?null:e)
  })
  addEventListener('keyup',e=>{
     if(input)input.keyUp(e)
     if(bindingState.listening)capture(e,false)
  })
  entry.addEventListener('input',e=>{
    if(e.isComposing||composing||!lastEditor)return
    if(justCommitted!==null&&e.data===justCommitted){justCommitted=null;return}
    if(e.inputType==='deleteContentBackward')route({type:'key',key:'Backspace',node:lastEditor})
    else if(e.inputType==='deleteContentForward'||e.inputType==='deleteByCut')route({type:'key',key:'Delete',node:lastEditor})
    else if(e.inputType==='insertLineBreak')route({type:'key',key:'Enter',node:lastEditor})
    else if(e.data)route({type:'text',text:e.data,node:lastEditor})
  })
  // A textarea reports a paste without its text, so read the clipboard here.
  entry.addEventListener('paste',e=>{
    e.preventDefault()
    const text=e.clipboardData?.getData('text/plain')
    if(text&&lastEditor&&!composing)route({type:'paste',text,node:lastEditor})
  })
  entry.addEventListener('compositionstart',()=>{composing=!!lastEditor;justCommitted=null})
  entry.addEventListener('compositionupdate',e=>{
    if(composing)route({type:'composition',text:e.data,node:lastEditor})
  })
  entry.addEventListener('compositionend',e=>{
    if(!composing)return
    composing=false;justCommitted=e.data
    route({type:'compositionend',text:e.data,node:lastEditor})
    setTimeout(()=>{justCommitted=null},0)
  })
  surface.addEventListener('contextmenu',e=>e.preventDefault())
  surface.addEventListener('wheel',e=>{e.preventDefault();route({type:'wheel',x:e.clientX,y:e.clientY,delta:e.deltaY,...pointerFlags(e)})},{passive:false})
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
    if(name==='mousedown'){
      sound()
      if(lastTickTimeMs!==null)rules?.setSubtick?.(Math.max(0,Math.min(0.999,((e.timeStamp||now())-lastTickTimeMs)/(1000/60))))
    }
    input.button(e.button,undefined,name==='mousedown',input.modifiers(e))
    if(name==='mousedown')rules?.setSubtick?.(undefined)
  })
  let press={t:-1e9,x:0,y:0,button:-1,count:0}
  function point(e){
     const {clientX:x,clientY:y,button,pointerType:device,type}=e
     if(device==='mouse'&&cursor.locked)return
     cursor.press?.(e)
     let clicks
     if(type==='pointerdown'){
       if(bindingState.listening&&device==='mouse'&&(e.shiftKey||systemKey(e))){
         e.preventDefault()
         capture(e,true,'Mouse'+button)
         return
       }
       cursor.arm(e)
       try{surface.setPointerCapture(e.pointerId)}catch{}
       if(device==='touch')rules?.land(e.pointerId,x,y,onControl(x,y))
       sound()
       // Second and third presses in place select a word and a line.
       const t=now(),again=t-press.t<450&&press.button===button&&Math.hypot(x-press.x,y-press.y)<6
       press={t,x,y,button,count:again?press.count%3+1:1}
       clicks=press.count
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
    composing=false;justCommitted=null
    if(phase==='playing'&&(cursor.locked||cursor.pending))change('paused')
    cursor.release();haptics?.stop();focused=false;bindingState.listening=null;device({kind:'blur',owner:'platform'});resetInput();route({type:'cancel'})})
  addEventListener('focus',()=>{focused=true})
  // The next poll would notice too. Release a pulled controller's input now.
  addEventListener('gamepaddisconnected',e=>{device({kind:'disconnect',source:'pad',owner:'platform',index:e.gamepad?.index});if(pads?.drop(e.gamepad?.index)&&phase==='playing')change('paused')})
  addEventListener('gamepadconnected',e=>device({kind:'connect',source:'pad',owner:'platform',index:e.gamepad?.index}))
  watchViewport(()=>{resetPresentation();view=size()})
  document.addEventListener('fullscreenchange',()=>{
    windowError=null;cut=true;resetPresentation();view=size()
  })
  addEventListener('pagehide',()=>{cursor.release();closeQuietOutput();progress?.flush()})
  document.addEventListener('visibilitychange',()=>{
     previous=0
     loadUnseen()
     if(document.hidden){progress?.flush();cursor.release();haptics?.stop();bindingState.listening=null;resetInput();if(phase==='playing'||phase==='replay')change('paused');audio?.suspend()}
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
   if(phase==='playing'&&!feedback.modal){
     for(const [i,event] of list.entries()){
       if(event.type!=='pointerdown'&&event.type!=='pointerup')continue
       if(event.device?.startsWith('xr-'))continue
       const down=event.type==='pointerdown'
       if(down&&(!inGame()||packet.input?.[i]))continue
       input.button(event.button,event.device==='mouse'?undefined:String(event.id),down,event.modifiers??0)
     }
   }
   if(phase!=='loading')for(const c of packet.commands||[])command(c,list)
   cursorSync()
}
function receive({data:d}){
 switch(d.type){
   case 'world':{
      openDevices()
      game=d.game;hud=d.initial
      presentation=d.presentation||{}
      bind(d.mapping)
      cursorDefault=controls.cursor||'visible'
      cursorPreference=preference(storageKey('cursor-v1'))
      if(!cursor.set(cursorPreference||cursorDefault))cursor.set(cursorDefault)
      const stored=preference(storageKey('bindings-v1'))
      if(stored){
        try{send('rebind',{remap:JSON.parse(stored),loading:true})}
        catch{bindingState={mode:'default',error:'Saved controls could not be read'}}
      }
      for(const {id,components:c} of d.landmarks)if(c.Camera)cameras[id]={eye:c.Transform.translation,...c.Camera}
      menuCamera=cameras[presentation.openingCamera]||Object.values(cameras)[0]
      camera=baseCamera=cameras[presentation.camera]
      saves=new Saves(game.id,build,d.simulation)
      states=new States(saves)
      progress=new Keeper(new Progress(game.id,build),document=>send('progress',{document}))
      progress.start()
      const openable=saves.openable('local'),storedSave=openable?.from?null:openable
      otherSaves=saves.others()
      slotAvailable=!!storedSave
      if(storedSave){
        persistence={mode:'persistent',slot:'local',tick:storedSave.tick,generation:storedSave.generation,
          recovered:!!storedSave.recovered,legacy:!!storedSave.legacy}
        lastSaved=storedSave.tick
      }
      audio=new Mixer(audioConfig(game.play?.audio,presentation.audio),prefs,build,(str,ms)=>{caption=str;captionUntil=now()+(ms||2000)},d.audioModule,game.budgets)
      {const mixer=audio;mixer.graphLoad?.then(()=>{if(mixer.occlusion)send('acoustics',{config:mixer.occlusion})})}
      prepareOutput()
      break
   }
   case 'bindings':{
      bind(d.mapping)
      cursorDefault=controls.cursor||'visible'
      cursorPreference=preference(storageKey('cursor-v1'))
      if(!cursor.set(cursorPreference||cursorDefault))cursor.set(cursorDefault)
      try{
        if(!d.loading)localStorage.setItem(storageKey('bindings-v1'),JSON.stringify(d.remap))
        bindingState={mode:'persistent',remap:d.remap}
      }catch{bindingState={mode:'memory',remap:d.remap}}
      break
   }
   case 'bindingError':bindingState={...bindingState,error:d.reason};break
   case 'ready':
      renderFeatures=d.renderFeatures||{}
      startupGate=materialGate(presentation.startup,d.earlyMaterials)
      if(startupGate?.waiting)phase='loading'
      ready=true;latestMetrics=d.metrics;mark('game-load',{...d,seed:game?.seed})
      if(document.hidden)loadUnseen();break
   case 'recovered':
      if(recovering)sample(recoveries,{event:'recovered',tick:d.tick,frame:sequence,quality:d.quality},8)
      resetPresentation(0);recovering=false;ready=true;busy=false;cut=true;previous=0;break
   case 'recovering':
      recovering=true;sample(recoveries,{event:'lost',tick:d.tick,frame:sequence},8)
      // The lost frame's tick may have committed and delivered its records.
      if(d.tick>tick)rules.clearMenu()
      cursor.release();resetInput();ready=false;busy=false;break
   case 'error':fatal(d.reason);break
   case 'level':sample(levelMetrics,d,48);break
   case 'levelCameras':{
      const followDefault=!camera||camera===baseCamera
      cameras=Object.fromEntries(d.cameras.map(({id,...lens})=>[id,lens]))
      baseCamera=cameras[presentation.camera]
      if(followDefault)camera=baseCamera
      cut=true
      break
   }
   // The first screen has no progress, so it only says why it takes long.
   case 'load':if(d.slow!==undefined)startup.textContent=d.slow?d.caption:loadingText;break
   case 'notice':sample(errors,d.reason||d.text);break
   case 'state':
      hud=d.hud
      if(d.all)cameraArm=undefined
      if(d.all)audio?.jump(d.events||[],hud.tick,d.acoustics)
      audio?.update(hud.tick,d.listener?{...hud.play,camera:d.listener}:hud.play||{})
      if(!d.all)audio?.events(d.events||[],hud.tick,d.acoustics)
      haptics.events(d.events,hud.tick,{live:phase==='playing'&&focused&&!document.hidden&&!feedback.modal,all:!!d.all});break
   case 'statistics':{
      if(phase==='playing'||phase==='replay'){
         const pace=cadence.feedback(d)
         if(pace)mark('game-cadence',pace)
         const change=resolution.update(d,cadence.selected)
         if(change){view.scale=resolution.scale;mark('game-resolution',change)}
      }
      mark('game-passes',d);telemetry={output:d.output,virtualTexture:d.virtualTexture,level:d.level,inheritedMaterials:d.inheritedMaterials,renderer:d.renderer,plane:d.plane,interface:d.interface,internal:d.internal,upscaling:d.upscaling,shading:d.shading,jitter:d.jitter,profile:d.profile,memory:d.bytes,sky:d.sky,lighting:d.gi,lights:d.lights,...(d.omittedLights&&{omittedLights:d.omittedLights}),grade:d.grade,optics:d.optics,localShadows:d.localShadows,localLightShadowModes:d.localLightShadowModes,sunCascadeRefresh:d.sunCascadeRefresh,sunShadows:d.sunShadows,sunShadowAttribution:d.sunShadowAttribution,opaqueTriangles:d.opaqueTriangles,overdraw:d.overdraw,timing:d.timing,probes:d.probes,terrainLayers:d.terrainLayers,effects:d.effects,budgets:d.budgets,surfaceFamilies:d.visibility?.visuals?.surfaceFamilies,presentationSim:d.visibility?.presentationSim,programs:d.programs,atmosphere:d.atmosphere,frame:d.frame,tick:d.tick};break
   }
   case 'snapshot':{
      d.tick??=d.hud.tick;d.camera=camera;d.nextId=nextId
      try{
        const status=saves.commit(d.id,d)
        states.keep(d.id,status,d.state)
        persistence=told(persistence,d.id,status)
        if(d.id==='local'){slotAvailable=true;lastSaved=d.tick}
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
      if(d.restoredView){
        replayUntil=d.restoredView.until
        camera=d.restoredView.camera||baseCamera
        nextId=d.restoredView.nextId||d.nextId||nextId
        speed=1
        rules.clearMenu();resetInput()
      }
      tick=hud.tick;previous=0;cut=true
      change(d.id==='menu'?'menu':d.id==='replay'?'replay':'playing')
      for(const message of load?.after??[])send(...message)
      break
   }
   case 'invalid':case 'rejected':
      if(d.id==='load'||d.id==='replay'){
        const load=loads.end(d.request)
        if(!load)break
        const {slot,item,external}=load
        previous=0
        if(!String(d.reason).includes('other_version'))persistence={...persistence,error:d.reason}
        else if(external)persistence={...persistence,error:'This recording is from another version of the game and does not fit this one.'}
        else{
          saves.refuse(slot,item);otherSaves=saves.others()
          if(slot==='local')slotAvailable=false
        }
      }else sample(errors,d.reason)
      break
   // A skipped draw can still acknowledge simulation ticks. A skip before
   // simulation carries no sequence and leaves the sampled input pending.
   case 'skip':
   case 'frame':{
      busy=false
      settleStereo(d.sequence??stereoWait?.sequence,d.stereo)
      if(!frame||d.sequence!==frame.sequence)break
      const arrival=now()
      tick=d.tick
      if(tick>frame.tick&&frame.phase==='playing'){
        const signature=JSON.stringify(frame.values)
        if(frame.values?.xr===null)xrClearPending=false
        if(frame.pulse||signature!==sentControls){
          sample(actionTrace,{tick:d.inputTick??frame.tick+1,frame:d.frame,levels:frame.values,pulse:frame.pulse},64)
          sentControls=frame.pulse?'':signature
        }
        rules.commit()
      }
      if(d.type==='skip')break
      cameraArm=d.cameraArm
      if(frame.phase===phase&&!loads.now&&(phase==='playing'||phase==='replay'))resolution.present(d.frame,frame.ms,cadence.refresh)
      if(frame.phase===phase)feedbackReceived(d.interface,frame.events)
      if(hud?.outcome&&(phase==='playing'||phase==='replay'))change('result')
      if(phase==='replay'&&tick>=replayUntil)change('paused')
      if(frame.phase==='loading'){
        // Replace the HTML boot indicator with the game's portable loading UI.
        // Publish menu readiness only after a subsequent menu frame has drawn.
        startup.hidden=true
        startupGate.update(d.earlyMaterials,arrival)
        if(!startupGate.waiting)phase='menu'
      }else if(!playable){
        firstMenuAt??=arrival
        // Keep the initial loading indicator until animated autofocus can
        // receive the first key. An invisible button cannot strand a player.
        if(!d.interface?.autofocusPending||frame.phase!=='menu'||arrival-firstMenuAt>=1500){
          playable=startup.hidden=true;surface.focus({preventScroll:true})
          mark('first-playable',{tick,frame:d.frame,waitingForFocus:!!d.interface?.autofocusPending})
          audio?.preload().catch(e=>sample(errors,e.message))
        }
      }
      if(playable)document.body.dataset.phase=frame.phase
      if(frame.phase==='playing')lastTickTimeMs=frame.time-d.alpha*(1000/60)
      else lastTickTimeMs=null
      sample(presented,{frame:d.frame,sequence:d.sequence,tick,alpha:d.alpha,worker:d.worker,elapsed:d.encode,...(d.views&&{views:d.views})},120)
      timings.push([d.frame,frame.time,tick,frame.ms,d.simulation,d.encode,d.stream,...d.breakdown,
        d.worker,arrival-frame.submitted,now()-arrival,d.memory,frame.scale,frame.speed,d.alpha,d.sequence,frame.hz,frame.displayMs,frame.busyCallbacks,frame.heldCallbacks,frame.submitted-frame.time])
      if(timings.length===16){mark('game-frames',timings);timings=[]}
      // Coalesce all missed callbacks into at most one opportunity. Sample
      // fresh input and the actual submission time. The cadence gate still
      // applies, even when a worker completes just before the next refresh.
      if(busyCallbacks && !stereo && frame.phase===phase && phase==='playing') step(now(),null,true)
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
 if(busy){busyCallbacks++;return 0}
 // The game stands still while a save opens.
 const active=!loads.now&&(phase==='playing'||phase==='replay')
 if(!eyes&&!cadence.due(time,active,events.length>0)){heldCallbacks++;return 0}
 const ms=previous?time-previous:0
 if(previous&&active)sample(intervals,ms,180)
 previous=time
 const diegeticOn=!!eyes&&diegeticActive()
 if(diegeticOn){
   if(!xrDiegeticAnchor||xrDiegeticConfig.follow==='head'){
     xrDiegeticAnchor=anchorDiegetic(eyes.meta?.head,xrDiegeticConfig,view.viewport.size)
   }
 }else{
   xrDiegeticAnchor=null
 }
 const {values,pulse}=pollDevices(eyes?.meta,time,diegeticOn),ui=events
 events=[];busy=true;lastInput=values
 frame={sequence:++sequence,tick,phase,events:ui,pulse,values,time,ms,submitted:now(),scale:view.scale,speed:active?speed:0,
   hz:active?cadence.selected:30,displayMs:cadence.refresh,busyCallbacks,heldCallbacks}
 busyCallbacks=heldCallbacks=0
 const activeInput=active&&phase==='playing'?values:undefined
 const xrDisplay={
   supported:xr.supported,active:xr.active,
   ...(stereo&&{space:stereo.spaceType,diegetic:diegeticOn,hands:{left:!!stereo.inputs?.left,right:!!stereo.inputs?.right}}),
   ...(xrPendingGesture&&{pending:true}),
 }
 const compiled=graphicsSettings.compile(resolution.shading)
 const shading=compiled.shading
 const loading=phase==='loading',menu=loading||phase==='menu'
 const model={phase,input:phase==='playing'?undefined:{...controls,...bindingState},title:game.name,description:game.description,cameras,view:camera,
    ...(loading&&{loading:{ready:startupGate.status.ready,total:startupGate.status.total}}),
    cursor:cursor.read(),controller:pads?.controller??null,display:{...windowDisplay(),...graphicsDisplay(),profile,resolution:resolution.mode,scale:view.scale,relief:resolution.relief.active?{tier:resolution.relief.tier,label:resolution.relief.label,disabled:resolution.relief.disabled.slice()}:null,frameLimit:cadence.mode,targetHz:cadence.selected,output:{requested:outputChoice,mode:telemetry.output?.mode??'sdr'},xr:xrDisplay},settings:prefs,caption:now()<captionUntil?caption:'',hasSave:slotAvailable||!!older(),lastSaved:slotAvailable?lastSaved:older()?.tick??lastSaved,otherSaves,persistence,opening:loads.model(),progress:progress?.progress.status??{mode:'none'},touch:navigator.maxTouchPoints>0,
    // A page cannot close its own tab, so a menu hides the entry.
    quit:{supported:false,requested:false}}
 const shape=eyes?headsetShape(eyes.size):view
 const uiPacket={model,viewport:view.viewport,timeMs:time,events:ui,...(diegeticOn&&xrDiegeticAnchor&&{diegetic:xrDiegeticAnchor})}
 const lookPreview=active&&phase==='playing'&&cursor.locked&&controls?.lookPreview?controls.lookPreview:undefined
 const xrHands=buildXrHandsPreview(eyes?.meta?.inputs,xrHandActors)
 const args={width:shape.width,height:shape.height,resolveWidth:shape.resolveWidth,resolveHeight:shape.resolveHeight,scale:view.scale,elapsed:active?Math.min(ms*.001,.2):0,
    speed:active?speed:0,cut,rebuild:cut,time:time*.001,sequence,menu,deferDetail:!playable&&!loading,earlyOnly:loading,
    interface:uiPacket,...(loads.now&&{opening:true}),
    shadowCacheMiB:shadowLimit,antiAliasing:eyes?'tsr':antiAliasing,reportDisplay,
    ...(shading&&{shading}),
    ...(lookPreview&&{lookPreview}),
    ...(xrHands&&{xrHands}),
    ...(compiled.clusterErrorScale!==null&&{clusterErrorScale:compiled.clusterErrorScale}),
    stopAtTick:phase==='replay'?replayUntil:undefined,input:activeInput,pulse,camera:menu?menuCamera:camera,reducedMotion:settings.reducedMotion,...(eyes&&{stereo:eyes.eyes})}
 send('frame',args);cut=false;reportDisplay=false
 return sequence
}
// The worker draws at the headset layer's size, within the texture limit,
// and resolves the scene within a budget like the page's.
function headsetShape([w,h]){
 const k=Math.min(1,16384/w,16384/h)
 const width=Math.max(64,Math.round(w*k)),height=Math.max(48,Math.round(h*k))
 const low=profile==='compact'||profile==='mobile'
 const s=Math.min(1,Math.sqrt((low?1.3e6:16e6)/(width*height)))
 return {width,height,resolveWidth:Math.max(64,Math.round(width*s)),resolveHeight:Math.max(48,Math.round(height*s))}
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
     }
     if(resetAll){
       if(patch.quality===undefined){
         const r=setQuality('auto',persist,true)
         if(r.reconnected)reconnected=true
         applied.push('quality')
       }
       if(patch.outputResolution===undefined&&setGraphics('outputResolution','auto',persist))applied.push('outputResolution')
       if(patch.antiAliasing===undefined&&setGraphics('antiAliasing','tsr',persist))applied.push('antiAliasing')
       if(patch.resolution===undefined&&resolution.configure('auto',currentFrame())){
         view.scale=resolution.scale;reportDisplay=true
         if(persist)try{localStorage.setItem('game.renderer.resolution','auto')}catch{}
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
     if(Object.keys(gfxPatch).length){
       graphicsSettings.applyPatch(gfxPatch)
       saveGraphics(persist)
       reportDisplay=true
       for(const k of Object.keys(gfxPatch))applied.push(k)
     }
     return {applied,reconnected,display:this.read()}
   }
 }
}
export function inspect(){
 const frames=intervals.slice().sort((a,b)=>a-b)
 const pct=p=>frames[Math.floor(p*frames.length)]||0
 return {game:game?.id,build,phase:document.body.dataset.phase,tick,hud,errors:[...errors],failure:lastError,
    display:{...windowDisplay(),...graphicsDisplay(),profile,quality:qualityChoice,resolution:resolution.mode,scale:view?.scale,frameLimit:cadence.mode,targetHz:cadence.selected,output:{requested:outputChoice,mode:telemetry.output?.mode??'sdr'}},
    ...(startupGate&&{startup:{...startupGate.status}}),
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
 view=size()
 const canvas=surface.transferControlToOffscreen()
 worker=new Worker(new URL('./runtime.mjs',import.meta.url),{type:'module'})
 worker.addEventListener('message',afterRules(receive,fatal,connectDisplay))
 worker.addEventListener('error',e=>fatal(e.message||'Runtime stopped'))
 actions()
 headsetSupport().then(s=>{xr={...xr,supported:s.immersive,binding:s.webgpuBinding}})
 send('init',{canvas,build,width:view.width,height:view.height,resolveWidth:view.resolveWidth,resolveHeight:view.resolveHeight,quality:profile,scale:view.scale,antiAliasing,renderer:outputOptions()},[canvas])
 // Moving to a display with another range changes what auto presents.
 watchRange(output=>{if(output.output==='auto'&&ready){busy=true;send('output',{output})}})
 requestAnimationFrame(loop)
}catch(e){fatal(e)}
