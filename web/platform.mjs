// Browser adapters only. The portable engine tree owns focus, hit testing,
// layout, typography, animation, semantic actions and all visible game UI.
import {PadHub,Haptics,ActionQueue,LookDelta,PlayCursor,XrInput} from './input.mjs'
import {Mixer,audioConfig} from './audio.mjs'
import {Saves} from './storage.mjs'
import {Resolution,Cadence,shadowCacheBudget,sceneSize,outputPreference,ANTI_ALIASING_MODES} from './resolution.mjs'
import {phone,webgpuIssue,failureText,watchViewport,outputOptions,storeOutput,watchRange} from './support.mjs'
import {Stereo,support as headsetSupport,anchorDiegetic} from './xr.mjs'
const byId=s=>document.getElementById(s)
const surface=byId('world'),startup=byId('startup'),mirror=byId('semantics')
const entry=document.querySelector('textarea'),build=document.querySelector('meta[name=build]').content
const prefs={sound:true,volume:.76,ambient:.78,music:.55,effects:.94,ui:.7,dialogue:1,captions:true}
function preference(key){
  try{return localStorage.getItem(key)}catch{return null}
}
const preferred=preference('game.renderer.profile')
const profile=['compact','standard','mobile'].includes(preferred)?preferred:phone()?'mobile':innerWidth<740||navigator.hardwareConcurrency<=4?'compact':'standard'
const resolution=new Resolution(profile,Number(preference('game.renderer.resolution')))
let outputResolution=outputPreference(preference('game.renderer.outputResolution'))
const savedAA=preference('game.renderer.antiAliasing')
let antiAliasing=ANTI_ALIASING_MODES.includes(savedAA)?savedAA:'tsr'
let renderFeatures={},reportDisplay=false
const shadowKey='game.renderer.shadowCacheMiB'
let shadowLimit=shadowCacheBudget(preference(shadowKey))??'auto'
export function setShadowCacheBudget(value){
  const next=shadowCacheBudget(value)
  if(next===undefined)return false
  shadowLimit=next
  try{localStorage.setItem(shadowKey,String(next))}catch{}
  return true
}
const currentFrame=()=>presented.at(-1)?.frame??0
const cadence=new Cadence(profile,Number(preference('game.renderer.cadence')))
let outputChoice=outputOptions().output
function resetPresentation(frame=currentFrame()){resolution.reset(frame);cadence.reset(frame)}
let worker,game,hud,ready=false,busy=false,restoring=false,tick=0,sequence=0,frame,phase='menu',camera,menuCamera,view
let cameraArm
let presentation={},controls={},cameras={},baseCamera,previousMode='playing',replayUntil=0,lastSaved,slotAvailable=false
let saves,persistence={mode:"none"},recoveries=[],recovering=false
let audio,axes=[],previous=0,cut=true,caption='',captionUntil=0
let rules,arrivals,speed=1,aim=[0,0],selection=[],nextId=1
let settings={locale:'',theme:'',scale:1,textScale:1,variables:{},reducedMotion:matchMedia('(prefers-reduced-motion:reduce)').matches,
  contrast:matchMedia('(prefers-contrast:more)').matches}
let feedback={},semantics=[],presented=[],intervals=[],lastError,events=[],latestMetrics={},telemetry={},lastInput={},errors=[]
const input=new ActionQueue((source,binding,down,value)=>{
  device({source,kind:down?'down':'up',binding:binding.ref,action:binding.id,value,owner:'game'})
}),pads=new PadHub(),haptics=new Haptics(pads),xrInput=new XrInput(),levelMetrics=[]
haptics.enabled=preference('game.input.haptics')!=='off'
// Touch look follows each finger from its own last position, so it does not
// depend on movementX. A finger that lands on an interactive part of the
// game's interface, such as its own on-screen buttons, does not turn the view.
const fingers=new Map(),lookDelta=new LookDelta()
const onControl=(x,y)=>semantics.some(({interactive,disabled,bounds:b})=>interactive&&!disabled&&b&&
  x>=b.x&&y>=b.y&&x<b.x+b.width&&y<b.y+b.height)
let bindingState={mode:'default'},focused=true
// A WebXR session, while one is open. Its frames replace the page's.
let stereo=null,stereoWait=null,xr={supported:false,active:false}
let xrDiegeticConfig={mode:'auto',distance:1.5,width:1.5,curvatureRadius:2.0,segments:8,depth:'always',twoSided:true,follow:'anchor'}
let xrDiegeticAnchor=null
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
function inGame(){return ready&&phase==='playing'&&focused&&!document.hidden&&!restoring&&!feedback.modal&&!feedback.editing&&!bindingState.listening}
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
  return {outputResolution,outputResolutions:view.outputResolutions.slice(),outputSize:[view.resolveWidth,view.resolveHeight],
    ...(renderFeatures.antiAliasing&&{antiAliasing,antiAliasingModes:ANTI_ALIASING_MODES})}
}
function setGraphics(name,mode){
  const choices=graphicsDisplay()[name==='outputResolution'?'outputResolutions':'antiAliasingModes']
  if(!choices?.includes(mode)){sample(errors,'Unavailable '+name+' mode',24);return}
  if(name==='outputResolution'){
    outputResolution=mode
    view=size()
  }else antiAliasing=mode
  resetPresentation()
  reportDisplay=true
  try{localStorage.setItem('game.renderer.'+name,mode)}catch{}
}
// Drop device state and one-shot actions, but keep the interface's queued
// records. A run boundary clears the menu queue first.
function resetInput(){
  input.clear();aim=[0,0];lookDelta.clear();fingers.clear();pads.reset();xrInput.reset();sentControls=''
  rules?.reset()
}
function bind(mapping){
   controls=mapping;axes=controls.bindings;pads.configure(controls.players,input);resetInput()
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
  if(phase!==next){if(next!=='playing'){cursor.release();haptics.stop()}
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
function accessibility(packet){
  if(packet.locale&&document.documentElement.lang!==packet.locale)document.documentElement.lang=packet.locale
  if(packet.semantics){
    semantics=packet.semantics
    const existing=new Map([...mirror.children].map(node=>[node.dataset.node,node]))
    const next=[]
    for(const n of semantics){
       let el=existing.get(n.id)
       if(!el||(el.tagName==='BUTTON')!==!!n.interactive){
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
       const role=['text','label'].includes(n.role)?'group':n.role
       el.setAttribute('role',role)
       el.dir=n.rtl?'rtl':'ltr'
       el.hidden=!!packet.editing&&n.id===packet.focus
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
       next.push(el)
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
function restore(item,mode,external=false){
  if(!item||restoring)return
  restoring=true
  // A load initiated in the menu may still carry its trusted click. An
  // active surface must relinquish ownership before replacing the world.
  if(mode!=='load'||cursor.active)cursor.release()
  persistence.error=null
  const restoredView={nextId:item.nextId,camera:mode==='load'?item.camera:undefined,
    selection:mode==='load'?item.selection:[],external}
  send('restore',{id:mode,record:item.record,rewind:mode==='replay',restoredView,
    interface:mode==='load'&&item.build===build?item.interface:undefined})
}
function importRecording(replay){
  const picker=document.createElement('input')
  picker.type='file';picker.accept='application/json,.json'
  picker.onchange=async()=>{
    const file=picker.files[0]
    if(!file)return
    try{
       if(file.size>16*1024*1024)throw Error('Recording must be under 16 MiB.')
       restore(saves.importRecording(await file.text()),replay?'replay':'load',true)
    }catch(e){persistence={...persistence,error:e.message}}
  }
  picker.click()
}
function command(c,list){
  if(c.kind==='input'){rules.menuInput(c.name,JSON.stringify(c.value??null));return}
  if(c.kind==='event'){rules.menuEvent(JSON.stringify(c.event??null));return}
  if(c.kind!=='platform')return
  const d=c.data||{}
  switch(c.name){
    case 'start':case 'restart':
      cursor.set(cursorPreference||cursorDefault)
      rules.clearMenu();resetInput();events.length=0;camera=d.camera?cameras[d.camera]:baseCamera;selection=[];speed=1;nextId=1
      send('reset',{id:'start',seed:d.seed??game.seed,seat:d.seat??(c.name==='restart'?hud.seat:0)});break
    case 'pause':if(phase==='playing'||phase==='replay')change('paused');break
    case 'resume':if(phase==='paused')change(previousMode==='replay'&&tick<replayUntil?'replay':'playing');break
    case 'menu':send('reset',{id:'menu',seed:game.seed,seat:0});break
    case 'speed':speed=Math.min(2,Math.max(.1,+d.rate||1));break
    case 'audio':Object.assign(prefs,d);if(!prefs.sound)closeQuietOutput();audio?.settings();sound(false);break
    case 'windowMode':setWindowMode(d.mode,list);break
    case 'outputResolution':case 'antiAliasing':setGraphics(c.name,d.mode);break
    case 'frameLimit':
      if(cadence.configure(d.hz,currentFrame())){
        try{localStorage.setItem('game.renderer.cadence',String(d.hz))}catch{}
      }else sample(errors,'Expected frame limit auto, 30, 40, 60, 90 or 120',24)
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
    case 'save':send('save',{id:d.slot||'local'});break
    case 'load':case 'replay':restore(saves.open(d.slot||'local'),c.name);break
    case 'exportRecording':download(d.slot||'local');break
    case 'importRecording':importRecording(d.replay===true);break
    case 'seek':send('seek',{tick:d.tick,id:'seek'});break
    case 'rebind':
      if(d.listen&&axes.some(b=>b.ref===d.ref)){
         bindingState={...bindingState,listening:d.ref,error:null};break
      }
      bindingState.listening=null
      if(d.reset||d.remap||(d.ref&&d.key!==undefined))send('rebind',{reset:d.reset,remap:d.remap,ref:d.ref,key:d.key})
      else bindingState={...bindingState,error:'Expected a binding reference and key'}
      break
    case 'axis':{
       if(!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,95}$/.test(d.name))break
       const level=Math.max(-1,Math.min(1,+d.value||0))
       const id='ui'+d.name,prev=input.sources.get(id)
       if(prev&&prev.sign!==level)input.set(id,prev,false)
       if(level)input.set(id,{id:d.name,sign:level,action:axes.some(k=>k.id===d.name&&k.action)},true)
       break
    }
    case 'camera':{
       const lens=d.id?cameras[d.id]:d.lens
       if(lens){
          const near=lens.nearMeters??0.07,far=lens.farMeters??490
          if(![lens.eye,lens.target].every(a=>Array.isArray(a)&&a.length===3&&a.every(Number.isFinite))||
             Math.hypot(...lens.target.map((x,i)=>x-lens.eye[i]))<1e-4||!(lens.fov>=5&&lens.fov<=155)||
             !(typeof near==='number'&&typeof far==='number'&&Number.isFinite(near)&&Number.isFinite(far)&&near>=0.01&&far<=10000&&far>=near*1.0001&&far<=100000*near)){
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
         if(d.diegetic||d.comfort){if(!d.enter&&stereo)break}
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
    case 'select':selection=(d.ids||[]).filter(x=>Number.isInteger(x)&&x>=0).slice(0,256);break
    case 'order':
       if(phase==='playing'){const id=nextId++;send('order',{id,command:{seat:hud.seat,id:'action-'+id,...d}})}
       break
    default:sample(errors,'Unknown platform command '+c.name,24)
  }
}
function pollDevices(xrMeta,time,diegeticOn){
   // Every connected controller is polled. An unfocused page sees none,
   // which releases whatever they held.
   let list=[]
   if(focused)try{list=[...(navigator.getGamepads?.()||[])]}catch{}
   const menu=phase!=='playing'||feedback.modal||feedback.editing
   const analog=pads.poll(list,controls,!!menu,input,route)
   const uiActive=!!xrMeta&&(diegeticOn||(xrMeta.inputs?.count||0)>0)
   const xrSample=xrInput.poll(xrMeta,controls,{
     menu:!!menu,uiActive,time,comfort:xrComfort,
     onSnapTurn:(dir,angle)=>stereo?.snapTurn(dir,angle),
   },input,route)
   for(const k in xrSample.analog){
     if(Math.abs(xrSample.analog[k])>Math.abs(analog[k]||0))analog[k]=xrSample.analog[k]
   }
   if(!cursor.locked&&(aim[0]||aim[1])){analog.lookX=aim[0];analog.lookY=aim[1]}
   const values=menu||!focused?{}:input.sample(analog)
   if(phase==='playing'){
     if(xrSample.xr){values.xr=xrSample.xr;xrClearPending=false}
     else if(xrClearPending){values.xr=null}
   }
   return {values,xrPulse:xrSample.pulse}
}
function actions(){
  addEventListener('keydown',e=>{
     sound()
     if(e.isComposing||composing||!ready)return
     if(feedback.editing&&lastEditor&&!bindingState.listening){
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
         route({type:'key',key,node:lastEditor,shift:e.shiftKey,control})
         return
       }
     }
     // Alt with Up or Down opens and closes a focused select.
     const popup=e.altKey&&!e.metaKey&&!e.ctrlKey&&!feedback.editing&&(e.code==='ArrowDown'||e.code==='ArrowUp')
     if((e.metaKey||e.ctrlKey||e.altKey)&&!popup)return
     if(e.code==='Escape'&&cursor.locked){
       e.preventDefault();events.length=0;change('paused');return
     }
     if(e.code==='Escape'&&now()-releasedAt<150)return
     if(!feedback.editing){cursor.arm(e);consumeXrGesture(e)}
     if(bindingState.listening){
        e.preventDefault()
        if(e.repeat)return
        const ref=bindingState.listening
        bindingState.listening=null
        if(e.code!=='Escape')send('rebind',{ref,key:e.code==='Backspace'?null:e.code})
        return
     }
     if(feedback.editing&&e.key.length===1)return
     if(e.code==='Tab'||e.code==='Space'||e.code.startsWith('Arrow')||e.code==='Enter'||e.code==='Backspace')e.preventDefault()
     if(e.repeat)return
     const mapped=axes.find(b=>b.keys.includes(e.code))
     if(phase==='playing'&&!feedback.modal&&!feedback.editing&&mapped)input.set('key'+e.code,mapped,true)
     // The typed character lets a select or list find an entry by name
     // on any keyboard layout.
     else route({type:'key',key:e.code,shift:e.shiftKey,alt:e.altKey||undefined,
       text:!feedback.editing&&e.key.length===1&&e.key!==' '?e.key:undefined},e.code==='Escape'?null:e)
  })
  addEventListener('keyup',e=>{
     const mapped=axes.find(b=>b.keys.includes(e.code))
     if(mapped)input.set('key'+e.code,mapped,false)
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
  surface.addEventListener('wheel',e=>{e.preventDefault();route({type:'wheel',x:e.clientX,y:e.clientY,delta:e.deltaY})},{passive:false})
  function look(e,touch=false){
     if(controls.lookDelta===true&&cursor.locked&&!touch)return lookDelta.move(e.movementX,e.movementY,controls)
     const factor=(touch?.059:.034)*controls.sensitivity
     const limit=cursor.locked?4:1
     aim[0]=Math.min(limit,Math.max(-limit,aim[0]+e.movementX*factor))
     aim[1]=Math.min(limit,Math.max(-limit,aim[1]+e.movementY*factor*(controls.invertY?1:-1)))
  }
  // Pointer lock delivers mouse deltas even at a display boundary. Raw
  // mouse events also include every button in a chord. Never route the
  // frozen screen position into the active UI under the cursor.
  document.addEventListener('mousemove',e=>{
    if(cursor.locked&&inGame()&&controls.look)look(e)
  })
  for(const name of ['mousedown','mouseup'])document.addEventListener(name,e=>{
    if(!cursor.locked||!inGame())return
    if(name==='mousedown')sound()
    const b=axes.find(b=>b.mouse===e.button)
    if(b)input.set('mouse'+e.button,b,name==='mousedown')
  })
  let press={t:-1e9,x:0,y:0,button:-1,count:0}
  function point(e){
     const {clientX:x,clientY:y,button,pointerType:device,type}=e
     if(device==='mouse'&&cursor.locked)return
     let clicks
     if(type==='pointerdown'){
       cursor.arm(e)
       try{surface.setPointerCapture(e.pointerId)}catch{}
       if(device==='touch')fingers.set(e.pointerId,{x,y,control:onControl(x,y)})
       sound()
       // Second and third presses in place select a word and a line.
       const t=now(),again=t-press.t<450&&press.button===button&&Math.hypot(x-press.x,y-press.y)<6
       press={t,x,y,button,count:again?press.count%3+1:1}
       clicks=press.count
     }
     const finger=device==='touch'&&fingers.get(e.pointerId)
     if(finger&&type==='pointermove'){
       if(!finger.control&&inGame()&&controls.look)look({movementX:x-finger.x,movementY:y-finger.y},true)
       finger.x=x;finger.y=y
     }else if(device!=='touch'&&type==='pointermove'&&inGame()&&controls.look)look(e)
     if(type==='pointercancel')resetInput()
     if(type==='pointerup'){fingers.delete(e.pointerId);consumeXrGesture(e)}
     route({type,x,y,button,device,id:e.pointerId,shift:e.shiftKey,control:e.ctrlKey||e.metaKey,clicks},
       type==='pointerup'&&button===0?e:null)
  }
  for(const name of ['pointerdown','pointermove','pointerup','pointercancel'])surface.addEventListener(name,point)
  addEventListener('blur',()=>{
    composing=false;justCommitted=null
    if(phase==='playing'&&(cursor.locked||cursor.pending))change('paused')
    cursor.release();haptics.stop();focused=false;bindingState.listening=null;device({kind:'blur',owner:'platform'});resetInput();route({type:'cancel'})})
  addEventListener('focus',()=>{focused=true})
  // The next poll would notice too. Release a pulled controller's input now.
  addEventListener('gamepaddisconnected',e=>{device({kind:'disconnect',source:'pad',owner:'platform',index:e.gamepad?.index});pads.drop(e.gamepad?.index,input)})
  addEventListener('gamepadconnected',e=>device({kind:'connect',source:'pad',owner:'platform',index:e.gamepad?.index}))
  watchViewport(()=>{resetPresentation();view=size()})
  document.addEventListener('fullscreenchange',()=>{
    windowError=null;cut=true;resetPresentation();view=size()
  })
  addEventListener('pagehide',()=>{cursor.release();closeQuietOutput()})
  document.addEventListener('visibilitychange',()=>{
     previous=0
     if(document.hidden){cursor.release();if(phase==='playing'||phase==='replay')change('paused');audio?.suspend()}
  })
}
function feedbackReceived(packet,list){
   if(!packet)return
   const priorFocus=feedback.focus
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
       const b=axes.find(b=>b.mouse===event.button)
       if(!b)continue
       const key=event.device==='mouse'?'mouse'+event.button:'point'+event.id+'-'+event.button
       if(event.type==='pointerup'||!packet.input?.[i])input.set(key,b,event.type==='pointerdown')
     }
   }
   if(phase!=='loading')for(const c of packet.commands||[])command(c,list)
   cursorSync()
}
// The input rules are the player's own Rust, which the desktop player links
// too. The page runs them in a second instance of the worker's compiled
// module. Messages wait, in order, until that instance is ready.
async function openRules(module){
  const player=await import('./player.js')
  await player.default({module_or_path:module})
  rules=new player.InputRules()
}
function arrived(message){
  if(arrivals){arrivals.push(message);return}
  if(message.data.type!=='world'){receive(message);return}
  arrivals=[message]
  openRules(message.data.player).then(()=>{
    const list=arrivals
    arrivals=null
    for(const m of list)try{receive(m)}catch(e){reportError(e)}
  },fatal)
}
function receive({data:d}){
 switch(d.type){
   case 'world':{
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
      const storedSave=saves.open('local')
      slotAvailable=!!storedSave
      if(storedSave){
        persistence={mode:'persistent',slot:'local',tick:storedSave.tick,generation:storedSave.generation,
          recovered:!!storedSave.recovered,legacy:!!storedSave.legacy}
        lastSaved=storedSave.tick
      }
      audio=new Mixer(audioConfig(game.play?.audio,presentation.audio),prefs,build,(str,ms)=>{caption=str;captionUntil=now()+(ms||2000)},d.audioModule,game.play?.plugins,game.budgets)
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
      ready=true;latestMetrics=d.metrics;mark('game-load',{...d,seed:game?.seed});break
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
   case 'notice':sample(errors,d.reason||d.text);break
   case 'state':
      hud=d.hud
      if(d.all)cameraArm=undefined
      audio?.update(hud.tick,d.listener?{...hud.play,camera:d.listener}:hud.play||{})
      audio?.events(d.events||[],hud.tick);audio?.acoustics(d.acoustics)
      haptics.events(d.events,hud.tick,{live:phase==='playing'&&focused&&!document.hidden,all:!!d.all});break
   case 'statistics':{
      if(phase==='playing'||phase==='replay'){
         const pace=cadence.feedback(d)
         if(pace)mark('game-cadence',pace)
         const change=resolution.update(d,cadence.selected)
         if(change){view.scale=resolution.scale;mark('game-resolution',change)}
      }
      mark('game-passes',d);telemetry={output:d.output,virtualTexture:d.virtualTexture,level:d.level,inheritedMaterials:d.inheritedMaterials,renderer:d.renderer,plane:d.plane,interface:d.interface,internal:d.internal,upscaling:d.upscaling,jitter:d.jitter,profile:d.profile,memory:d.bytes,sky:d.sky,lighting:d.gi,lights:d.lights,grade:d.grade,optics:d.optics,localShadows:d.localShadows,localLightShadowModes:d.localLightShadowModes,sunCascadeRefresh:d.sunCascadeRefresh,opaqueTriangles:d.opaqueTriangles,overdraw:d.overdraw,timing:d.timing,probes:d.probes,terrainLayers:d.terrainLayers,effects:d.effects,budgets:d.budgets,surfaceFamilies:d.visibility?.visuals?.surfaceFamilies,programs:d.programs,atmosphere:d.atmosphere,frame:d.frame,tick:d.tick};break
   }
   case 'snapshot':{
      d.tick??=d.hud.tick;d.selection=selection;d.camera=camera;d.nextId=nextId
      try{
        const status=saves.commit(d.id,d)
        if(d.id==='local'){slotAvailable=true;lastSaved=d.tick;persistence=status}
      }catch(e){persistence={...persistence,error:e.message}}
      break
   }
   case 'reset':case 'restored':
      sentControls='';actionTrace.length=0;deviceTrace.length=0
      if(d.restoredView){
        restoring=false
        replayUntil=d.restoredView.until
        camera=d.restoredView.camera||baseCamera
        selection=d.restoredView.selection||[]
        nextId=d.restoredView.nextId||d.nextId||nextId
        speed=1
        rules.clearMenu();resetInput()
      }
      tick=hud.tick;previous=0;cut=true
      change(d.id==='menu'?'menu':d.id==='replay'?'replay':'playing')
      break
   case 'invalid':case 'rejected':
      if(d.id==='load'||d.id==='replay'){
        restoring=false;previous=0;persistence={...persistence,error:d.reason}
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
          sample(actionTrace,{tick:frame.tick+1,frame:d.frame,levels:frame.values,pulse:frame.pulse},64)
          sentControls=frame.pulse?'':signature
        }
        input.commit()
        lookDelta.commit()
        if(frame.movement&&aim===frame.buffer)for(let i=0;i<2;i++)aim[i]-=frame.movement[i]
        if(frame.pulse)rules.clearMenu()
      }
      if(d.type==='skip')break
      cameraArm=d.cameraArm
      if(frame.phase===phase&&(phase==='playing'||phase==='replay'))resolution.present(d.frame,frame.ms,cadence.refresh)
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
      sample(presented,{frame:d.frame,sequence:d.sequence,tick,alpha:d.alpha,worker:d.worker,elapsed:d.encode,...(d.views&&{views:d.views})},120)
      timings.push([d.frame,frame.time,tick,frame.ms,d.simulation,d.encode,d.stream,...d.breakdown,
        d.worker,arrival-frame.submitted,now()-arrival,d.memory,frame.scale,frame.speed,d.alpha,d.sequence,frame.hz,frame.displayMs,frame.busyCallbacks,frame.heldCallbacks,frame.submitted-frame.time])
      if(timings.length===16){mark('game-frames',timings);timings=[]}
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
function step(time,eyes){
 const scan=time-lastDisplay;lastDisplay=time
 cadence.callback(scan)
 if(!ready||restoring||!eyes&&document.hidden){busyCallbacks=heldCallbacks=0;return 0}
 if(busy){busyCallbacks++;return 0}
 const active=phase==='playing'||phase==='replay'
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
 const {values,xrPulse}=pollDevices(eyes?.meta,time,diegeticOn),ui=events
 events=[];busy=true;lastInput=values
 // Look deltas are displacements. Apply each to one simulation step and
 // only retire it when that step commits, including at high refresh rates.
 const offered=phase==='playing'&&rules.offerMenu()
 let pulse=offered?JSON.parse(offered):undefined
 if(xrPulse&&phase==='playing')pulse={...pulse,...xrPulse}
 let movement
 if(controls.lookDelta===true){
   if(cursor.locked&&inGame()){
     const delta=lookDelta.sample()
     if(delta)pulse={...pulse,...delta}
   }else lookDelta.clear()
 }
 if(cursor.locked&&inGame()&&(aim[0]||aim[1])){
   movement=aim.map(x=>Math.max(-1,Math.min(1,x)))
   pulse={...pulse}
   for(const [i,name] of ['lookX','lookY'].entries()){
     if(movement[i])pulse[name]=Math.round(1000*Math.max(-1,Math.min(1,(values[name]||0)+movement[i])))/1000
   }
 }else aim=[0,0]
 frame={sequence:++sequence,tick,phase,events:ui,pulse,values,movement,buffer:aim,time,ms,submitted:now(),scale:view.scale,speed:active?speed:0,
   hz:active?cadence.selected:30,displayMs:cadence.refresh,busyCallbacks,heldCallbacks}
 busyCallbacks=heldCallbacks=0
 const activeInput=phase==='playing'?values:undefined
 const xrDisplay={
   supported:xr.supported,active:xr.active,
   ...(stereo&&{space:stereo.spaceType,diegetic:diegeticOn,hands:{left:!!stereo.inputs?.left,right:!!stereo.inputs?.right}}),
   ...(xrPendingGesture&&{pending:true}),
 }
 const shading=resolution.shading
 const loading=phase==='loading',menu=loading||phase==='menu'
 const model={phase,input:phase==='playing'?undefined:{...controls,...bindingState},title:game.name,description:game.description,selected:selection,teams:game.armies,cameras,view:camera,
    ...(loading&&{loading:{ready:startupGate.status.ready,total:startupGate.status.total}}),
    cursor:cursor.read(),display:{...windowDisplay(),...graphicsDisplay(),profile,resolution:resolution.mode,scale:view.scale,relief:resolution.relief.active?{tier:resolution.relief.tier,label:resolution.relief.label,disabled:resolution.relief.disabled.slice()}:null,frameLimit:cadence.mode,targetHz:cadence.selected,output:{requested:outputChoice,mode:telemetry.output?.mode??'sdr'},xr:xrDisplay},settings:prefs,caption:now()<captionUntil?caption:'',hasSave:slotAvailable,lastSaved,persistence,touch:navigator.maxTouchPoints>0}
 const shape=eyes?headsetShape(eyes.size):view
 const uiPacket={model,viewport:view.viewport,timeMs:time,events:ui,...(diegeticOn&&xrDiegeticAnchor&&{diegetic:xrDiegeticAnchor})}
 const args={width:shape.width,height:shape.height,resolveWidth:shape.resolveWidth,resolveHeight:shape.resolveHeight,scale:view.scale,elapsed:active?Math.min(ms*.001,.2):0,
    speed:active?speed:0,cut,rebuild:cut,time:time*.001,sequence,menu,deferDetail:!playable&&!loading,earlyOnly:loading,
    interface:uiPacket,
    shadowCacheMiB:shadowLimit,antiAliasing:eyes?'tsr':antiAliasing,reportDisplay,
    ...(shading&&{shading}),
    stopAtTick:phase==='replay'?replayUntil:undefined,input:activeInput,pulse,selected:selection,camera:menu?menuCamera:camera,reducedMotion:settings.reducedMotion,...(eyes&&{stereo:eyes.eyes})}
 send('frame',args);cut=false;reportDisplay=false
 return sequence
}
// The worker draws at the headset layer's size, within the texture limit,
// and resolves the scene within a budget like the page's.
function headsetShape([w,h]){
 const k=Math.min(1,4096/w,4096/h)
 const width=Math.max(64,Math.round(w*k)),height=Math.max(48,Math.round(h*k))
 const s=Math.min(1,Math.sqrt((profile==='standard'?2.6e6:1.3e6)/(width*height)))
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
     xrDiegeticAnchor=null;xrClearPending=true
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
export function inspect(){
 const frames=intervals.slice().sort((a,b)=>a-b)
 const pct=p=>frames[Math.floor(p*frames.length)]||0
 return {game:game?.id,build,phase:document.body.dataset.phase,tick,hud,errors:[...errors],failure:lastError,
    display:{...windowDisplay(),...graphicsDisplay(),resolution:resolution.mode,scale:view?.scale},
    ...(startupGate&&{startup:{...startupGate.status}}),
    persistence,metrics:{load:latestMetrics,shadowCacheMiB:shadowLimit,resolution:resolution.report(),qualityRelief:resolution.relief.report(),cadence:cadence.report(),graphics:telemetry,recoveries:recoveries.slice(),levels:levelMetrics.slice(),frameMs:{p50:pct(.5),p95:pct(.95),count:frames.length},frames:sequence,presented:presented.at(-1)},
    camera:phase==='menu'||phase==='loading'?menuCamera:cameraArm?.resolved||camera||hud?.play?.camera,
    ...(cameraArm&&phase!=='menu'&&{cameraArm}),
    xr:{...xr,pendingGesture:!!xrPendingGesture,diegetic:xrDiegeticAnchor,comfort:{...xrComfort},pointer:xrInput.lastPointer,...(stereo&&{session:stereo.inspect()})},
    ui:{backend:'wgpu',focus:feedback.focus,stack:feedback.stack,digest:feedback.digest,semantics},
    audio:audio?.inspect(),input:{...controls,...bindingState,cursor:cursor.read(),fingers:[...fingers.values()].map(f=>({control:f.control})),padConnected:pads.connected,pads:pads.inspect(),haptics:haptics.inspect(),trace:actionTrace.slice(),devices:deviceTrace.slice(),levels:lastInput,dropped:input.dropped,active:phase==='playing'}}
}
try{
 const unsupported=webgpuIssue(surface)
 if(unsupported)throw unsupported
 view=size()
 const canvas=surface.transferControlToOffscreen()
 worker=new Worker(new URL('./runtime.mjs',import.meta.url),{type:'module'})
 worker.addEventListener('message',arrived)
 worker.addEventListener('error',e=>fatal(e.message||'Runtime stopped'))
 actions()
 headsetSupport().then(s=>{xr={...xr,supported:s.immersive,binding:s.webgpuBinding}})
 send('init',{canvas,build,width:view.width,height:view.height,resolveWidth:view.resolveWidth,resolveHeight:view.resolveHeight,quality:profile,scale:view.scale,antiAliasing,renderer:outputOptions()},[canvas])
 // Moving to a display with another range changes what auto presents.
 watchRange(output=>{if(output.output==='auto'&&ready){busy=true;send('output',{output})}})
 requestAnimationFrame(loop)
}catch(e){fatal(e)}
